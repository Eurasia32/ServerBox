import 'package:flutter_test/flutter_test.dart';
import 'package:server_box/data/terminal/terminal_commands.dart';
import 'package:server_box/data/terminal/terminal_status.dart';
import 'package:server_box/data/terminal/tmux/tmux_ids.dart';
import 'package:xterm_plus/core.dart';

const _started = ShellMark(ShellMarkKind.commandExecuted);

ShellMark _ended(int? code) =>
    ShellMark(ShellMarkKind.commandFinished, exitCode: code);

void main() {
  test('each command is taken once, where it ran and for how long', () {
    var now = DateTime(2026);
    final status = TerminalStatus();
    final commands = TerminalCommands(now: () => now);

    status.shell.apply(_started);
    status.applyPane(TmuxPaneId('%1'), _started);
    expect(commands.take(status), isEmpty);

    now = now.add(const Duration(seconds: 2));
    status.applyPane(TmuxPaneId('%1'), _ended(1));
    expect(commands.take(status), [
      (pane: TmuxPaneId('%1'), exitCode: 1, ran: const Duration(seconds: 2)),
    ]);
    now = now.add(const Duration(seconds: 1));
    status.shell.apply(_ended(null));
    expect(commands.take(status), [
      (pane: null, exitCode: null, ran: const Duration(seconds: 3)),
    ]);
    expect(commands.take(status), isEmpty);
  });

  test('a prompt that ran nothing, and a shell that went, end no command', () {
    final status = TerminalStatus();
    final commands = TerminalCommands();
    status.shell.apply(_ended(0));
    expect(commands.take(status), isEmpty);

    status.shell.apply(_started);
    expect(commands.take(status), isEmpty);
    status.shell.processExited();
    expect(commands.take(status), isEmpty);

    status.applyPane(TmuxPaneId('%1'), _started);
    expect(commands.take(status), isEmpty);
    status.clearPanes();
    expect(commands.take(status), isEmpty);
    status.applyPane(TmuxPaneId('%1'), _ended(0));
    expect(commands.take(status), isEmpty);
  });

  test('clamps backward clock jumps to zero duration', () {
    var now = DateTime(2026, 1, 2, 12);
    final status = TerminalStatus();
    final commands = TerminalCommands(now: () => now);
    status.shell.apply(_started);
    expect(commands.take(status), isEmpty);
    now = now.subtract(const Duration(seconds: 5));
    status.shell.apply(_ended(0));
    expect(commands.take(status), [
      (pane: null, exitCode: 0, ran: Duration.zero),
    ]);
  });
}
