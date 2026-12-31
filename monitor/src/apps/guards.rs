//! Installed apps asked before something is done to this machine
//! (`sbm:app/guards`), for the panel or an MCP client. What a command line does,
//! Agent mode's included, is not asked about.

use std::sync::{Arc, Mutex};

use ntex::web::HttpResponse;
use sbm_app_runtime::guards::{GUARD_PERMISSION, GuardDef, GuardKind, GuardedAction, Objection, TargetAction, ask_all};
use sbm_app_runtime::package::Manifest;
use sbm_app_runtime::runtime::InvokeError;
use serde_json::{Value, json};
use tokio::time::{Instant, timeout_at};

use crate::api::app_backend::approved;
use crate::api::server::AppState;
use crate::apps::hooks::LOCAL;
use crate::apps::runtime::{Ctx, Grant};

/// An app that guards something.
struct Guard {
    app_id: String,
    title: String,
    def: Arc<Mutex<GuardDef>>,
}

/// Whether the apps that guard [action] let it be done; else those that object.
pub async fn check(state: &Arc<AppState>, action: &GuardedAction) -> Result<(), Vec<Objection>> {
    let kind = action.kind();
    let guards = guards(state, kind).await.map_err(|e| {
        tracing::error!("guards: {e}");
        vec![Objection { id: "serverbox.monitor".into(), title: "ServerBox Monitor".into(), reason: None }]
    })?;
    let params = Arc::new(action.params(LOCAL));
    let calls = guards
        .into_iter()
        .map(|guard| {
            let call = ask(state.clone(), guard.app_id.clone(), kind, guard.def.clone(), params.clone());
            (guard, call)
        })
        .collect();
    let objections: Vec<_> = ask_all(calls)
        .await
        .into_iter()
        .filter_map(|(guard, answer)| {
            if let Err(e) = &answer {
                tracing::warn!(app = %guard.app_id, "guard failed: {e:?}");
            }
            let def = guard.def.lock().unwrap_or_else(|e| e.into_inner()).clone();
            def.objection(&guard.app_id, &guard.title, answer)
        })
        .collect();
    if objections.is_empty() { Ok(()) } else { Err(objections) }
}

/// The approved apps that guard actions of [kind], by id.
async fn guards(state: &AppState, kind: GuardKind) -> Result<Vec<Guard>, sqlx::Error> {
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT app_id, manifest, approved_permissions FROM desk_app_package \
         WHERE approved_permissions IS NOT NULL AND json_extract(manifest, '$.guards') IS NOT NULL ORDER BY app_id",
    )
    .fetch_all(&state.db)
    .await?;
    let guards = rows.into_iter().filter(|(app_id, _, _)| !state.apps.halted(app_id)).filter_map(|(app_id, manifest, perms)| {
        let perms: Vec<String> = serde_json::from_str(&perms).ok()?;
        if !perms.iter().any(|p| p == GUARD_PERMISSION) {
            return None;
        }
        let manifest: Manifest = serde_json::from_str(&manifest).ok()?;
        let title = manifest.title_for("en");
        let def = manifest.guards.filter(|g| g.actions.contains(&kind))?;
        Some(Guard { app_id, title, def: Arc::new(Mutex::new(def)) })
    });
    Ok(guards.collect())
}

/// Reconciles a guard outcome against live app state before applying
/// `def_slot.objection`: if the app was halted, removed, unapproved, lost
/// `"guard"`, or stopped guarding [kind] while in flight, returns `allow`;
/// when replaced by a version that still guards [kind], refreshes [def_slot]
/// and preserves [outcome] (so an explicit `Deny` or fail-closed refusal is
/// never dropped).
async fn reconcile_outcome(
    state: &AppState,
    app_id: &str,
    kind: GuardKind,
    def_slot: &Mutex<GuardDef>,
    deadline: Instant,
    outcome: Result<Value, InvokeError>,
) -> Result<Value, InvokeError> {
    if matches!(&outcome, Ok(v) if v["tag"] == "allow") {
        return outcome;
    }
    if state.apps.halted(app_id) {
        return Ok(json!({ "tag": "allow" }));
    }
    let lookup = match timeout_at(deadline, approved(state, app_id)).await {
        Ok(Ok(app)) => app,
        Ok(Err(e)) => {
            return if outcome.is_ok() { outcome } else { Err(InvokeError::Trap(e.to_string())) };
        }
        Err(_) => {
            return if outcome.is_ok() { outcome } else { Err(InvokeError::DeadlineExceeded) };
        }
    };
    let Some(app) = lookup else {
        return Ok(json!({ "tag": "allow" }));
    };
    if !app.permissions.iter().any(|p| p == GUARD_PERMISSION) {
        return Ok(json!({ "tag": "allow" }));
    }
    let Some(current_def) = app.guards.filter(|g| g.actions.contains(&kind)) else {
        return Ok(json!({ "tag": "allow" }));
    };
    *def_slot.lock().unwrap_or_else(|e| e.into_inner()) = current_def;
    outcome
}

async fn ask(
    state: Arc<AppState>,
    app_id: String,
    kind: GuardKind,
    def_slot: Arc<Mutex<GuardDef>>,
    params: Arc<Value>,
) -> Result<Value, InvokeError> {
    let initial_def = def_slot.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let deadline = Instant::now() + initial_def.timeout();
    let (outcome, effective_deadline) =
        ask_once(&state, &app_id, kind, &def_slot, &params, deadline).await;
    reconcile_outcome(&state, &app_id, kind, &def_slot, effective_deadline, outcome).await
}

async fn ask_once(
    state: &Arc<AppState>,
    app_id: &str,
    kind: GuardKind,
    def_slot: &Mutex<GuardDef>,
    params: &Value,
    deadline: Instant,
) -> (Result<Value, InvokeError>, Instant) {
    let failed = |e: String| InvokeError::Trap(e);
    // Before the package is read: a replacement or halt meanwhile ends the call.
    let epoch = state.apps.probe_app_epoch(app_id);
    if state.apps.halted(app_id) {
        // Halted (withdrawn/tripped) apps are skipped by `guards()` and must
        // not fail-closed block actions if they transition right after listing.
        return (Ok(json!({ "tag": "allow" })), deadline);
    }
    let Some(cancel) = state.apps.background_cancel_rx_if_epoch(app_id, epoch) else {
        return (Err(InvokeError::Cancelled), deadline);
    };
    let app = match timeout_at(deadline, approved(state, app_id)).await {
        Ok(Ok(Some(app))) => app,
        Ok(Ok(None)) => return (Ok(json!({ "tag": "allow" })), deadline),
        Ok(Err(e)) => return (Err(failed(e.to_string())), deadline),
        Err(_) => return (Err(InvokeError::DeadlineExceeded), deadline),
    };
    if !app.permissions.iter().any(|p| p == GUARD_PERMISSION) {
        return (Ok(json!({ "tag": "allow" })), deadline);
    }
    let Some(current_def) = app.guards.filter(|g| g.actions.contains(&kind)) else {
        return (Ok(json!({ "tag": "allow" })), deadline);
    };
    *def_slot.lock().unwrap_or_else(|e| e.into_inner()) = current_def.clone();
    let effective_deadline = deadline.min(Instant::now() + current_def.timeout());
    let Some(app_sem) = state.apps.guard_app_semaphore_if_epoch(app_id, epoch) else {
        return (Err(InvokeError::Cancelled), effective_deadline);
    };
    let _app_slot = match timeout_at(effective_deadline, app_sem.acquire_owned()).await {
        Ok(Ok(permit)) => permit,
        Ok(Err(e)) => return (Err(failed(e.to_string())), effective_deadline),
        Err(_) => return (Err(InvokeError::DeadlineExceeded), effective_deadline),
    };
    let _slot = match timeout_at(effective_deadline, state.apps.guard_slots.clone().acquire_owned()).await {
        Ok(Ok(permit)) => permit,
        Ok(Err(e)) => return (Err(failed(e.to_string())), effective_deadline),
        Err(_) => return (Err(InvokeError::DeadlineExceeded), effective_deadline),
    };
    let (blobs, sha) = (state.blobs.clone(), app.sha256.clone());
    let backend = match timeout_at(
        effective_deadline,
        state.apps.backend_if_epoch(app_id, &app.sha256, epoch, move || blobs.read_blocking(&sha).ok().flatten()),
    )
    .await
    {
        Ok(Ok(b)) => b,
        Ok(Err(e)) => {
            let err = if state.apps.probe_app_epoch(app_id) != epoch {
                InvokeError::Cancelled
            } else {
                failed(e.to_string())
            };
            return (Err(err), effective_deadline);
        }
        Err(_) => return (Err(InvokeError::DeadlineExceeded), effective_deadline),
    };
    if state.apps.halted(app_id) {
        return (Ok(json!({ "tag": "allow" })), effective_deadline);
    }
    if state.apps.probe_app_epoch(app_id) != epoch {
        return (Err(InvokeError::Cancelled), effective_deadline);
    }
    let remaining = effective_deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return (Err(InvokeError::DeadlineExceeded), effective_deadline);
    }
    let grant = Grant {
        state: state.clone(),
        app: app_id.to_string(),
        user: 0,
        permissions: app.permissions,
        exec_allow: app.exec_allow,
        http_allow: app.http_allow,
        settings: app.settings,
        first_party: app.first_party,
        // The agent itself, over no link.
        reach: Ok(()),
    };
    let outcome = backend.guard(params, &current_def, remaining, Ctx::for_hook(grant, epoch), cancel).await;
    (outcome, effective_deadline)
}

/// What is about to be done to the web app [id].
pub fn stack(id: &str, action: &str) -> GuardedAction {
    GuardedAction::Stack(TargetAction { target: id.into(), action: action.into() })
}

/// The apps that object, for an audit row: never what they said.
pub fn ids(objections: &[Objection]) -> String {
    objections.iter().map(|o| o.id.as_str()).collect::<Vec<_>>().join(", ")
}

/// `409 {"error":"guarded","objections":[…]}`.
pub fn refused(objections: &[Objection]) -> HttpResponse {
    HttpResponse::Conflict().json(&json!({ "error": "guarded", "objections": objections }))
}
