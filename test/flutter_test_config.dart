import 'dart:async';
import 'dart:io';

import 'package:fl_lib/fl_lib.dart' show SyncKeyring, SyncRecorder;
import 'package:fl_lib/theme.dart';
import 'package:fl_pi_llm/fl_pi_llm.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:server_box/app.dart';
import 'package:server_box/core/monitor/dial_hooks.dart';
import 'package:server_box/core/monitor/monitor_login_devices.dart';
import 'package:server_box/core/plugin/plugin_image_cache.dart';
import 'package:server_box/core/route/dial_trace.dart';
import 'package:server_box/core/route/route_dial_service.dart';
import 'package:server_box/core/ssh/dial_hooks.dart';
import 'package:server_box/core/sync/sync.dart';
import 'package:server_box/data/res/season.dart';
import 'package:server_box/src/rust/frb_generated.dart';

/// Runs before every test file.
///
/// The shared theme code reads the app's settings through a host set once at
/// launch; the app does it in `main`, and this is the tests' launch. The store
/// it reads is resolved per call, so each test's own store is the one read.
///
/// fl_lib reads themes in Rust and fl_pi_llm reads skills in Rust; the app
/// loads both at launch. Here they are the libraries the build hooks put under
/// `build/native_assets`.
Future<void> testExecutable(FutureOr<void> Function() testMain) async {
  installAppBindings();
  // The platform Keychain/Keystore is not there under `flutter test`, and
  // what one test's agent handed out is not the next test's.
  MonitorLoginDevices.store = MemoryDeviceTokenStore();
  setUp(MonitorLoginDevices.resetForTest);
  // One season whatever the date it runs on; a winter test says so.
  setUp(() => Season.clock = () => DateTime(2026, 6, 15));
  // Reset process-wide test singletons after each test so tests within a file
  // stay isolated. Single-isolate suite consolidation across files remains
  // deferred: CI shards by file (`.github/workflows/ci.yml`) and `Paths.*` in
  // `packages/fl_lib/lib/src/core/utils/platform/path.dart` uses `static late
  // final String` fields (requiring a separate `fl_lib` submodule PR).
  tearDown(() async {
    await RouteDialService.resetPoolsForTesting();
    SshDialHooks.current = null;
    MonitorDialHooks.current = null;
    DialNetworkProbe.resetCacheForTesting();
    PluginImageCache.remoteFetcherOverride = null;
    PluginImageCache.clear();
    SyncKeyring.resetForTest();
    SyncRecorder.resetForTest();
    BakSyncer.resetForTest();
  });
  if (_nativeAsset('fl_lib_ffi') case final lib?) {
    await ThemeRust.ensureInitialized(library: lib);
  }
  if (_nativeAsset('fl_pi_llm') case final lib?) {
    await FlPiLlm.loadLibrary(externalLibrary: lib);
  }
  if (!RustLib.instance.initialized) {
    if (_nativeAsset('sbm_ffi') case final lib?) {
      await RustLib.init(externalLibrary: lib);
    }
  }
  await testMain();
}

ExternalLibrary? _nativeAsset(String name) {
  final candidates = switch (Platform.operatingSystem) {
    'macos' => [
      'build/native_assets/macos/lib$name.dylib',
      if (name == 'sbm_ffi') 'target/debug/lib$name.dylib',
    ],
    'windows' => [
      'build/native_assets/windows/$name.dll',
      if (name == 'sbm_ffi') 'target/debug/$name.dll',
    ],
    _ => [
      'build/native_assets/linux/lib$name.so',
      if (name == 'sbm_ffi') 'target/debug/lib$name.so',
    ],
  };
  for (final path in candidates) {
    if (File(path).existsSync()) return ExternalLibrary.open(path);
  }
  return null;
}
