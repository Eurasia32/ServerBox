/// Self-contained dual-transport failover end-to-end tests against a real local
/// `sshd` and a real local `server_box_monitor` process, bridged through
/// fault-injecting loopback TCP proxies (pass / refuse / blackhole / halfOpen).
///
/// Exercises the real production code paths without mocking the route dialer or
/// `MonitorHttpClient`:
///   1. Status polling (`ServerNotifier.refresh`) bidirectional failover,
///      primary retry cooldown, and automatic recovery to the lead transport.
///   2. Command execution (`ServerNotifier.ensureExec`) keep-alive probing on
///      a half-open SSH TCP connection and failing over to the live agent.
///   3. Interactive terminal (`TerminalSession`) bidirectional failover with
///      real command echo over both Monitor PTY and OpenSSH PTY.
///   4. Port forwarding (`PortForwardNotifier`) bidirectional failover carrying
///      real TCP echo payloads over Monitor `/stream/ws` and SSH `direct-tcpip`.
///   5. Background file transfer (`FileTransferStatus`) main-isolate failover
///      from unreachable SSH to real Monitor `/api/v1/fs/*`.
///   6. A jump-host SSH dial reusing the authenticated jump session to fail
///      over to `alterUrl`.
library;

import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:dartssh2/dartssh2.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:server_box/core/route/route_dial_service.dart';
import 'package:server_box/core/ssh/host_keys.dart';
import 'package:server_box/core/ssh/shell_backend.dart';
import 'package:server_box/data/file/transfer.dart';
import 'package:server_box/data/file/transfer_refs.dart';
import 'package:server_box/data/file/transfer_status.dart';
import 'package:server_box/data/model/file/file_ref.dart';
import 'package:server_box/data/model/server/port_forward.dart';
import 'package:server_box/data/model/server/private_key_info.dart';
import 'package:server_box/data/model/server/server.dart';
import 'package:server_box/data/model/server/server_private_info.dart';
import 'package:server_box/data/model/terminal/shell_backend.dart';
import 'package:server_box/data/provider/port_forward.dart';
import 'package:server_box/data/provider/server/all.dart';
import 'package:server_box/data/provider/server/single.dart';
import 'package:server_box/data/provider/server/try_limiter.dart';
import 'package:server_box/data/store/stores.dart';
import 'package:server_box/data/terminal/monitor_terminal.dart';
import 'package:server_box/data/terminal/terminal_session.dart';
import 'package:server_box/data/terminal/terminal_source.dart';

import '../helpers/route_e2e_harness.dart';
import '../helpers/route_fixture.dart';
import '../helpers/rust_lib_helper.dart';
import '../helpers/test_db.dart';


void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  final sshdPath = resolveLocalSshdPath();
  final sshUser = resolveLocalSshUser();
  final monitorBin = resolveLocalMonitorBinaryPath();

  final skipReason = sshdPath == null
      ? 'no local sshd binary (/usr/sbin/sshd)'
      : sshUser == null
      ? 'USER and LOGNAME are unset'
      : monitorBin == null
      ? 'no server_box_monitor binary (build with `cargo build -p server_box_monitor` '
            'or set SBM_E2E_MONITOR_BIN)'
      : null;

  final requireE2e =
      Platform.environment['SBM_E2E_REQUIRED'] == '1' ||
      Platform.environment['CI'] == 'true';

  if (skipReason != null && requireE2e) {
    test('dual-transport e2e prerequisites are available', () {
      fail('Required dual-transport E2E cannot run: $skipReason');
    });
    return;
  }

  group('Dual-transport real sshd + server_box_monitor E2E', skip: skipReason, () {
    late EphemeralSshd sshd;
    late EphemeralMonitor monitor;
    late FaultTcpProxy sshProxy;
    late FaultTcpProxy monitorProxy;
    late Directory workDir;
    final cleanups = <Future<void> Function()>[];

    setUpAll(() async {
      // TestWidgetsFlutterBinding installs a mock HttpOverrides that answers
      // every real HTTP request with 400; clear it for real loopback traffic.
      final prevHttpOverrides = HttpOverrides.current;
      HttpOverrides.global = null;
      cleanups.add(() async => HttpOverrides.global = prevHttpOverrides);

      await initRustLibForTest();
      workDir = await Directory.systemTemp.createTemp('sbox-dual-e2e-work-');
      cleanups.add(() async {
        if (workDir.existsSync()) await workDir.delete(recursive: true);
      });
      sshd = await EphemeralSshd.start();
      cleanups.add(sshd.stop);
      monitor = await EphemeralMonitor.start();
      cleanups.add(monitor.stop);
      sshProxy = await FaultTcpProxy.start(sshd.port);
      cleanups.add(sshProxy.close);
      monitorProxy = await FaultTcpProxy.start(monitor.port);
      cleanups.add(monitorProxy.close);
    });

    tearDownAll(() async {
      for (final cleanup in cleanups.reversed) {
        try {
          await cleanup();
        } catch (_) {}
      }
      cleanups.clear();
    });

    setUp(() async {
      sshProxy.reset();
      monitorProxy.reset();
      await openTestDb();
      await Stores.setting.init();
      Stores.setting.timeout.put(2);
      Stores.setting.maxRetryCount.put(3);
      Stores.server.dropCache();
      Stores.key.dropCache();
      Stores.portForward.dropCache();
      Stores.key.put(
        PrivateKeyInfo(
          id: 'e2e-key',
          name: 'e2e-ed25519',
          key: sshd.clientPrivateKeyPem,
        ),
      );
    });

    tearDown(() async {
      sshProxy.dropActive();
      monitorProxy.dropActive();
      await RouteDialService.resetPoolsForTesting();
      await closeTestDb();
    });

    Spi buildDualSpi({
      required String id,
      required ServerTransport leadTransport,
    }) {
      final spi = seedDualServer(
        name: 'dual-$id',
        id: id,
        host: '127.0.0.1',
        port: sshProxy.port,
        user: sshd.user,
        keyId: 'e2e-key',
        monitorUrl: 'http://127.0.0.1:${monitorProxy.port}',
        monitorPwd: monitor.password,
        monitorFirst: leadTransport == ServerTransport.monitorHttp,
      );
      final known = Map<String, String>.from(
        Stores.setting.sshKnownHostFingerprints.get(),
      );
      known[hostKeyStorageKeyForNode('${spi.id}:ssh', 'ssh-ed25519')] =
          sshd.hostFingerprint;
      Stores.setting.sshKnownHostFingerprints.put(known);
      TryLimiter.reset(spi.id);
      TryLimiter.reset('${spi.id}#shell');
      return spi;
    }

    test(
      'status polling fails over in both directions, honors cooldown, and recovers',
      () async {
        var now = DateTime(2026, 12, 8, 12, 0, 0);
        final spi = buildDualSpi(
          id: 'poll-ssh-first',
          leadTransport: ServerTransport.ssh,
        );
        final container = ProviderContainer(
          overrides: [
            serverProvider(spi.id).overrideWith(
              () => ServerNotifier(clock: () => now),
            ),
          ],
        );
        addTearDown(container.dispose);
        container.read(serversProvider);

        final notifier = container.read(serverProvider(spi.id).notifier);

        // 1. SSH refused -> status poll falls back to real Monitor agent.
        sshProxy.setMode(FaultProxyMode.refuse);
        await notifier.refresh();
        var s = container.read(serverProvider(spi.id));
        expect(s.conn, ServerConn.finished);
        expect(s.activeTransport, ServerTransport.monitorHttp);
        expect(s.agentAccess?.ok, isTrue);
        expect(s.agentVersion, isNotNull);

        // 2. Inside 60s cooldown -> SSH proxy is not dialled again.
        final dialsBeforeCooldown = sshProxy.accepted;
        now = now.add(const Duration(seconds: 20));
        await notifier.refresh();
        expect(sshProxy.accepted, dialsBeforeCooldown);
        expect(
          container.read(serverProvider(spi.id)).activeTransport,
          ServerTransport.monitorHttp,
        );

        // 3. SSH recovers and cooldown expires -> automatically switches back to SSH.
        sshProxy.mode = FaultProxyMode.pass;
        now = now.add(const Duration(seconds: 65));
        await notifier.refresh();
        s = container.read(serverProvider(spi.id));
        expect(s.conn, ServerConn.finished);
        expect(s.activeTransport, ServerTransport.ssh);

        // 4. Reverse direction: Monitor-first falls back to real sshd when Monitor is refused.
        final monitorFirst = buildDualSpi(
          id: 'poll-mon-first',
          leadTransport: ServerTransport.monitorHttp,
        );
        final monContainer = ProviderContainer(
          overrides: [
            serverProvider(monitorFirst.id).overrideWith(
              () => ServerNotifier(clock: () => now),
            ),
          ],
        );
        addTearDown(monContainer.dispose);
        monContainer.read(serversProvider);
        monitorProxy.setMode(FaultProxyMode.refuse);
        await monContainer
            .read(serverProvider(monitorFirst.id).notifier)
            .refresh();
        final ms = monContainer.read(serverProvider(monitorFirst.id));
        expect(ms.conn, ServerConn.finished);
        expect(ms.activeTransport, ServerTransport.ssh);
      },
      timeout: const Timeout(Duration(seconds: 45)),
    );

    test(
      'ensureExec detects a half-open SSH link via keep-alive ping and fails over to Monitor',
      () async {
        var now = DateTime(2026, 12, 8, 12, 10, 0);
        final spi = buildDualSpi(
          id: 'exec-half-open',
          leadTransport: ServerTransport.ssh,
        );
        final container = ProviderContainer(
          overrides: [
            serverProvider(spi.id).overrideWith(
              () => ServerNotifier(clock: () => now),
            ),
          ],
        );
        addTearDown(container.dispose);
        container.read(serversProvider);

        final notifier = container.read(serverProvider(spi.id).notifier);

        // Open a real SSH client and run a command.
        final sshExec = await notifier.ensureExec();
        final firstOut = await sshExec.run('echo real-ssh-exec');
        expect(firstOut.succeeded, isTrue);
        expect(firstOut.stdout, contains('real-ssh-exec'));
        expect(
          container.read(serverProvider(spi.id)).client?.isClosed,
          isFalse,
        );

        // Freeze the existing SSH TCP pipe without closing sockets (half-open)
        // and advance past sshLivenessWindow so ensureExec probes it.
        sshProxy.mode = FaultProxyMode.halfOpen;
        now = now.add(const Duration(seconds: 10));

        final fallbackExec = await notifier.ensureExec();
        final secondOut = await fallbackExec.run('echo real-monitor-exec');
        expect(secondOut.succeeded, isTrue);
        expect(secondOut.stdout, contains('real-monitor-exec'));
        expect(
          container.read(serverProvider(spi.id)).activeTransport,
          ServerTransport.monitorHttp,
        );
      },
      timeout: const Timeout(Duration(seconds: 45)),
    );

    test(
      'TerminalSession opens real shells across SSH -> Monitor and Monitor -> SSH failover',
      () async {
        Future<void> verifyShell(
          ShellBackend backend,
          String left,
          String right,
        ) async {
          final expected = '${left}_$right';
          final shell = await backend.openShell(width: 80, height: 24);
          final out = StringBuffer();
          final sub = shell.stdout?.listen(
            (data) => out.write(utf8.decode(data, allowMalformed: true)),
          );
          try {
            // Print a computed string so local PTY echo of the typed command
            // cannot satisfy the assertion before the shell actually runs it.
            shell.write(utf8.encode("printf '%s_%s\\n' $left $right\n"));
            await Future.doWhile(() async {
              if (out.toString().contains(expected)) return false;
              await Future<void>.delayed(const Duration(milliseconds: 100));
              return true;
            }).timeout(
              const Duration(seconds: 15),
              onTimeout: () =>
                  fail('Expected "$expected" in PTY output; got: $out'),
            );
          } finally {
            await sub?.cancel();
            shell.close();
          }
        }

        // SSH-first with SSH down -> falls back to real Monitor PTY.
        sshProxy.setMode(FaultProxyMode.refuse);
        final sshFirst = buildDualSpi(
          id: 'term-ssh-first',
          leadTransport: ServerTransport.ssh,
        );
        final reported1 = <ServerTransport>[];
        final sess1 = TerminalSession(source: ServerSource(sshFirst));
        addTearDown(sess1.close);
        final backend1 = await sess1.connect(
          onTransportConnected: reported1.add,
        );
        expect(backend1, isA<MonitorShellBackend>());
        expect(reported1, [ServerTransport.monitorHttp]);
        await verifyShell(backend1, 'E2E_TERM', 'VIA_MONITOR');

        // Monitor-first with Monitor down -> falls back to real OpenSSH PTY.
        sshProxy.setMode(FaultProxyMode.pass);
        monitorProxy.setMode(FaultProxyMode.refuse);
        final monFirst = buildDualSpi(
          id: 'term-mon-first',
          leadTransport: ServerTransport.monitorHttp,
        );
        final reported2 = <ServerTransport>[];
        final sess2 = TerminalSession(source: ServerSource(monFirst));
        addTearDown(sess2.close);
        final backend2 = await sess2.connect(
          onTransportConnected: reported2.add,
        );
        expect(backend2, isA<SshShellBackend>());
        expect(reported2, [ServerTransport.ssh]);
        await verifyShell(backend2, 'E2E_TERM', 'VIA_SSH');
      },
      timeout: const Timeout(Duration(seconds: 45)),
    );

    test(
      'TerminalSession refuses silent failover to Monitor when real sshd host key mismatches',
      () async {
        final spi = buildDualSpi(
          id: 'term-hostkey-mismatch',
          leadTransport: ServerTransport.ssh,
        );
        // Pin an intentionally wrong fingerprint for the real sshd.
        final known = Map<String, String>.from(
          Stores.setting.sshKnownHostFingerprints.get(),
        );
        known[hostKeyStorageKeyForNode('${spi.id}:ssh', 'ssh-ed25519')] =
            'SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA';
        Stores.setting.sshKnownHostFingerprints.put(known);

        monitorProxy.reset();
        final session = TerminalSession(source: ServerSource(spi));
        addTearDown(session.close);

        // The only route mismatches, so the user is asked to replace the key;
        // with no screen to ask on, that is a refusal.
        await expectLater(session.connect(), throwsA(isA<SSHHostkeyRejected>()));
        expect(
          monitorProxy.accepted,
          0,
          reason: 'host-key rejection must never silently fail over to Monitor',
        );
      },
      timeout: const Timeout(Duration(seconds: 30)),
    );

    test(
      'PortForwardNotifier local forward relays real TCP traffic across bidirectional failover',
      () async {
        // Real loopback echo target reached from the server side.
        final echoServer = await ServerSocket.bind(
          InternetAddress.loopbackIPv4,
          0,
        );
        addTearDown(echoServer.close);
        echoServer.listen((sock) {
          sock.listen(
            sock.add,
            onError: (_) => sock.destroy(),
            onDone: sock.destroy,
          );
        });

        Future<void> verifyEcho(int localPort, String payload) async {
          final client = await Socket.connect(
            InternetAddress.loopbackIPv4,
            localPort,
            timeout: const Duration(seconds: 5),
          );
          try {
            final received = Completer<String>();
            final buf = BytesBuilder();
            client.listen(
              (chunk) {
                buf.add(chunk);
                final text = utf8.decode(buf.toBytes(), allowMalformed: true);
                if (text.contains(payload) && !received.isCompleted) {
                  received.complete(text);
                }
              },
              onError: (Object e) {
                if (!received.isCompleted) received.completeError(e);
              },
              onDone: () {
                if (!received.isCompleted) {
                  received.completeError(
                    StateError('Echo socket closed before receiving payload'),
                  );
                }
              },
            );
            client.add(utf8.encode(payload));
            await client.flush();
            expect(
              await received.future.timeout(const Duration(seconds: 10)),
              contains(payload),
            );
          } finally {
            client.destroy();
          }
        }

        // Case A: SSH-first, SSH down -> relays through real Monitor `/stream/ws`.
        sshProxy.setMode(FaultProxyMode.refuse);
        final spiA = buildDualSpi(
          id: 'pf-ssh-first',
          leadTransport: ServerTransport.ssh,
        );
        final localPortA = await pickFreeLoopbackPort();
        final cfgA = PortForwardConfig(
          id: 'fwd-a',
          serverId: spiA.id,
          name: 'echo-via-monitor',
          type: PortForwardType.local,
          localHost: '127.0.0.1',
          localPort: localPortA,
          remoteHost: '127.0.0.1',
          remotePort: echoServer.port,
        );
        Stores.portForward.put(cfgA);
        final containerA = ProviderContainer();
        addTearDown(containerA.dispose);
        containerA.read(serversProvider);
        final pfA = containerA.read(portForwardProvider(spiA.id).notifier);
        addTearDown(() => pfA.stopForward(cfgA.id));
        await pfA.startForward(cfgA.id);
        expect(
          containerA.read(portForwardProvider(spiA.id)).activeForwards[cfgA.id]?.isActive,
          isTrue,
        );
        await verifyEcho(localPortA, 'ECHO_OVER_MONITOR_RELAY');
        await pfA.stopForward(cfgA.id);

        // Case B: Monitor-first, Monitor down -> relays through real OpenSSH `direct-tcpip`.
        sshProxy.setMode(FaultProxyMode.pass);
        monitorProxy.setMode(FaultProxyMode.refuse);
        final spiB = buildDualSpi(
          id: 'pf-mon-first',
          leadTransport: ServerTransport.monitorHttp,
        );
        final localPortB = await pickFreeLoopbackPort();
        final cfgB = PortForwardConfig(
          id: 'fwd-b',
          serverId: spiB.id,
          name: 'echo-via-ssh',
          type: PortForwardType.local,
          localHost: '127.0.0.1',
          localPort: localPortB,
          remoteHost: '127.0.0.1',
          remotePort: echoServer.port,
        );
        Stores.portForward.put(cfgB);
        final containerB = ProviderContainer();
        addTearDown(containerB.dispose);
        containerB.read(serversProvider);
        final pfB = containerB.read(portForwardProvider(spiB.id).notifier);
        addTearDown(() => pfB.stopForward(cfgB.id));
        await pfB.startForward(cfgB.id);
        expect(
          containerB.read(portForwardProvider(spiB.id)).activeForwards[cfgB.id]?.isActive,
          isTrue,
        );
        await verifyEcho(localPortB, 'ECHO_OVER_SSH_DIRECT_TCPIP');
        await pfB.stopForward(cfgB.id);
      },
      timeout: const Timeout(Duration(seconds: 45)),
    );

    test(
      'FileTransferStatus fails over on main isolate from unreachable SSH to real Monitor /fs',
      () async {
        sshProxy.setMode(FaultProxyMode.refuse);
        final spi = buildDualSpi(
          id: 'xfer-ssh-to-mon',
          leadTransport: ServerTransport.ssh,
        );
        final srcFile = File('${workDir.path}/real-src.txt')
          ..writeAsStringSync('downloaded-over-real-monitor-fs-api');
        final dstPath = '${workDir.path}/real-dst.txt';
        if (File(dstPath).existsSync()) File(dstPath).deleteSync();

        final done = Completer<bool>();
        final status = FileTransferStatus(
          job: FileTransfer(
            from: TransferRefs.sshForServer(spi, srcFile.path),
            to: LocalFileRef(dstPath),
          ),
          completer: done,
          notifyListeners: () {},
        );
        addTearDown(status.dispose);

        expect(
          await done.future.timeout(const Duration(seconds: 20)),
          isTrue,
          reason: 'transfer error: ${status.error}',
        );
        expect(status.activeJob.from, isA<MonitorFileRef>());
        expect(
          File(dstPath).readAsStringSync(),
          'downloaded-over-real-monitor-fs-api',
        );
      },
      timeout: const Timeout(Duration(seconds: 45)),
    );

    test(
      'the jump-host SSH dial reuses the authenticated jump session to fall back to alterUrl',
      () async {
        final targetSshd = await EphemeralSshd.start();
        addTearDown(targetSshd.stop);
        final deadPort = await pickFreeLoopbackPort();

        Stores.key.put(
          PrivateKeyInfo(
            id: 'target-key',
            name: 'target-ed25519',
            key: targetSshd.clientPrivateKeyPem,
          ),
        );

        final jumpSpi = seedSshServer(
          name: 'jump-box',
          id: 'jump-box',
          host: '127.0.0.1',
          port: sshProxy.port,
          user: sshd.user,
          keyId: 'e2e-key',
        );
        final targetSpi = seedSshServer(
          name: 'lan-target',
          id: 'lan-target',
          host: '127.0.0.1',
          port: deadPort,
          user: targetSshd.user,
          keyId: 'target-key',
          via: '${jumpSpi.id}:ssh',
          alterHost: '127.0.0.1',
          alterPort: targetSshd.port,
          alterUser: targetSshd.user,
          dialMode: DialMode.sequential,
        );

        sshProxy.reset();
        final client = (await RouteDialService.dialSsh(
          targetSpi,
          knownHostFingerprints: {
            hostKeyStorageKeyForNode('${jumpSpi.id}:ssh', 'ssh-ed25519'):
                sshd.hostFingerprint,
            hostKeyStorageKeyForNode('${targetSpi.id}:ssh', 'ssh-ed25519'):
                targetSshd.hostFingerprint,
            hostKeyStorageKeyForNode('${targetSpi.id}:ssh-alt', 'ssh-ed25519'):
                targetSshd.hostFingerprint,
          },
          hostCertAuthorities: const [],
          options: const RouteDialOptions(timeout: Duration(seconds: 5)),
        )).client;
        addTearDown(client.close);

        await client.authenticated;
        final out = utf8.decode(await client.run('echo JUMP_ALTER_OK'));
        expect(out, contains('JUMP_ALTER_OK'));
        expect(
          sshProxy.accepted,
          1,
          reason: 'must reuse the already-authenticated jump client for alterUrl',
        );
      },
      timeout: const Timeout(Duration(seconds: 45)),
    );
  });
}
