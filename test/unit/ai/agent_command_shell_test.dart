import 'dart:io';

import 'package:fl_pi_llm_ui/fl_pi_llm_ui.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:server_box/core/local/device.dart';
import 'package:server_box/data/model/app/scripts/cmd_types.dart';
import 'package:server_box/data/model/server/server_private_info.dart';
import 'package:server_box/data/model/server/system.dart';
import 'package:server_box/data/provider/ai/agent_scope.dart';
import 'package:server_box/data/provider/app_container.dart';
import 'package:server_box/data/provider/server/all.dart';
import 'package:server_box/data/provider/server/single.dart';
import 'package:server_box/data/res/status.dart';
import 'package:server_box/view/agent/tools.dart';

import '../../helpers/route_fixture.dart';
import '../../helpers/rust_lib_helper.dart';
import '../../helpers/test_db.dart';

class _Servers extends ServersNotifier {
  _Servers(this._servers);
  final Map<String, Spi> _servers;

  @override
  ServersState build() =>
      ServersState(servers: _servers, serverOrder: _servers.keys.toList());
}

class _Server extends ServerNotifier {
  _Server(this._state);
  final ServerState _state;

  @override
  ServerState build(String id) => _state;
}

/// The shell a command is held to the rules by is the target's: what one reads
/// as quoted text is a command of its own in another.
void main() {
  setUpAll(initRustLibForTest);

  setUp(() async {
    await openTestDb();
    addTearDown(closeTestDb);
    AppContainer.reset();
    addTearDown(AppContainer.reset);

    ServerState state(Spi spi, {SystemType? sampled}) {
      final status = InitStatus.status;
      if (sampled != null) {
        status.system = sampled;
        status.more[StatusCmdType.host] = 'box';
      }
      return ServerState(spi: spi, status: status);
    }

    Spi spi(String id, [SystemType? custom]) => seedMonitorServer(
      id: id,
      name: id,
      url: 'http://127.0.0.1:3770',
      pwd: 'pw',
    ).copyWith(customSystemType: custom);

    final states = {
      'linux': state(spi('linux'), sampled: SystemType.linux),
      'windows': state(spi('windows'), sampled: SystemType.windows),
      'told': state(spi('told', SystemType.linux)),
      'new': state(spi('new')),
    };
    final container = ProviderContainer(
      overrides: [
        serversProvider.overrideWith(
          () => _Servers({for (final e in states.entries) e.key: e.value.spi}),
        ),
        for (final e in states.entries)
          serverProvider(e.key).overrideWith(() => _Server(e.value)),
      ],
    );
    addTearDown(container.dispose);
    addTearDown(AppContainer.bind(container));
  });

  LlmDecision decide(ToolFunc tool, Map<String, Object?> args, [String chat = 'c']) =>
      LlmPermissionRules.decide(
        const LlmPermissions(allow: ['echo *', 'grep *']),
        LlmPermissionMode.manual,
        command: tool.shellCommand(args),
        windows: tool.onWindows(args, chat),
        claimed: tool.effect(args),
      );

  test('a rule allows a command as the target reads it', () {
    const tool = ShellCommandTool();
    LlmDecision on(String? server, String command) =>
        decide(tool, {'server_id': server, 'command': command});

    // PowerShell ends the text at the second quote, and runs what follows.
    const hides = r'echo "\" ; rd x #"';
    const pattern = "grep 'a|b' f";
    for (final posix in ['linux', 'told']) {
      expect(on(posix, hides), isA<LlmRun>(), reason: posix);
      expect(on(posix, pattern), isA<LlmRun>(), reason: posix);
    }
    // One that has not said what it is, an ad-hoc connection, and one the app
    // does not have are held to every shell's reading.
    for (final other in ['windows', 'new', null, 'gone']) {
      expect(on(other, hides), isA<LlmAsk>(), reason: '$other');
      expect(on(other, 'echo hi'), isA<LlmRun>(), reason: '$other');
    }
    if (!Platform.isWindows) {
      expect(on(LocalDevice.id, pattern), isA<LlmRun>());
    }
  });

  test('a command in a terminal goes by that terminal\'s server', () {
    const tool = TerminalRunTool();
    for (final (server, windows) in [('linux', false), ('windows', true)]) {
      LlmStores.chat.put(
        ChatMeta(
          id: 'chat-$server',
          updatedAt: DateTime(2026),
          scope: AgentScope.terminal(server),
        ),
      );
      expect(tool.onWindows({}, 'chat-$server'), windows, reason: server);
    }
    expect(tool.onWindows({}, 'no-such-chat'), isTrue);
  });
}
