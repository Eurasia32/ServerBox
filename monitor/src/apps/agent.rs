//! Installed apps' commands as an agent's tools: those their manifests call fit
//! for one (`agent`) and the owner allowed (`desk_app_package.agent_commands`),
//! in Agent mode and to MCP clients.

use std::collections::HashSet;
use std::sync::Arc;

use fl_pi_llm::host::Cancel;
use sbm_app_runtime::commands::{CommandDef, params_of, tool_name};
use sbm_app_runtime::package::Manifest;
use serde_json::Value;

use crate::api::app_backend::{Approved, approved};
use crate::api::server::AppState;
use crate::apps::runtime::{Backend, Ctx, Failure, Grant, Kind, error_code};

/// A command an agent may run.
#[derive(Debug, Clone)]
pub struct AgentCommand {
    pub app_id: String,
    /// Installed package digest when this command was offered.
    pub sha256: String,
    /// The app's title, in English.
    pub app: String,
    pub def: CommandDef,
    /// What the agent calls it by.
    pub tool: String,
    /// Whether the app's approved permissions include `process` or `root`
    /// (allowing arbitrary shell execution outside static command rules).
    pub high_risk: bool,
}

impl AgentCommand {
    /// How a person reads it: `Notes · Clean up`.
    pub fn label(&self) -> String {
        format!("{} · {}", self.app, self.def.title_for("en"))
    }

    fn matches(&self, other: &Self) -> bool {
        self.app_id == other.app_id
            && self.sha256 == other.sha256
            && self.high_risk == other.high_risk
            && self.def == other.def
    }
}

type OfferedRow = (String, String, String, String, String);

/// Every command an agent may run now, by app, deduplicated by tool name.
pub async fn offered(state: &AppState) -> Vec<AgentCommand> {
    let rows: Result<Vec<OfferedRow>, _> = sqlx::query_as(
        "SELECT app_id, sha256, manifest, agent_commands, approved_permissions FROM desk_app_package \
         WHERE approved_permissions IS NOT NULL AND agent_commands IS NOT NULL ORDER BY app_id",
    )
    .fetch_all(&state.db)
    .await;
    let rows = rows.unwrap_or_else(|e| {
        tracing::warn!("apps' commands for agents: {e}");
        Vec::new()
    });
    let mut offered = Vec::new();
    let mut seen_tools = HashSet::new();
    for (app_id, sha256, manifest, allowed, approved_perms) in rows {
        if state.apps.halted(&app_id) {
            continue;
        }
        let (Ok(manifest), Ok(allowed), Ok(perms)) = (
            serde_json::from_str::<Manifest>(&manifest),
            serde_json::from_str::<Vec<String>>(&allowed),
            serde_json::from_str::<Vec<String>>(&approved_perms),
        ) else {
            tracing::warn!(app = %app_id, "commands for agents: unreadable");
            continue;
        };
        let high_risk = perms.iter().any(|p| p == "process" || p == "root");
        let app = manifest.title_for("en");
        let fit = manifest.commands.into_iter().filter(|c| c.agent && allowed.contains(&c.id));
        for def in fit {
            let tool = tool_name(&app_id, &def.id);
            if !seen_tools.insert(tool.clone()) {
                tracing::warn!(app = %app_id, command = %def.id, %tool, "skipping duplicate agent tool name");
                continue;
            }
            offered.push(AgentCommand {
                tool,
                app_id: app_id.clone(),
                sha256: sha256.clone(),
                app: app.clone(),
                def,
                high_risk,
            });
        }
    }
    offered
}

/// Validated, ready-to-invoke agent command holding its concurrency slot and
/// verified lifecycle epoch.
pub struct PreparedCommand {
    _slot: tokio::sync::OwnedSemaphorePermit,
    command: AgentCommand,
    backend: Arc<Backend>,
    params: Value,
    grant: Grant,
    epoch: u64,
}

/// Validates [arguments], checks current consent/approval/halted state, and
/// loads the Wasm backend (re-verifying epoch, halted state, and consent after
/// any cold compile). Callers can write audit rows after `prepare` succeeds
/// before invoking [`execute`].
pub async fn prepare(state: &Arc<AppState>, command: &AgentCommand, arguments: &Value) -> Result<PreparedCommand, String> {
    let call = command.def.tool_call(Some("local".into()), arguments)?;
    let params = params_of(std::slice::from_ref(&command.def), &call).map_err(|e| e.explain())?;
    let Ok(slot) = state.apps.calls.clone().try_acquire_owned() else {
        return Err("too many calls to apps are running; try again".into());
    };
    let gone = || "the app is no longer there".to_string();
    // Before the package is read: a replacement meanwhile ends the call.
    let epoch = state.apps.probe_app_epoch(&command.app_id);
    if state.apps.halted(&command.app_id) {
        return Err(gone());
    }
    // Asked again: what was allowed when the tools were listed may not be now.
    if !offered(state).await.iter().any(|c| c.matches(command)) {
        return Err(gone());
    }
    let Approved { package_sha256, sha256, permissions, exec_allow, http_allow, settings, first_party, .. } =
        approved(state, &command.app_id)
            .await
            .map_err(|e| {
                tracing::warn!(app = %command.app_id, "reading approved app for agent command: {e}");
                "the app is unavailable".to_string()
            })?
            .ok_or_else(gone)?;
    if package_sha256 != command.sha256 {
        return Err(gone());
    }
    let (blobs, sha) = (state.blobs.clone(), sha256.clone());
    let backend = state.apps.backend_if_epoch(&command.app_id, &sha256, epoch, move || blobs.read_blocking(&sha).ok().flatten()).await.map_err(|e| {
        if state.apps.probe_app_epoch(&command.app_id) != epoch {
            return gone();
        }
        tracing::warn!(app = %command.app_id, "loading app backend for agent command: {e}");
        "the app is unavailable".to_string()
    })?;
    // Re-verify epoch, halted state, and consent after cold compilation.
    if state.apps.probe_app_epoch(&command.app_id) != epoch
        || state.apps.halted(&command.app_id)
        || !offered(state).await.iter().any(|c| c.matches(command))
    {
        return Err(gone());
    }
    let grant = Grant {
        state: state.clone(),
        app: command.app_id.clone(),
        user: 0,
        permissions,
        exec_allow,
        http_allow,
        settings,
        first_party,
        // The agent's transport was asked about before it got here.
        reach: Ok(()),
    };
    Ok(PreparedCommand { _slot: slot, command: command.clone(), backend, params, grant, epoch })
}

/// Runs a [`PreparedCommand`] with an optional cancellation token, returning
/// what it answered or a sanitized error for the agent to read.
/// Re-verifies epoch, halted state, and consent after any caller-side audit
/// write, and registers a per-app cancel token so concurrent consent
/// revocation stops the invocation immediately.
pub async fn execute(state: &Arc<AppState>, prepared: PreparedCommand, cancel: Option<Cancel>) -> Result<Option<String>, String> {
    let app_id = prepared.grant.app.clone();
    let cancel_guard = state.apps.register_agent_cancel(&app_id, cancel);
    if state.apps.probe_app_epoch(&app_id) != prepared.epoch
        || state.apps.halted(&app_id)
        || !offered(state).await.iter().any(|c| c.matches(&prepared.command))
    {
        return Err("the app is no longer there".into());
    }
    match prepared
        .backend
        .invoke(Kind::Command, "run", &prepared.params, Ctx::for_agent(prepared.grant, prepared.epoch, Some(cancel_guard.cancel())))
        .await
    {
        Ok(text) => Ok(text.as_str().map(str::to_string)),
        Err(Failure::App(e)) => Err(match error_code(&e) {
            ("permissionDenied", what) if what == "sudo" => {
                "it needs root, and an agent has no password for sudo; the person can run it from the desk".into()
            }
            (code, message) if message.is_empty() => code.to_string(),
            (code, message) => format!("{code}: {message}"),
        }),
        Err(Failure::Deadline) => Err("the app timed out".into()),
        Err(Failure::Cancelled) => Err("the call was cancelled".into()),
        Err(other) => {
            tracing::warn!(app = %app_id, "agent command failed: {other:?}");
            Err("the app failed".into())
        }
    }
}

/// Runs [command] with an agent's [arguments]: what it answers, or why it did
/// not run, for the agent to read. With the app's permissions and no password
/// for sudo.
pub async fn run(state: &Arc<AppState>, command: &AgentCommand, arguments: &Value) -> Result<Option<String>, String> {
    let prepared = prepare(state, command, arguments).await?;
    execute(state, prepared, None).await
}
