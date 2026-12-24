//! Turns off a plugin that keeps failing by itself (safe mode).
//!
//! Counted per kind of entry point, so probes that trap every few seconds are
//! not hidden by a UI that works. What the plugin answers, an error included,
//! is an answer; only what it could not finish counts.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::runtime::{ExportKind, InvokeError};

/// Faults in a row, of one kind of entry point, that turn a plugin off.
pub const TRIP_AFTER: u32 = 5;

/// How a call ended without an answer of the plugin's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FaultKind {
    /// A panic, an illegal access, or memory past the limit.
    Trap,
    /// Its CPU time ran out.
    Cpu,
    /// The call's wall clock ran out.
    Timeout,
}

/// Why a plugin was turned off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tripped {
    pub entry: ExportKind,
    pub fault: FaultKind,
}

/// One plugin's faults in a row.
#[derive(Debug, Default, Clone)]
pub struct Breaker(BTreeMap<ExportKind, u32>);

impl Breaker {
    /// Takes in how a call of [entry] ended; the reason when this one turns the
    /// plugin off.
    pub fn record(&mut self, entry: ExportKind, outcome: Result<(), &InvokeError>) -> Option<Tripped> {
        let fault = match outcome {
            Ok(()) | Err(InvokeError::App(_)) => {
                self.0.remove(&entry);
                return None;
            }
            // Nothing was run, or the host ended it.
            Err(InvokeError::UnknownMethod | InvokeError::InvalidArguments(_) | InvokeError::Cancelled) => {
                return None;
            }
            Err(InvokeError::Trap(_)) => FaultKind::Trap,
            Err(InvokeError::CpuLimitExceeded) => FaultKind::Cpu,
            Err(InvokeError::DeadlineExceeded) => FaultKind::Timeout,
        };
        let count = self.0.entry(entry).or_default();
        *count += 1;
        if *count < TRIP_AFTER {
            return None;
        }
        self.0.clear();
        Some(Tripped { entry, fault })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::AppError;

    const TRAP: Result<(), &InvokeError> = Err(&InvokeError::Trap(String::new()));

    #[test]
    fn faults_in_a_row_of_one_entry_trip_it() {
        let mut b = Breaker::default();
        for _ in 1..TRIP_AFTER {
            assert_eq!(b.record(ExportKind::Probe, TRAP), None);
            // Another entry point that works hides nothing.
            assert_eq!(b.record(ExportKind::Ui, Ok(())), None);
        }
        let last = b.record(ExportKind::Probe, Err(&InvokeError::DeadlineExceeded));
        assert_eq!(last, Some(Tripped { entry: ExportKind::Probe, fault: FaultKind::Timeout }));
        // Counted anew from there.
        assert_eq!(b.record(ExportKind::Probe, TRAP), None);
    }

    #[test]
    fn an_answer_resets_and_a_cancelled_call_does_not_count() {
        let mut b = Breaker::default();
        for _ in 0..TRIP_AFTER * 2 {
            assert_eq!(b.record(ExportKind::Api, TRAP), None);
            assert_eq!(b.record(ExportKind::Api, TRAP), None);
            let refusal = InvokeError::App(AppError::DeadlineExceeded);
            assert_eq!(b.record(ExportKind::Api, Err(&refusal)), None);
        }
        for _ in 0..TRIP_AFTER * 2 {
            assert_eq!(b.record(ExportKind::Hook, Err(&InvokeError::Cancelled)), None);
        }
    }
}
