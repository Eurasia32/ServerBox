import 'package:server_box/data/terminal/terminal_status.dart';
import 'package:server_box/data/terminal/tmux/tmux_ids.dart';
import 'package:xterm_plus/core.dart';

/// A command that ended, as the shell that ran it says (OSC 133), and the tmux
/// pane it ran in, or null for the shell itself.
typedef CommandEnd = ({TmuxPaneId? pane, int? exitCode, Duration ran});

/// Picks out of a [TerminalStatus] the commands that ended since it was last
/// asked. Asked on every change: a command is timed from when it was first
/// seen running, using a monotonic clock by default so NTP jumps never produce
/// negative durations.
final class TerminalCommands {
  TerminalCommands({DateTime Function()? now})
    : _now = now,
      _clock = now == null ? (Stopwatch()..start()) : null;

  final DateTime Function()? _now;
  final Stopwatch? _clock;

  /// Elapsed tick (in microseconds) when each running command was first seen.
  final _since = <TmuxPaneId?, int>{};

  int _tickUs() {
    final clock = _clock;
    if (clock != null) return clock.elapsedMicroseconds;
    return _now!().microsecondsSinceEpoch;
  }

  List<CommandEnd> take(TerminalStatus status) {
    final ended = <CommandEnd>[];
    final terminals = <TmuxPaneId?, ProgramStatusRecords>{
      null: status.shell,
      for (final pane in status.panes) pane: status.pane(pane)!,
    };
    for (final MapEntry(key: pane, value: records) in terminals.entries) {
      final command = records.command;
      if (command != null && command.running) {
        _since.putIfAbsent(pane, _tickUs);
      } else if (_since.remove(pane) case final since? when command != null) {
        final deltaUs = _tickUs() - since;
        ended.add((
          pane: pane,
          exitCode: command.exitCode,
          ran: deltaUs > 0 ? Duration(microseconds: deltaUs) : Duration.zero,
        ));
      }
    }
    _since.removeWhere((pane, _) => !terminals.containsKey(pane));
    return ended;
  }
}
