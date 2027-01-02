import 'dart:io';

import 'package:dartssh2/dartssh2.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:server_box/core/ssh/shell_backend.dart';

import '../helpers/route_e2e_harness.dart';
import '../helpers/rust_lib_helper.dart';

/// A terminal closed on a connection that lives on, against a local sshd.
void main() {
  final skip = (Platform.isLinux || Platform.isMacOS) &&
          resolveLocalSshdPath() != null &&
          resolveLocalSshKeygenPath() != null &&
          resolveLocalSshUser() != null
      ? null
      : 'needs a local sshd';

  group('a closed terminal', skip: skip, () {
    late EphemeralSshd sshd;
    late SSHClient client;

    setUpAll(() async {
      await initRustLibForTest();
      sshd = await EphemeralSshd.start(extraConfig: 'MaxSessions 2');
    });
    tearDownAll(() => sshd.stop());

    setUp(() async {
      client = SSHClient(
        await SSHSocket.connect('127.0.0.1', sshd.port),
        username: sshd.user,
        identities: SSHKeyPair.fromPem(sshd.clientPrivateKeyPem),
        onVerifyHostKey: (_, _) => true,
      );
      await client.authenticated;
    });
    tearDown(() => client.close());

    test('ends what it ran and gives its session back', () async {
      final dir = await Directory.systemTemp.createTemp('sbox-shell-close-');
      addTearDown(() => dir.delete(recursive: true));
      final backend = SshShellBackend(client);

      // More than the connection may have open at once.
      for (var i = 0; i < 4; i++) {
        final pidFile = File('${dir.path}/$i');
        final shell = await backend.openShell(width: 80, height: 24);
        shell.stdout?.listen((_) {});
        shell.stderr?.listen((_) {});
        shell.write('sh -c \'echo \$\$ > "${pidFile.path}"; exec sleep 600\'\n'.codeUnits);

        final pid = await _eventually(() {
          if (!pidFile.existsSync()) return null;
          return int.tryParse(pidFile.readAsStringSync().trim());
        }, 'the program did not start');
        // Should the test fail, it is not left behind.
        addTearDown(() => Process.killPid(pid, ProcessSignal.sigkill));

        shell.close();
        await _eventually(
          () => Process.killPid(pid, ProcessSignal.sigcont) ? null : true,
          'the program goes on after its terminal was closed',
        );
        await shell.done.timeout(const Duration(seconds: 5));
      }
    });

    test('after its shell ended leaves the connection alone', () async {
      final backend = SshShellBackend(client);
      final shell = await backend.openShell(width: 80, height: 24);
      shell.stdout?.listen((_) {});
      shell.stderr?.listen((_) {});
      shell.write('exit\n'.codeUnits);
      await shell.done.timeout(const Duration(seconds: 5));

      shell.close();
      await Future<void>.delayed(const Duration(milliseconds: 200));
      expect(await client.run('echo still here'), 'still here\n'.codeUnits);
    });
  });
}

Future<T> _eventually<T extends Object>(T? Function() read, String failure) async {
  for (var i = 0; i < 100; i++) {
    if (read() case final value?) return value;
    await Future<void>.delayed(const Duration(milliseconds: 50));
  }
  fail(failure);
}
