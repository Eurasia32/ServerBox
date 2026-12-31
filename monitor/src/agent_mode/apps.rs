//! Installed apps' commands the owner allows an agent (`apps::agent`), as tools
//! of a task: each through its permission mode, as any other program's tool.

use std::sync::Arc;

use fl_pi_llm::host::{BoxFuture, Cancel, Tool, ToolCall, ToolDef, ToolResult};
use serde_json::json;

use super::mcp::{allowed, sanitize_display, shown_args};
use super::permissions::Effect;
use super::Flow;
use crate::api::server::AppState;
use crate::api::ws::audit::Outcome;
use crate::apps::agent::{self, AgentCommand};

/// What [flow] may call of the installed apps.
pub(super) async fn tools(state: &Arc<AppState>, flow: &Arc<Flow>) -> Vec<Arc<dyn Tool>> {
    let offered = agent::offered(state).await;
    offered.into_iter().map(|command| Arc::new(AppCommand { state: state.clone(), flow: flow.clone(), command }) as Arc<dyn Tool>).collect()
}

struct AppCommand {
    state: Arc<AppState>,
    flow: Arc<Flow>,
    command: AgentCommand,
}

impl Tool for AppCommand {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: self.command.tool.clone(),
            label: Some(sanitize_display(&self.command.label())),
            description: self.command.def.tool_description(&self.command.app),
            parameters: self.command.def.tool_schema(),
            sequential: true,
        }
    }

    fn execute(&self, call: ToolCall, cancel: Cancel) -> BoxFuture<'_, Result<ToolResult, String>> {
        Box::pin(async move {
            super::tools::may_run(&self.state, &self.flow).await?;
            // Resolve the live offered command right before asking approval so
            // any permission escalation (e.g. gaining `process`/`root`) since
            // the session began elevates the effect to `Effect::Danger`.
            let current = agent::offered(&self.state)
                .await
                .into_iter()
                .find(|c| c.app_id == self.command.app_id && c.def.id == self.command.def.id)
                .ok_or_else(|| "the app is no longer there".to_string())?;
            let hub = &self.state.agent;
            let title = sanitize_display(&current.label());
            hub.step_begin(&self.flow, &call.id, &title, "system");
            hub.persist(&self.flow).await;
            let effect = if current.def.destructive || current.high_risk { Effect::Danger } else { Effect::Change };
            let shown = format!("{title} {}", shown_args(&call));
            let r = match allowed(&self.state, &self.flow, &call, &title, shown, effect).await {
                Ok(true) => {
                    // Asked and answered: the account and the transport rule are checked again, now.
                    match super::tools::may_run(&self.state, &self.flow).await {
                        Ok(()) => match agent::prepare(&self.state, &current, &call.args).await {
                            Ok(prepared) => {
                                super::tools::record(
                                    &self.state,
                                    &format!("app {} command {}", current.app_id, current.def.id),
                                    Outcome::Ok,
                                )
                                .await;
                                agent::execute(&self.state, prepared, Some(cancel))
                                    .await
                                    .map(|text| ToolResult::text(text.unwrap_or_else(|| "Done.".into())))
                            }
                            Err(e) => Err(e),
                        },
                        Err(e) => Err(e),
                    }
                }
                Ok(false) => Ok(ToolResult::text("The person declined. Nothing was run; change nothing else for this step.")
                    .with_details(json!({ "declined": true }))),
                Err(e) => Err(e),
            };
            hub.step_state(
                &self.flow,
                &call.id,
                match &r {
                    Ok(r) if r.details["declined"] == true => "cancelled",
                    Ok(_) => "done",
                    Err(_) => "failed",
                },
            );
            r
        })
    }
}
