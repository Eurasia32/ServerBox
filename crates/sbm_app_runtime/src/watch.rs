//! Metrics a plugin is told of when they change (`watchMetrics` in
//! `manifest.json`, `hook-event.metrics-changed`): its own notice of what the
//! host and other plugins publish, instead of a probe that reads it again.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::{Duration, Instant};

use crate::metrics::{MetricSample, MetricValue, valid_metric_key};

/// The permission that lets a plugin read the metrics it does not publish.
pub const WATCH_PERMISSION: &str = "status";

/// Between two notices to one plugin about one server.
pub const WATCH_MIN_INTERVAL: Duration = Duration::from_secs(10);

const MAX_PATTERNS: usize = 16;
/// Keys in one notice; the rest are in the next.
const MAX_KEYS: usize = 64;

/// Checks the patterns a manifest with [permissions] declares: a key, or the
/// start of some followed by `.*`.
pub fn validate_watch(patterns: &[String], permissions: &[String]) -> Result<(), String> {
    if patterns.is_empty() {
        return Ok(());
    }
    if patterns.len() > MAX_PATTERNS {
        return Err(format!("watchMetrics: more than {MAX_PATTERNS}"));
    }
    for pattern in patterns {
        let (key, wildcard) = match pattern.strip_suffix(".*") {
            Some(prefix) => (prefix, true),
            None => (pattern.as_str(), false),
        };
        if !valid_metric_key(key) {
            return Err(format!("watchMetrics: invalid `{pattern}`"));
        }
        let segments = key.split('.').count();
        let valid_scope = if key == "core" {
            // Bare `"core"` cannot match any published metric (`core.<name>`).
            wildcard
        } else if key.starts_with("core.") {
            true
        } else if key.starts_with("plugin.") {
            // Plugin metrics are `plugin.<pub>.<name>.<metric>`: a wildcard
            // needs at least `plugin.<pub>.<name>.*` (3 segments), an exact
            // key needs at least 4 segments.
            if wildcard { segments >= 3 } else { segments >= 4 }
        } else {
            false
        };
        if !valid_scope {
            return Err(format!("watchMetrics: invalid `{pattern}`"));
        }
    }
    if !permissions.iter().any(|p| p == WATCH_PERMISSION) {
        return Err(format!("watchMetrics needs the `{WATCH_PERMISSION}` permission"));
    }
    Ok(())
}

/// Whether [key] is one [pattern] asks for.
pub fn matches(pattern: &str, key: &str) -> bool {
    match pattern.strip_suffix(".*") {
        Some(prefix) => key.strip_prefix(prefix).is_some_and(|rest| rest.starts_with('.')),
        None => pattern == key,
    }
}

type Labels = Vec<(String, String)>;

/// What one plugin was last told of one server.
#[derive(Default)]
struct Told {
    at: Option<Instant>,
    values: BTreeMap<(String, Labels), MetricValue>,
}

/// Every plugin's, by plugin and server, with monotonic epochs bumped on
/// `forget_*` so stale callers cannot re-insert cleared watch entries.
#[derive(Default)]
pub(crate) struct Watches {
    told: HashMap<(String, String), Told>,
    global_epoch: u64,
    plugin_epochs: HashMap<String, u64>,
}

impl Watches {
    /// Current watch-invalidation epoch for [plugin].
    pub fn epoch(&self, plugin: &str) -> u64 {
        self.global_epoch
            .wrapping_add(self.plugin_epochs.get(plugin).copied().unwrap_or(0))
    }

    /// The keys of [samples] with another value than [plugin] was last told of
    /// [target], or gone since; none sooner than [`WATCH_MIN_INTERVAL`].
    #[cfg(test)]
    pub fn changed(&mut self, plugin: &str, target: &str, samples: Vec<MetricSample>, now: Instant) -> Vec<String> {
        self.changed_if_epoch(plugin, None, target, samples, now)
    }

    /// Like [`Self::changed`], returning empty without modifying state when
    /// [expected_epoch] no longer matches [`Self::epoch`].
    pub fn changed_if_epoch(
        &mut self,
        plugin: &str,
        expected_epoch: Option<u64>,
        target: &str,
        samples: Vec<MetricSample>,
        now: Instant,
    ) -> Vec<String> {
        if expected_epoch.is_some_and(|exp| self.epoch(plugin) != exp) {
            return Vec::new();
        }
        let map_key = (plugin.to_string(), target.to_string());
        if let Some(existing) = self.told.get(&map_key)
            && existing.at.is_some_and(|at| now.saturating_duration_since(at) < WATCH_MIN_INTERVAL)
        {
            return Vec::new();
        }
        let now_values: BTreeMap<_, _> = samples.into_iter().map(|s| ((s.key, s.labels), s.value)).collect();
        let mut keys = BTreeSet::new();
        let existing_values = self.told.get(&map_key).map(|t| &t.values);
        // Deduplicate metric keys BEFORE applying `MAX_KEYS` so a single key
        // with >=64 label series can never starve later keys or `gone` keys.
        for (id, value) in &now_values {
            if existing_values.and_then(|v| v.get(id)) != Some(value) {
                keys.insert(id.0.clone());
                if keys.len() >= MAX_KEYS {
                    break;
                }
            }
        }
        if keys.len() < MAX_KEYS
            && let Some(values) = existing_values
        {
            for id in values.keys() {
                if !now_values.contains_key(id) {
                    keys.insert(id.0.clone());
                    if keys.len() >= MAX_KEYS {
                        break;
                    }
                }
            }
        }
        if keys.is_empty() {
            return Vec::new();
        }
        let told = self.told.entry(map_key).or_default();
        told.at = Some(now);
        // Only what is told of now counts as told.
        told.values.retain(|id, _| !keys.contains(&id.0) || now_values.contains_key(id));
        told.values.extend(now_values.into_iter().filter(|(id, _)| keys.contains(&id.0)));
        keys.into_iter().collect()
    }

    pub fn forget_plugin(&mut self, plugin: &str) {
        self.told.retain(|(id, _), _| id != plugin);
        let ep = self.plugin_epochs.entry(plugin.to_string()).or_insert(0);
        *ep = ep.wrapping_add(1);
    }

    pub fn forget_target(&mut self, target: &str) {
        self.told.retain(|(_, id), _| id != target);
    }

    pub fn forget_all(&mut self) {
        self.told.clear();
        self.global_epoch = self.global_epoch.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(key: &str, disk: Option<&str>, value: f64) -> MetricSample {
        let labels = disk.map(|d| ("disk".to_string(), d.to_string())).into_iter().collect();
        MetricSample { key: key.into(), labels, value: MetricValue::Gauge(value), ts_ms: 1, unit: None }
    }

    #[test]
    fn a_pattern_is_a_key_or_what_is_under_it() {
        let status = ["status".to_string()];
        let check = |pattern: &str| validate_watch(&[pattern.to_string()], &status);
        for ok in ["core.*", "core.cpu.usage", "plugin.acme.ups.*", "plugin.acme.ups.charge"] {
            assert_eq!(check(ok), Ok(()), "{ok}");
        }
        for wrong in ["*", "", "cpu", "core", "core*", "core.*.usage", "other.key", "core..x", "plugin", "plugin.*", "plugin.acme", "plugin.acme.*", "plugin.acme.ups"] {
            assert!(check(wrong).is_err(), "{wrong}");
        }
        assert_eq!(validate_watch(&[], &[]), Ok(()));
        assert!(validate_watch(&["core.*".into()], &["metrics".into()]).unwrap_err().contains("`status`"));
        assert!(validate_watch(&vec!["core.*".to_string(); 17], &status).is_err());

        assert!(matches("plugin.acme.ups.*", "plugin.acme.ups.charge"));
        assert!(!matches("plugin.acme.ups.*", "plugin.acme.upsilon.charge"));
        assert!(matches("core.cpu", "core.cpu") && !matches("core.cpu", "core.cpu.usage"));
    }

    #[test]
    fn a_plugin_is_told_what_differs_and_not_too_often() {
        let mut watches = Watches::default();
        let start = Instant::now();
        let mut at = |step: u32, samples: Vec<MetricSample>| watches.changed("a", "s", samples, start + WATCH_MIN_INTERVAL * step);
        assert_eq!(at(0, vec![sample("core.x", None, 1.0), sample("core.y", None, 1.0)]), ["core.x", "core.y"]);
        assert_eq!(at(1, vec![sample("core.x", None, 1.0), sample("core.y", None, 1.0)]), Vec::<String>::new());
        // One disk of several.
        assert_eq!(at(2, vec![sample("core.x", Some("a"), 1.0), sample("core.x", None, 1.0), sample("core.y", None, 1.0)]), ["core.x"]);
        assert_eq!(at(3, vec![sample("core.x", None, 2.0), sample("core.y", None, 1.0)]), ["core.x"]);
        // Gone.
        assert_eq!(at(4, vec![sample("core.x", None, 2.0)]), ["core.y"]);

        let soon = start + WATCH_MIN_INTERVAL * 4 + Duration::from_secs(1);
        assert!(watches.changed("a", "s", vec![sample("core.x", None, 3.0)], soon).is_empty());
        // Another plugin and another server have their own time.
        assert_eq!(watches.changed("b", "s", vec![sample("core.x", None, 3.0)], soon), ["core.x"]);
        assert_eq!(watches.changed("a", "t", vec![sample("core.x", None, 3.0)], soon), ["core.x"]);
        // Kept for the next.
        assert_eq!(watches.changed("a", "s", vec![sample("core.x", None, 3.0)], soon + WATCH_MIN_INTERVAL), ["core.x"]);
    }

    #[test]
    fn what_does_not_fit_in_a_notice_is_in_the_next() {
        let mut watches = Watches::default();
        let start = Instant::now();
        let samples = |n: usize| (0..n).map(|i| sample(&format!("core.k{i:03}"), None, 1.0)).collect::<Vec<_>>();
        assert_eq!(watches.changed("a", "s", samples(100), start).len(), MAX_KEYS);
        assert_eq!(watches.changed("a", "s", samples(100), start + WATCH_MIN_INTERVAL).len(), 100 - MAX_KEYS);
        assert!(watches.changed("a", "s", samples(100), start + WATCH_MIN_INTERVAL * 2).is_empty());

        // Many labeled series on one key count as a single key and never starve later keys.
        let mut many_labels: Vec<MetricSample> =
            (0..80).map(|i| sample("core.a", Some(&format!("d{i}")), 1.0)).collect();
        many_labels.push(sample("core.z", None, 2.0));
        let mut w2 = Watches::default();
        assert_eq!(w2.changed("a", "s", many_labels, start), ["core.a", "core.z"]);
        // Empty initial sample set does not insert a stale entry into `Watches`.
        let mut w3 = Watches::default();
        assert!(w3.changed("a", "s", vec![], start).is_empty());
        assert!(w3.told.is_empty());

        // Epoch check rejects stale writers after forget_plugin / forget_all.
        let ep = w3.epoch("a");
        w3.forget_plugin("a");
        assert!(w3.changed_if_epoch("a", Some(ep), "s", vec![sample("core.x", None, 1.0)], start).is_empty());
        assert!(w3.told.is_empty());
        let ep2 = w3.epoch("a");
        w3.forget_all();
        assert!(w3.changed_if_epoch("a", Some(ep2), "s", vec![sample("core.x", None, 1.0)], start).is_empty());
        assert!(w3.told.is_empty());
    }
}
