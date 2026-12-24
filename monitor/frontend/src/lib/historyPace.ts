/// The points `/metrics/history` answers with at most, whatever the window.
const POINTS = 300

const MIN_MS = 60_000
const MAX_MS = 300_000

/// How often a chart of the last [minutes] is read again: as often as it gets a
/// new point, for the agent averages every sample of the window to answer.
export function historyEvery(minutes: number): number {
  return Math.min(Math.max((minutes * 60_000) / POINTS, MIN_MS), MAX_MS)
}
