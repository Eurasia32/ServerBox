import 'dart:async';
import 'dart:typed_data';

import 'package:server_box/core/plugin/plugin_ffi_adapter.dart';
import 'package:server_box/src/rust/api/plugin.dart' as ffi;

/// Shared cooperative cancellation handle for plugin unit/widget tests.
final class FakePluginCancelHandle implements PluginCancelHandle {
  final Completer<void> _cancelled = Completer<void>();

  bool disposed = false;

  @override
  bool get isCancelled => _cancelled.isCompleted;

  @override
  Future<void> get onCancel => _cancelled.future;

  @override
  void cancel() {
    if (!_cancelled.isCompleted) _cancelled.complete();
  }

  @override
  void dispose() {
    cancel();
    disposed = true;
  }
}

/// Shared base fake implementing all 39 methods of [PluginFfiAdapter] so test
/// doubles only override the methods they exercise instead of relying on
/// `noSuchMethod`.
///
/// Lifecycle/query methods return empty/no-op defaults, [invokeCancellable]
/// forwards to [invoke], and unconfigured action methods throw
/// [UnimplementedError].
base class FakePluginFfiAdapter implements PluginFfiAdapter {
  @override
  Future<void> init(String rootDir) async {}

  @override
  Future<ffi.PluginEventCursor> subscribeEvents() =>
      throw UnimplementedError('subscribeEvents');

  @override
  Future<ffi.PluginPreview> inspectFsba(List<int> bytes, String locale) =>
      throw UnimplementedError('inspectFsba');

  @override
  Future<ffi.PluginPreview> inspectDevDir(String dir, String locale) =>
      throw UnimplementedError('inspectDevDir');

  @override
  Future<ffi.PluginInfo> installFsba(
    List<int> bytes,
    String locale, {
    required bool approvePermissions,
    List<String>? reviewedPermissions,
    List<String>? reviewedExecAllow,
    List<String>? reviewedHttpAllow,
    ffi.PluginGuardInfo? reviewedGuards,
    List<String>? preApprovedPermissions,
    bool? initialEnabled,
    ffi.PluginExpectedInstall? expectedState,
  }) => throw UnimplementedError('installFsba');

  @override
  Future<ffi.PluginInfo> mountDevDir(
    String dir,
    String locale, {
    required bool approvePermissions,
    List<String>? reviewedPermissions,
    List<String>? reviewedExecAllow,
    List<String>? reviewedHttpAllow,
    ffi.PluginGuardInfo? reviewedGuards,
  }) => throw UnimplementedError('mountDevDir');

  @override
  Future<ffi.PluginInfo> reload(String id, String locale) =>
      throw UnimplementedError('reload');

  @override
  Future<ffi.PluginInfo> rollback(
    String id,
    String locale, {
    String? expectedVersion,
  }) => throw UnimplementedError('rollback');

  @override
  Future<List<String>> setRevocations(String raw) async => const [];

  @override
  Future<ffi.PluginInfo> approvePermissions(
    String id,
    String locale, {
    List<String>? expectedPermissions,
    List<String>? expectedExecAllow,
    List<String>? expectedHttpAllow,
    BigInt? expectedGeneration,
    String? expectedWasmDigest,
    ffi.PluginGuardInfo? expectedGuards,
  }) => throw UnimplementedError('approvePermissions');

  @override
  Future<void> setEnabled(String id, bool enabled, String locale) async {}

  @override
  Future<void> remove(String id) async {}

  @override
  Future<List<ffi.PluginInfo>> list(String locale) async => const [];

  @override
  Future<List<ffi.PluginUnresolvedGuard>> unresolvedFailClosedGuards(
    String locale,
  ) async => const [];

  @override
  Future<bool> hasKnownId(String id) async => false;

  @override
  Future<bool> hasLiveOrUnresolvedDev(String id) async => false;

  @override
  Future<String> invoke(
    ffi.PluginInvokeRequest req,
    FutureOr<ffi.PluginHostReply> Function(ffi.PluginHostCall) hostCall,
  ) => throw UnimplementedError('invoke');

  @override
  PluginCancelHandle createCancelHandle() => FakePluginCancelHandle();

  @override
  Future<String> invokeCancellable(
    ffi.PluginInvokeRequest req,
    PluginCancelHandle cancel,
    FutureOr<ffi.PluginHostReply> Function(ffi.PluginHostCall) hostCall,
  ) => invoke(req, hostCall);

  @override
  Future<List<String>> dispatchHook(
    ffi.PluginHookEvent event,
    FutureOr<ffi.PluginHostReply> Function(String pluginId, ffi.PluginHostCall)
    hostCall, {
    String? only,
    String? scope,
    String? targetId,
    List<String>? excludedPlugins,
    String? locale,
  }) async => const [];

  @override
  Future<List<String>> tellMetricChanges(
    FutureOr<ffi.PluginHostReply> Function(String pluginId, ffi.PluginHostCall)
    hostCall, {
    required String targetId,
    String? scope,
    required String locale,
    List<String>? excludedPlugins,
  }) async => const [];

  @override
  Future<List<ffi.PluginObjection>> guard(
    ffi.PluginGuardedAction action,
    FutureOr<ffi.PluginHostReply> Function(String pluginId, ffi.PluginHostCall)
    hostCall, {
    required String targetId,
    String? scope,
    required String locale,
    List<String>? excludedPlugins,
  }) async => const [];

  @override
  Future<ffi.PluginCommandAnswer> runCommand(
    String id,
    String command,
    ffi.PluginCommandTarget target,
    String args,
    PluginCancelHandle cancel,
    FutureOr<ffi.PluginHostReply> Function(ffi.PluginHostCall) hostCall, {
    String? scope,
    String? targetId,
    String? locale,
  }) async => const ffi.PluginCommandAnswer.done();

  @override
  Future<List<ffi.PluginSettingProblem>> checkCommand(
    String id,
    String command,
    String args,
  ) async => const [];

  @override
  Future<ffi.PluginToolCall> toolCall(
    String id,
    String command,
    String arguments, {
    String? serverId,
  }) => throw UnimplementedError('toolCall');

  @override
  Future<ffi.PluginCommandAnswer> runAgentCommand(
    String id,
    String command,
    String arguments,
    PluginCancelHandle cancel,
    FutureOr<ffi.PluginHostReply> Function(ffi.PluginHostCall) hostCall, {
    String? scope,
    String? serverId,
    String? locale,
    BigInt? expectedGeneration,
    String? expectedWasmDigest,
  }) async => const ffi.PluginCommandAnswer.done();

  @override
  Future<List<ffi.PluginSetting>> settings(
    String id,
    String stored,
    String locale,
  ) async => const [];

  @override
  Future<ffi.PluginSettingsCheck> checkSettings(
    String id,
    String values, {
    BigInt? expectedGeneration,
    List<String>? expectedSecretKeys,
  }) async => ffi.PluginSettingsCheck(
    problems: const [],
    secretKeys: const [],
    generation: expectedGeneration ?? BigInt.one,
  );

  @override
  Future<ffi.PluginUsage?> usage(String id) async => null;

  @override
  Future<int> trimIdleInstances(Duration maxAge) async => 0;

  @override
  Future<bool> hasProbePlugins() async => false;

  @override
  Future<ffi.PluginProbeBatch?> planSshProbes({
    required String targetId,
    required String targetOs,
    required bool focused,
    List<String>? excludedPlugins,
  }) async => null;

  @override
  Future<ffi.PluginProbeRunSummary> completeSshProbes({
    required ffi.PluginProbeBatch batch,
    required Uint8List stdout,
    required String targetId,
    List<String>? excludedPlugins,
    required FutureOr<ffi.PluginHostReply> Function(
      String pluginId,
      ffi.PluginHostCall,
    )
    hostCall,
  }) async => ffi.PluginProbeRunSummary(
    parsedPlugins: const [],
    failedPlugins: const [],
    timings: const [],
    metricsRevision: BigInt.zero,
  );

  @override
  Future<ffi.PluginProbeRunSummary> runLocalProbes({
    required String targetId,
    required String targetOs,
    required bool focused,
    List<String>? excludedPlugins,
    required FutureOr<ffi.PluginHostReply> Function(
      String pluginId,
      ffi.PluginHostCall,
    )
    hostCall,
  }) async => ffi.PluginProbeRunSummary(
    parsedPlugins: const [],
    failedPlugins: const [],
    timings: const [],
    metricsRevision: BigInt.zero,
  );

  @override
  Future<void> removeProbeTarget(String targetId) async {}

  @override
  Future<ffi.PluginAsset> readAsset(String pluginId, String path) =>
      throw UnimplementedError('readAsset');

  @override
  Future<String?> depsProbeScript(String pluginId) async => null;

  @override
  Future<String> depsParseProbe(
    String pluginId,
    String stdout,
    String locale,
  ) => throw UnimplementedError('depsParseProbe');

  @override
  Future<String> depsPlanInstall(
    String pluginId,
    String reportJson,
    List<String> selectedTools, {
    bool requireAuto = false,
    BigInt? expectedGeneration,
  }) => throw UnimplementedError('depsPlanInstall');
}
