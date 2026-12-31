import 'dart:io';

import 'package:fl_lib/fl_lib.dart' show Paths;
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:server_box/core/plugin/plugin_objection.dart';
import 'package:server_box/data/provider/plugin/plugin_guards.dart';
import 'package:server_box/data/provider/plugin/plugins.dart';
import 'package:server_box/data/store/stores.dart';
import 'package:server_box/src/rust/api/plugin.dart';

import '../../helpers/plugin_hooks.dart';
import '../../helpers/test_db.dart';

const _reboot = PluginGuardedAction.power(action: PluginPowerAction.reboot);

void main() {
  late Directory tempDir;

  setUpAll(() async {
    tempDir = await Directory.systemTemp.createTemp('sbm-plugin-guards-');
    Paths.doc = tempDir.path;
  });

  tearDownAll(() async => tempDir.delete(recursive: true));

  setUp(openTestDb);
  tearDown(closeTestDb);

  ProviderContainer containerOf(RecordingHooks hooks) {
    final container = ProviderContainer(overrides: hooks.overrides);
    addTearDown(container.dispose);
    return container;
  }

  test('only a loaded plugin approved to guard is asked', () async {
    final plain = RecordingHooks(const []);
    var container = containerOf(plain);
    await container.read(pluginsProvider.future);
    expect(await guardRefusal(container, 's', _reboot), isNull);
    expect(plain.guarded, isEmpty);

    final guard = RecordingHooks(const [], onGuard: (_) => '');
    container = containerOf(guard);
    // UI callers do not eagerly initialize plugins before the home page loads.
    expect(await guardRefusal(container, 's', _reboot), isNull);
    expect(guard.guarded, isEmpty);
    // Background callers (App MCP) pass warm: true so guards are never bypassed.
    expect(
      await pluginObjections(container, 's', _reboot, warm: true),
      [const PluginObjection(id: 'example.hooked', title: 'Hooked', reason: '')],
    );
    expect(guard.guarded, [('s', _reboot)]);
  });

  test('one kept from a server or guarding another action is not asked', () async {
    Stores.setting.pluginAllowedServers.put({
      'example.hooked': ['other'],
    });
    final guard = RecordingHooks(
      const [],
      onGuard: (_) => null,
      guardActions: const ['power'],
    );
    final container = containerOf(guard);
    await container.read(pluginsProvider.future);
    // Disallowed server: skipped completely.
    expect(await guardRefusal(container, 's', _reboot), isNull);
    // Unrelated action kind: skipped completely.
    expect(
      await guardRefusal(
        container,
        'other',
        const PluginGuardedAction.fileDelete(paths: ['/tmp/a']),
      ),
      isNull,
    );
    // Allowed server + matching action: asked.
    expect(await guardRefusal(container, 'other', _reboot), isNull);
    expect(guard.guarded, [('other', _reboot)]);
  });

  test('catch fallback respects failClosed and never blocks fail-open guards', () async {
    final closed = RecordingHooks(
      const [],
      onGuard: (_) => throw const PluginBridgeError.notInitialized(),
      guardFailClosed: true,
    );
    var container = containerOf(closed);
    await container.read(pluginsProvider.future);
    expect(
      await guardRefusal(container, 's', _reboot),
      objectionText('Hooked', null),
    );

    final open = RecordingHooks(
      const [],
      onGuard: (_) => throw const PluginBridgeError.notInitialized(),
      guardFailClosed: false,
    );
    container = containerOf(open);
    await container.read(pluginsProvider.future);
    expect(await guardRefusal(container, 's', _reboot), isNull);
  });
}
