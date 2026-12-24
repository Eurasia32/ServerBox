//! [`define_hooks!`]: `sbm:app/hooks` written as one handler per event.

/// Implements `sbm:app/hooks` for a plugin from the events it handles:
/// `subscribed` answers exactly those, so an event never lacks its handler nor
/// a handler its subscription.
///
/// Takes the plugin's type, its generated `exports::sbm::app::hooks` module and
/// an arm for each event, named as in `HookEvent`. An arm answers
/// `Result<(), Error>`, and may use `?`.
///
/// ```ignore
/// sbm_plugin_sdk::define_hooks!(MyPlugin, exports::sbm::app::hooks, {
///     ServerConnected(ev) => kv::set_json("last", &ev.server_id),
///     ContainerChanged(ev) => {
///         if ev.ok { note(&ev.target, &ev.action)?; }
///         Ok(())
///     },
///     AppBackground => flush(),
/// });
/// ```
///
/// Which host sends which event, and which need the `events` permission, is in
/// `docs/src/content/docs/development/plugins.md`.
#[macro_export]
macro_rules! define_hooks {
    ($plugin:ty, $hooks:path, { $($kind:ident $(($ev:pat))? => $body:expr),+ $(,)? }) => {
        const _: () = {
            use $hooks as wit_hooks;

            impl wit_hooks::Guest for $plugin {
                fn subscribed() -> Result<Vec<wit_hooks::HookKind>, wit_hooks::Error> {
                    Ok(vec![$(wit_hooks::HookKind::$kind),+])
                }

                fn on_event(event: wit_hooks::HookEvent) -> Result<(), wit_hooks::Error> {
                    match event {
                        $(wit_hooks::HookEvent::$kind $(($ev))? => $body,)+
                        // Not subscribed to.
                        #[allow(unreachable_patterns)]
                        _ => Ok(()),
                    }
                }
            }
        };
    };
}

#[cfg(test)]
mod tests {
    /// What `wit_bindgen` generates, as far as the macro reads it.
    #[allow(dead_code)]
    mod hooks {
        pub type Error = String;

        #[derive(Debug, PartialEq)]
        pub enum HookKind {
            ServerAdded,
            ServerRemoved,
            AppForeground,
        }

        pub enum HookEvent {
            ServerAdded(String),
            ServerRemoved(String),
            AppForeground,
        }

        pub trait Guest {
            fn subscribed() -> Result<Vec<HookKind>, Error>;
            fn on_event(event: HookEvent) -> Result<(), Error>;
        }
    }

    use hooks::{Guest, HookEvent, HookKind};

    struct Plugin;

    fn known(id: &str) -> Result<(), String> {
        (id == "a").then_some(()).ok_or_else(|| format!("unknown {id}"))
    }

    define_hooks!(Plugin, hooks, {
        ServerAdded(id) => {
            known(&id)?;
            Ok(())
        },
        AppForeground => Err("front".into()),
    });

    #[test]
    fn the_handled_events_are_the_subscribed_ones() {
        assert_eq!(Plugin::subscribed().unwrap(), [HookKind::ServerAdded, HookKind::AppForeground]);
        assert_eq!(Plugin::on_event(HookEvent::ServerAdded("a".into())), Ok(()));
        assert_eq!(Plugin::on_event(HookEvent::ServerAdded("b".into())), Err("unknown b".into()));
        assert_eq!(Plugin::on_event(HookEvent::AppForeground), Err("front".into()));
        assert_eq!(Plugin::on_event(HookEvent::ServerRemoved("a".into())), Ok(()));
    }
}
