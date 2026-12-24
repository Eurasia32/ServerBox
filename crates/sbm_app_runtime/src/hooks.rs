//! Typed host lifecycle hooks for `sbm:app/hooks@0.1.0`.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use wasmtime::component::Val;

use crate::runtime::{AppError, InvokeError};

/// First wait before `hooks.subscribed()` is asked again after a transient
/// failure; doubled per consecutive failure up to [`DISCOVERY_MAX_BACKOFF`].
pub const DISCOVERY_BASE_BACKOFF: Duration = Duration::from_secs(30);
pub const DISCOVERY_MAX_BACKOFF: Duration = Duration::from_secs(300);

/// Supported lifecycle hook kinds declared by `sbm:app/hooks.subscribed()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HookKind {
    ServerConnected,
    ServerStatus,
}

impl HookKind {
    /// The kind [name] stands for, or `None` for one this host does not know.
    pub fn from_wit_enum(name: &str) -> Option<Self> {
        match name {
            "server-connected" => Some(Self::ServerConnected),
            "server-status" => Some(Self::ServerStatus),
            _ => None,
        }
    }
}

/// Payload carried by server lifecycle events.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerEvent {
    pub server_id: String,
    pub transport: String,
}

/// Typed lifecycle event delivered to `sbm:app/hooks.on-event`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum HookEvent {
    ServerConnected(ServerEvent),
    ServerStatus(ServerEvent),
}

impl HookEvent {
    pub const fn kind(&self) -> HookKind {
        match self {
            Self::ServerConnected(_) => HookKind::ServerConnected,
            Self::ServerStatus(_) => HookKind::ServerStatus,
        }
    }
}

/// Decodes `list<hook-kind>` returned by `sbm:app/hooks.subscribed()`. A kind
/// this host does not know (a plugin built against a newer contract) is
/// skipped, so the plugin still gets the events this host does send.
pub fn decode_subscribed_hooks_val(val: &Val) -> Result<Vec<HookKind>, String> {
    let Val::List(items) = val else {
        return Err("hooks.subscribed did not return list<hook-kind>".into());
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let Val::Enum(name) = item else {
            return Err("hook-kind must be an enum".into());
        };
        if let Some(kind) = HookKind::from_wit_enum(name)
            && !out.contains(&kind)
        {
            out.push(kind);
        }
    }
    Ok(out)
}

/// What a `hooks.subscribed()` answer settles on for this plugin generation:
/// its kinds, none for a deterministic failure (a trap, its own refusal), or
/// `None` when the failure is transient and it should be asked again after
/// [`discovery_backoff`].
pub fn settle_subscription(answer: Result<Vec<HookKind>, InvokeError>) -> Option<Vec<HookKind>> {
    match answer {
        Ok(kinds) => Some(kinds),
        Err(InvokeError::App(
            AppError::Unavailable(_) | AppError::DeadlineExceeded | AppError::Cancelled,
        )) => None,
        Err(InvokeError::App(_) | InvokeError::Trap(_) | InvokeError::InvalidArguments(_)) => {
            Some(Vec::new())
        }
        Err(_) => None,
    }
}

/// How long to wait after the [failures]th consecutive transient failure of
/// `hooks.subscribed()`.
pub fn discovery_backoff(failures: u32) -> Duration {
    let shift = failures.saturating_sub(1).min(4);
    DISCOVERY_BASE_BACKOFF
        .saturating_mul(1u32 << shift)
        .min(DISCOVERY_MAX_BACKOFF)
}

/// Encodes a [`HookEvent`] into the WIT `Val` expected by `sbm:app/hooks.on-event`.
pub fn encode_hook_event_val(event: &HookEvent) -> Val {
    match event {
        HookEvent::ServerConnected(ev) => Val::Variant(
            "server-connected".into(),
            Some(Box::new(encode_server_event_val(ev))),
        ),
        HookEvent::ServerStatus(ev) => Val::Variant(
            "server-status".into(),
            Some(Box::new(encode_server_event_val(ev))),
        ),
    }
}

fn encode_server_event_val(ev: &ServerEvent) -> Val {
    Val::Record(vec![
        ("server-id".into(), Val::String(ev.server_id.clone())),
        ("transport".into(), Val::String(ev.transport.clone())),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_and_dedups_subscribed_hooks() {
        let val = Val::List(vec![
            Val::Enum("server-connected".into()),
            Val::Enum("server-status".into()),
            Val::Enum("server-connected".into()),
        ]);
        assert_eq!(
            decode_subscribed_hooks_val(&val).unwrap(),
            vec![HookKind::ServerConnected, HookKind::ServerStatus]
        );
    }

    #[test]
    fn a_kind_of_a_newer_contract_is_skipped() {
        let val = Val::List(vec![
            Val::Enum("server-of-tomorrow".into()),
            Val::Enum("server-status".into()),
        ]);
        assert_eq!(
            decode_subscribed_hooks_val(&val).unwrap(),
            vec![HookKind::ServerStatus]
        );
        assert!(decode_subscribed_hooks_val(&Val::List(vec![Val::Bool(true)])).is_err());
    }

    #[test]
    fn a_transient_discovery_failure_is_asked_again_and_a_trap_is_not() {
        let kinds = vec![HookKind::ServerStatus];
        assert_eq!(settle_subscription(Ok(kinds.clone())), Some(kinds));
        assert_eq!(settle_subscription(Err(InvokeError::DeadlineExceeded)), None);
        assert_eq!(settle_subscription(Err(InvokeError::App(AppError::Unavailable("busy".into())))), None);
        assert_eq!(settle_subscription(Err(InvokeError::Trap("unreachable".into()))), Some(Vec::new()));
        assert_eq!(
            settle_subscription(Err(InvokeError::App(AppError::PermissionDenied("process".into())))),
            Some(Vec::new())
        );
        assert_eq!(discovery_backoff(1), DISCOVERY_BASE_BACKOFF);
        assert_eq!(discovery_backoff(2), DISCOVERY_BASE_BACKOFF * 2);
        assert_eq!(discovery_backoff(u32::MAX), DISCOVERY_MAX_BACKOFF);
    }

    #[test]
    fn encodes_hook_event_variant() {
        let ev = HookEvent::ServerConnected(ServerEvent {
            server_id: "srv-1".into(),
            transport: "ssh".into(),
        });
        assert_eq!(ev.kind(), HookKind::ServerConnected);
        let Val::Variant(tag, Some(inner)) = encode_hook_event_val(&ev) else {
            panic!("expected variant");
        };
        assert_eq!(tag, "server-connected");
        let Val::Record(fields) = inner.as_ref() else {
            panic!("expected record");
        };
        assert_eq!(fields[0], ("server-id".into(), Val::String("srv-1".into())));
        assert_eq!(fields[1], ("transport".into(), Val::String("ssh".into())));
    }
}
