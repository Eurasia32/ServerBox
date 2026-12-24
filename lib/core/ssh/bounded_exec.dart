import 'dart:async';
import 'dart:typed_data';

import 'package:dartssh2/dartssh2.dart';

/// Runs a client's status commands, each given up on after a time.
///
/// Giving up ends the command: left alone it would hold its channel, of which
/// sshd allows ten to a connection (`MaxSessions`), and a poll adds one every
/// time. Some cannot be ended (a `df` waiting on a dead NFS mount takes no
/// signal), and sshd keeps the channel until they are gone. Such a command is
/// not started again until then.
class BoundedSshExec {
  BoundedSshExec(this.client);

  final SSHClient client;

  /// Given up on, and still running.
  final _stuck = <String>{};

  /// [command]'s stdout. Throws [TimeoutException] past [timeout], and at once
  /// for a command that did not end the last time.
  Future<Uint8List> stdoutOf(
    String command, {
    Duration timeout = const Duration(seconds: 30),
  }) async {
    if (_stuck.contains(command)) {
      throw TimeoutException('The last one is still running', timeout);
    }
    final watch = Stopwatch()..start();
    final opening = client.execute(command);
    final SSHSession session;
    try {
      session = await opening.timeout(timeout);
    } on TimeoutException {
      opening.then((late) => _end(command, late)).ignore();
      rethrow;
    }
    final out = BytesBuilder(copy: false);
    final read = Completer<void>();
    session.stdout.listen(
      out.add,
      onDone: read.complete,
      onError: read.completeError,
      cancelOnError: true,
    );
    // Unread, it would fill its window and stop the command.
    session.stderr.drain<void>().ignore();
    try {
      final left = timeout - watch.elapsed;
      await read.future.then((_) => session.done).timeout(left);
      return out.takeBytes();
    } on TimeoutException {
      _end(command, session);
      rethrow;
    }
  }

  void _end(String command, SSHSession session) {
    _stuck.add(command);
    session.done.whenComplete(() => _stuck.remove(command)).ignore();
    try {
      session.kill(SSHSignal.KILL);
    } catch (_) {
      // Gone with its connection, or meanwhile.
    }
  }
}
