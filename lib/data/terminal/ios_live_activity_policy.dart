/// What one iOS Live Activity sync should do.
enum IosLiveActivityAction {
  /// Push the current sessions, raising an activity if there is none.
  update,

  /// End whatever is up, and stand the refresh timer down.
  stop,
}

/// Chooses what to do with the Live Activity for the latest terminal state.
///
/// A function rather than two lines inside `_syncLatest`, for the same reason
/// as [decideAndroidSessionServiceAction]: everything around it is gated on
/// `isIOS`, which is false wherever the tests run, so the decision is only
/// reachable on a device. This is the part worth being sure of.
///
/// [enabled] failing reads exactly like having no sessions, which is the whole
/// of the switch. Not "leave it alone": an activity outlives the process that
/// raised it, so turning the switch off has to end the one already on the lock
/// screen rather than merely stop refreshing it — otherwise it stays there,
/// going stale, until the session ends or the user swipes it away.
IosLiveActivityAction decideIosLiveActivityAction({
  required bool hasSessions,
  required bool enabled,
}) {
  if (hasSessions && enabled) return IosLiveActivityAction.update;
  return IosLiveActivityAction.stop;
}

/// What was sent to the Live Activity last, and when.
typedef LiveActivitySent = ({String payload, DateTime at});

/// How long an unchanged Live Activity is left alone. Sending it again only
/// moves the time after which iOS calls it out of date, five minutes from each
/// update (`LiveActivityManager.staleAfter`).
const liveActivityRefresh = Duration(minutes: 2);

/// Whether [payload] is worth a round trip to the system's activity service,
/// which draws the activity again for each: a change is, at once.
bool sendsLiveActivity(
  String payload, {
  required LiveActivitySent? last,
  required DateTime now,
}) {
  if (last == null || last.payload != payload) return true;
  final since = now.difference(last.at);
  // Negative after the clock was set back.
  return since.isNegative || since >= liveActivityRefresh;
}
