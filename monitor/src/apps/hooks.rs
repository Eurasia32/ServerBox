//! `sbm:app/hooks` for Monitor-installed Wasm apps: the machine this agent
//! runs on is the one server, told of as `local` over `local` (the target its
//! metrics and probes use too).
//!
//! - `server-connected`: the first sample after the agent started or after a
//!   sample failed, and once to an app approved or replaced since.
//! - `server-status`: a sample was taken, at most every
//!   [`STATUS_MIN_INTERVAL`] per app.
//! - `server-disconnected` and `server-error`: a sample failed, once until one
//!   succeeds; the first only when there was a connection to lose.
//!
//! `server-added` and `server-removed` are the App's: an agent has the one
//! server.
//!
//! Best effort, as in the App: an event is delivered once and a failure is
//! logged. Each app is visited on its own, one visit at a time, so a slow hook
//! holds back neither the monitoring loop nor another app; a visit ends with
//! the app's lifecycle epoch (removed, replaced, approved again).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use sbm_app_runtime::hooks::{
    DisconnectReason, HookEvent, HookKind, ServerErrorKind, ServerEvent, discovery_backoff,
};
use tokio::task::JoinSet;

use crate::api::app_backend::{Approved, approved};
use crate::api::server::AppState;
use crate::apps::runtime::{Ctx, Grant};
use crate::utils::lock::LockExt;

/// The App's throttle of the same event (`PluginHookDispatcher`).
pub const STATUS_MIN_INTERVAL: Duration = Duration::from_secs(10);

/// The one server an agent has, and how it is reached.
const LOCAL: &str = "local";

/// How the machine's samples go, as the apps are told of it.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Machine {
    /// None taken yet.
    #[default]
    Unknown,
    Up,
    Down,
}

/// How often each of these began, so an app is told of each once.
#[derive(Clone, Copy, Default)]
struct Turns {
    machine: Machine,
    connections: u64,
    /// Connections lost, and failures whether or not there was one.
    losses: u64,
    failures: u64,
}

/// What is known of one app since it was last approved or replaced.
#[derive(Default)]
struct AppHooks {
    /// The kinds it subscribed to, once it answered.
    kinds: Option<Vec<HookKind>>,
    /// Consecutive transient failures to learn them, and when to ask again.
    attempts: u32,
    retry_at: Option<Instant>,
    /// The turns it was last told of: 0 for none.
    connection: u64,
    loss: u64,
    failure: u64,
    status_at: Option<Instant>,
}

impl AppHooks {
    /// The kinds due, in the order they are told.
    fn due(&self, turns: Turns, now: Instant) -> Vec<HookKind> {
        let Some(kinds) = &self.kinds else { return Vec::new() };
        let status_due = self
            .status_at
            .is_none_or(|at| now.saturating_duration_since(at) >= STATUS_MIN_INTERVAL);
        let due = match turns.machine {
            Machine::Unknown => return Vec::new(),
            Machine::Up => [
                (HookKind::ServerConnected, self.connection != turns.connections),
                (HookKind::ServerStatus, status_due),
            ],
            Machine::Down => [
                (HookKind::ServerDisconnected, self.loss != turns.losses),
                (HookKind::ServerError, self.failure != turns.failures),
            ],
        };
        due.into_iter().filter(|(k, due)| *due && kinds.contains(k)).map(|(k, _)| k).collect()
    }

    fn worth_a_visit(&self, turns: Turns, now: Instant) -> bool {
        match self.kinds {
            Some(_) => !self.due(turns, now).is_empty(),
            None => self.retry_at.is_none_or(|at| now >= at),
        }
    }
}

/// `sbm:app/hooks` dispatch state, in [`super::Apps`].
#[derive(Default)]
pub struct Hooks {
    turns: Turns,
    apps: HashMap<String, AppHooks>,
    /// Apps being visited. Apart from `apps`: a visit outlives a
    /// [`Hooks::forget`] until it notices.
    visiting: HashSet<String>,
}

impl Hooks {
    fn sampled(&mut self, ok: bool) {
        let turns = &mut self.turns;
        match (ok, turns.machine) {
            (true, Machine::Up) | (false, Machine::Down) => {}
            (true, _) => {
                turns.machine = Machine::Up;
                turns.connections += 1;
            }
            (false, was) => {
                turns.machine = Machine::Down;
                turns.failures += 1;
                if was == Machine::Up {
                    turns.losses += 1;
                }
            }
        }
    }

    /// [app_id] was approved, replaced or removed: subscribed and told anew.
    pub fn forget(&mut self, app_id: &str) {
        self.apps.remove(app_id);
    }

    /// [`Self::forget`] for every app.
    pub fn forget_all(&mut self) {
        self.apps.clear();
    }

    fn begin_visit(&mut self, app_id: &str, now: Instant) -> bool {
        let turns = self.turns;
        self.apps.get(app_id).is_none_or(|a| a.worth_a_visit(turns, now))
            && self.visiting.insert(app_id.to_string())
    }

    /// The events due to [app_id], marked as delivered.
    fn claim(&mut self, app_id: &str, now: Instant) -> Vec<HookKind> {
        let turns = self.turns;
        let Some(app) = self.apps.get_mut(app_id) else { return Vec::new() };
        let due = app.due(turns, now);
        for kind in &due {
            match kind {
                HookKind::ServerConnected => app.connection = turns.connections,
                HookKind::ServerStatus => app.status_at = Some(now),
                HookKind::ServerDisconnected => app.loss = turns.losses,
                HookKind::ServerError => app.failure = turns.failures,
                HookKind::ServerAdded | HookKind::ServerRemoved => {}
            }
        }
        due
    }

    fn mark_status_sent(&mut self, app_id: &str, sent_at: Instant) {
        if let Some(app) = self.apps.get_mut(app_id) {
            app.status_at = Some(app.status_at.map_or(sent_at, |prev| prev.max(sent_at)));
        }
    }

    fn learned(&mut self, app_id: &str, kinds: Option<Vec<HookKind>>, now: Instant) {
        // A connection lost before the app was here is not its to hear of.
        let losses = self.turns.losses;
        let app = self
            .apps
            .entry(app_id.to_string())
            .or_insert_with(|| AppHooks { loss: losses, ..Default::default() });
        if kinds.is_some() {
            app.attempts = 0;
            app.retry_at = None;
        } else {
            app.attempts = app.attempts.saturating_add(1);
            app.retry_at = Some(now + discovery_backoff(app.attempts));
        }
        app.kinds = kinds;
    }
}

struct Visit {
    state: Arc<AppState>,
    app_id: String,
    epoch: u64,
}

impl Drop for Visit {
    fn drop(&mut self) {
        self.state.apps.hooks.locked().visiting.remove(&self.app_id);
    }
}

impl Visit {
    fn current(&self) -> bool {
        self.state.apps.probe_app_epoch(&self.app_id) == self.epoch
    }

    /// Runs [f] on the hook state while the app is still the one visited.
    /// `Apps::remove_plugin_probes` ends the epoch before it calls
    /// [`Hooks::forget`], so nothing of a replaced app is left behind.
    fn update<T>(&self, f: impl FnOnce(&mut Hooks) -> T) -> Option<T> {
        let mut hooks = self.state.apps.hooks.locked();
        self.current().then(|| f(&mut hooks))
    }

    async fn run(self, now: Instant) {
        let cancel = self.state.apps.background_cancel_rx(&self.app_id);
        let app = match approved(&self.state, &self.app_id).await {
            Ok(Some(app)) => app,
            Ok(None) => return,
            Err(e) => {
                tracing::warn!(app = %self.app_id, "hooks: {e}");
                return;
            }
        };
        let blobs = self.state.blobs.clone();
        let sha = app.sha256.clone();
        let backend = match self
            .state
            .apps
            .backend(&app.sha256, move || blobs.read_blocking(&sha).ok().flatten())
            .await
        {
            Ok(backend) => backend,
            Err(e) => {
                tracing::warn!(app = %self.app_id, "hooks: app backend: {e}");
                self.update(|h| h.learned(&self.app_id, None, now));
                return;
            }
        };

        // Each call holds an instance, so the slot is taken for all of them.
        let Ok(_slot) = self.state.apps.hook_slots.acquire().await else { return };
        let known = self.state.apps.hooks.locked().apps.get(&self.app_id).is_some_and(|a| a.kinds.is_some());
        if !known {
            if !self.current() || self.state.apps.halted(&self.app_id) {
                return;
            }
            let kinds = if backend.has_hooks() {
                backend.hooks_subscribed(&self.state, &self.app_id, self.epoch, cancel.clone()).await
            } else {
                Some(Vec::new())
            };
            if kinds.is_none() {
                tracing::warn!(app = %self.app_id, "hooks.subscribed failed, asked again later");
            }
            self.update(|h| h.learned(&self.app_id, kinds, now));
        }

        for kind in self.update(|h| h.claim(&self.app_id, now)).unwrap_or_default() {
            if !self.current() || self.state.apps.halted(&self.app_id) {
                return;
            }
            let Some(event) = event(kind) else { continue };
            if kind == HookKind::ServerStatus {
                let sent_at = now.max(Instant::now());
                self.update(|h| h.mark_status_sent(&self.app_id, sent_at));
            }
            let ctx = Ctx::for_hook(self.grant(&app), self.epoch);
            if let Err(e) = backend.invoke_hook(&event, ctx, cancel.clone()).await {
                tracing::warn!(app = %self.app_id, hook = ?kind, "hook failed: {e:?}");
            }
        }
    }

    fn grant(&self, app: &Approved) -> Grant {
        Grant {
            state: self.state.clone(),
            app: self.app_id.clone(),
            user: 0,
            permissions: app.permissions.clone(),
            exec_allow: app.exec_allow.clone(),
            http_allow: app.http_allow.clone(),
            first_party: app.first_party,
            // The agent itself, over no link.
            reach: Ok(()),
        }
    }
}

/// The event of a [kind] [`AppHooks::due`] gives.
fn event(kind: HookKind) -> Option<HookEvent> {
    let server_id = LOCAL.to_string();
    let server = || ServerEvent { server_id: LOCAL.into(), transport: LOCAL.into() };
    Some(match kind {
        HookKind::ServerConnected => HookEvent::ServerConnected(server()),
        HookKind::ServerStatus => HookEvent::ServerStatus(server()),
        HookKind::ServerDisconnected => {
            HookEvent::ServerDisconnected { server_id, reason: DisconnectReason::Failed }
        }
        HookKind::ServerError => HookEvent::ServerError { server_id, error: ServerErrorKind::Status },
        HookKind::ServerAdded | HookKind::ServerRemoved => return None,
    })
}

/// A sample was taken ([ok]) or failed: tells the apps, detached from the
/// monitoring loop.
pub fn spawn_sampled(state: Arc<AppState>, ok: bool) {
    tokio::spawn(async move { sampled_at(&state, ok, Instant::now()).await });
}

/// [`spawn_sampled`] at [now], done once every visit it began is.
pub async fn sampled_at(state: &Arc<AppState>, ok: bool, now: Instant) {
    state.apps.hooks.locked().sampled(ok);
    let ids: Vec<String> = match sqlx::query_scalar(
        "SELECT p.app_id FROM desk_app_package p \
         JOIN desk_app_file f ON f.app_id = p.app_id AND f.path = 'backend.wasm' \
         WHERE p.approved_permissions IS NOT NULL",
    )
    .fetch_all(&state.db)
    .await
    {
        Ok(ids) => ids,
        Err(e) => {
            tracing::warn!("hooks: {e}");
            return;
        }
    };
    let mut visits = JoinSet::new();
    for app_id in ids {
        // Capture epoch BEFORE checking halted so a concurrent revocation or
        // replacement invalidates this visit.
        let epoch = state.apps.probe_app_epoch(&app_id);
        if state.apps.halted(&app_id) || !state.apps.hooks.locked().begin_visit(&app_id, now) {
            continue;
        }
        visits.spawn(Visit { state: state.clone(), app_id, epoch }.run(now));
    }
    while visits.join_next().await.is_some() {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use HookKind::{ServerConnected, ServerDisconnected, ServerError, ServerStatus};

    const APP: &str = "acme.notes";

    fn hooks(kinds: &[HookKind]) -> Hooks {
        let mut hooks = Hooks::default();
        hooks.sampled(true);
        hooks.learned(APP, Some(kinds.to_vec()), Instant::now());
        hooks
    }

    #[test]
    fn connected_comes_first_and_once_a_connection() {
        let mut h = hooks(&[ServerStatus, ServerConnected]);
        let t0 = Instant::now();
        assert_eq!(h.claim(APP, t0), [ServerConnected, ServerStatus]);
        h.sampled(true);
        assert_eq!(h.claim(APP, t0), []);
        // Failed twice in a row: one connection lost, one made.
        h.sampled(false);
        h.sampled(false);
        assert_eq!(h.claim(APP, t0), []);
        h.sampled(true);
        assert_eq!(h.claim(APP, t0), [ServerConnected]);
        assert_eq!(h.claim(APP, t0), []);
    }

    #[test]
    fn an_outage_is_told_once_and_a_loss_only_after_a_connection() {
        let t0 = Instant::now();
        let mut h = hooks(&[ServerError, ServerDisconnected]);
        assert_eq!(h.claim(APP, t0), []);
        h.sampled(false);
        assert_eq!(h.claim(APP, t0), [ServerDisconnected, ServerError]);
        h.sampled(false);
        assert_eq!(h.claim(APP, t0), []);

        // An app that comes while it lasts hears that it fails, not that it was lost.
        h.learned("acme.late", Some(vec![ServerDisconnected, ServerError]), t0);
        assert_eq!(h.claim("acme.late", t0), [ServerError]);

        h.sampled(true);
        h.sampled(false);
        assert_eq!(h.claim(APP, t0), [ServerDisconnected, ServerError]);
        assert_eq!(h.claim("acme.late", t0), [ServerDisconnected, ServerError]);

        // Failing since the agent started: nothing was lost.
        let mut h = Hooks::default();
        h.sampled(false);
        h.learned(APP, Some(vec![ServerDisconnected, ServerError]), t0);
        assert_eq!(h.claim(APP, t0), [ServerError]);
    }

    #[test]
    fn status_is_throttled_by_app() {
        let mut h = hooks(&[ServerStatus]);
        h.learned("acme.other", Some(vec![ServerStatus]), Instant::now());
        let t0 = Instant::now();
        assert_eq!(h.claim(APP, t0), [ServerStatus]);
        let soon = t0 + STATUS_MIN_INTERVAL - Duration::from_millis(1);
        assert_eq!(h.claim(APP, soon), []);
        assert_eq!(h.claim("acme.other", soon), [ServerStatus]);
        assert_eq!(h.claim(APP, t0 + STATUS_MIN_INTERVAL), [ServerStatus]);
    }

    #[test]
    fn an_app_is_visited_alone_and_only_for_something() {
        let mut h = Hooks::default();
        h.sampled(true);
        let t0 = Instant::now();
        assert!(h.begin_visit(APP, t0));
        assert!(!h.begin_visit(APP, t0));
        // Replaced while visited: the visit is still the only one.
        h.forget(APP);
        assert!(!h.begin_visit(APP, t0));
        h.visiting.clear();

        // Not learned: left alone until it is asked again.
        h.learned(APP, None, t0);
        assert!(!h.begin_visit(APP, t0));
        assert!(h.begin_visit(APP, t0 + discovery_backoff(1)));
        h.visiting.clear();

        // Subscribed to nothing: never again, until it is replaced.
        h.learned(APP, Some(Vec::new()), t0);
        assert!(!h.begin_visit(APP, t0 + Duration::from_secs(3600)));
        h.forget(APP);
        assert!(h.begin_visit(APP, t0));
    }

    #[test]
    fn what_is_due_has_an_event() {
        for kind in [ServerConnected, ServerStatus, ServerDisconnected, ServerError] {
            assert_eq!(event(kind).map(|e| e.kind()), Some(kind));
        }
    }
}
