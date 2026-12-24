import 'dart:async';
import 'dart:io';

import 'package:dartssh2/dartssh2.dart';
import 'package:fl_lib/fl_lib.dart' show Err;
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:logging/logging.dart';
import 'package:server_box/core/plugin/plugin_service.dart';
import 'package:server_box/core/route/failures.dart';
import 'package:server_box/data/model/app/error.dart';
import 'package:server_box/data/provider/plugin/plugins.dart';
import 'package:server_box/src/rust/api/plugin.dart' as ffi;

/// Container-scoped dispatcher coordinating throttled, deduplicated lifecycle
/// hook dispatch from host server events to enabled plugins without eagerly
/// initializing the Wasmtime runtime when no plugins are loaded.
final class PluginHookDispatcher {
  static const _statusMinInterval = Duration(seconds: 10);
  static const _maxTrackedServers = 512;
  static final _log = Logger('PluginHooks');

  final Map<String, DateTime> _lastStatusAt = {};

  /// Servers that answered since they last failed or were closed.
  final Set<String> _connected = {};

  /// What each failing server's plugins were last told, so the polls that go
  /// on failing the same way say nothing.
  final Map<String, ffi.PluginServerErrorKind> _failing = {};
  final Set<String> _inFlight = {};
  final Map<String, Future<void>> _inventoryQueue = {};
  bool _disposed = false;

  /// Dispatches typed `serverConnected` (on state transition into `finished`)
  /// and throttled `serverStatus` hooks concurrently to enabled plugins.
  Future<void> onServerRefreshed({
    required ProviderContainer container,
    required String serverId,
    required bool justConnected,
    required String transport,
  }) async {
    if (_disposed) return;
    _connected.add(serverId);
    _failing.remove(serverId);
    final plugins = _pluginsOf(container);
    if (plugins.isEmpty) return;

    final tasks = <Future<void>>[];

    if (justConnected &&
        _hasHookSubscriber(plugins, ffi.PluginHookKind.serverConnected)) {
      tasks.add(
        _dispatchOnce(
          container: container,
          serverId: serverId,
          kind: ffi.PluginHookKind.serverConnected,
          event: ffi.PluginHookEvent.serverConnected(
            serverId: serverId,
            transport: transport,
          ),
        ),
      );
    }

    if (_hasHookSubscriber(plugins, ffi.PluginHookKind.serverStatus)) {
      final now = DateTime.now();
      final last = _lastStatusAt[serverId];
      final key = _key(ffi.PluginHookKind.serverStatus, serverId);
      if (!_inFlight.contains(key) &&
          (last == null || now.difference(last) >= _statusMinInterval)) {
        _pruneStatusTimestamps(now);
        _lastStatusAt[serverId] = now;
        tasks.add(
          _dispatchOnce(
            container: container,
            serverId: serverId,
            kind: ffi.PluginHookKind.serverStatus,
            event: ffi.PluginHookEvent.serverStatus(
              serverId: serverId,
              transport: transport,
            ),
          ),
        );
      }
    }

    if (tasks.isNotEmpty) {
      await Future.wait(tasks);
    }
  }

  /// A refresh of [serverId] failed with [error]: `serverDisconnected` when it
  /// had been answering, and `serverError` once until it answers again or
  /// fails another way.
  Future<void> onServerFailed({
    required ProviderContainer container,
    required String serverId,
    required Err? error,
  }) async {
    if (_disposed) return;
    final plugins = _pluginsOf(container);
    if (plugins.isEmpty) {
      _connected.remove(serverId);
      return;
    }
    final kind = serverErrorKindOf(error);
    final hasDisconnectSub = _hasHookSubscriber(
      plugins,
      ffi.PluginHookKind.serverDisconnected,
    );
    // Keep `_connected` while a prior disconnect dispatch is still in flight so
    // a subsequent disconnect after a quick recovery is retried on the next
    // failed refresh instead of being silently dropped.
    final tellDisconnect =
        _connected.contains(serverId) &&
        hasDisconnectSub &&
        !_inFlight.contains(
          _key(ffi.PluginHookKind.serverDisconnected, serverId),
        );
    if (tellDisconnect || !hasDisconnectSub) {
      _connected.remove(serverId);
    }
    // Not while the last one is still being told: it would be dropped, and
    // taken for told. The next failed refresh asks again.
    final tellError =
        _failing[serverId] != kind &&
        !_inFlight.contains(_key(ffi.PluginHookKind.serverError, serverId)) &&
        _hasHookSubscriber(plugins, ffi.PluginHookKind.serverError);
    if (tellError) _failing[serverId] = kind;
    await Future.wait([
      if (tellDisconnect)
        _dispatchOnce(
          container: container,
          serverId: serverId,
          kind: ffi.PluginHookKind.serverDisconnected,
          event: ffi.PluginHookEvent.serverDisconnected(
            serverId: serverId,
            reason: ffi.PluginDisconnectReason.failed,
          ),
        ),
      if (tellError)
        _dispatchOnce(
          container: container,
          serverId: serverId,
          kind: ffi.PluginHookKind.serverError,
          event: ffi.PluginHookEvent.serverError(
            serverId: serverId,
            error: kind,
          ),
        ),
    ]);
  }

  /// [serverId]'s connection was ended on this side, for [reason].
  Future<void> onServerClosed({
    required ProviderContainer container,
    required String serverId,
    required ffi.PluginDisconnectReason reason,
  }) async {
    if (_disposed) return;
    _failing.remove(serverId);
    if (!_connected.remove(serverId)) return;
    await _dispatchIfSubscribed(
      container: container,
      serverId: serverId,
      kind: ffi.PluginHookKind.serverDisconnected,
      event: ffi.PluginHookEvent.serverDisconnected(
        serverId: serverId,
        reason: reason,
      ),
    );
  }

  /// [added] and [removed] servers. Called while the plugins' per-server scopes
  /// still name the removed ones, so a plugin hears only of its own.
  Future<void> onServersChanged({
    required ProviderContainer container,
    Iterable<String> added = const [],
    Iterable<String> removed = const [],
  }) async {
    if (_disposed) return;
    final plugins = _pluginsOf(container);
    final hasRemoved = _hasHookSubscriber(
      plugins,
      ffi.PluginHookKind.serverRemoved,
    );
    final hasAdded = _hasHookSubscriber(
      plugins,
      ffi.PluginHookKind.serverAdded,
    );
    PluginService? svc;
    if (hasRemoved || hasAdded) {
      try {
        svc = container.read(pluginServiceProvider);
      } on StateError {
        return;
      }
    }
    final tasks = <Future<void>>[];
    for (final id in removed) {
      _connected.remove(id);
      _failing.remove(id);
      _lastStatusAt.remove(id);
      if (!hasRemoved || svc == null) continue;
      // Snapshot per-server exclusions now while the removed server is still in
      // scope, then queue delivery serially per server so rapid add/remove
      // transitions are never coalesced away.
      final excluded = svc.excludedPluginsForServer(id);
      tasks.add(
        _enqueueInventory(
          container: container,
          svc: svc,
          serverId: id,
          kind: ffi.PluginHookKind.serverRemoved,
          event: ffi.PluginHookEvent.serverRemoved(serverId: id),
          excludedPlugins: excluded,
        ),
      );
    }
    for (final id in added) {
      if (!hasAdded || svc == null) continue;
      final excluded = svc.excludedPluginsForServer(id);
      tasks.add(
        _enqueueInventory(
          container: container,
          svc: svc,
          serverId: id,
          kind: ffi.PluginHookKind.serverAdded,
          event: ffi.PluginHookEvent.serverAdded(serverId: id),
          excludedPlugins: excluded,
        ),
      );
    }
    if (tasks.isNotEmpty) {
      await Future.wait(tasks);
    }
  }

  Future<void> _enqueueInventory({
    required ProviderContainer container,
    required PluginService svc,
    required String serverId,
    required ffi.PluginHookKind kind,
    required ffi.PluginHookEvent event,
    required List<String> excludedPlugins,
  }) {
    final prev = _inventoryQueue[serverId];
    Future<void> run() async {
      if (_disposed) return;
      try {
        await svc.dispatchHook(
          container: container,
          event: event,
          serverId: serverId,
          excludedPlugins: excludedPlugins,
        );
      } on StateError {
        // Container was disposed while the hook was running.
      } catch (e, s) {
        _log.warning('hook ${kind.name} for $serverId failed: $e', e, s);
      }
    }

    late final Future<void> next;
    final body = prev == null ? run() : prev.then((_) => run());
    next = body.whenComplete(() {
      if (identical(_inventoryQueue[serverId], next)) {
        _inventoryQueue.remove(serverId);
      }
    });
    _inventoryQueue[serverId] = next;
    return next;
  }

  /// The loaded plugins, without bootstrapping the Wasmtime runtime when
  /// [pluginsProvider] has never been initialized.
  static List<ffi.PluginInfo> _pluginsOf(ProviderContainer container) {
    try {
      if (!container.read(pluginsProvider.exists)) return const [];
      return container.read(pluginsProvider).asData?.value.plugins ?? const [];
    } on StateError {
      return const [];
    }
  }

  Future<void> _dispatchIfSubscribed({
    required ProviderContainer container,
    required String serverId,
    required ffi.PluginHookKind kind,
    required ffi.PluginHookEvent event,
  }) async {
    if (!_hasHookSubscriber(_pluginsOf(container), kind)) return;
    await _dispatchOnce(
      container: container,
      serverId: serverId,
      kind: kind,
      event: event,
    );
  }

  void _pruneStatusTimestamps(DateTime now) {
    if (_lastStatusAt.length < _maxTrackedServers) return;
    _lastStatusAt.removeWhere(
      (_, ts) => now.difference(ts) >= _statusMinInterval * 6,
    );
    while (_lastStatusAt.length >= _maxTrackedServers) {
      _lastStatusAt.remove(_lastStatusAt.keys.first);
    }
  }

  static bool _hasHookSubscriber(
    List<ffi.PluginInfo> plugins,
    ffi.PluginHookKind kind,
  ) {
    for (final p in plugins) {
      if (!p.enabled || !p.hasHooks) continue;
      if (p.subscribedHooks.contains(kind)) {
        return true;
      }
    }
    return false;
  }

  static String _key(ffi.PluginHookKind kind, String serverId) =>
      '${kind.name}::$serverId';

  Future<void> _dispatchOnce({
    required ProviderContainer container,
    required String serverId,
    required ffi.PluginHookKind kind,
    required ffi.PluginHookEvent event,
  }) async {
    if (_disposed) return;
    final key = _key(kind, serverId);
    if (!_inFlight.add(key)) return;
    try {
      final svc = container.read(pluginServiceProvider);
      await svc.dispatchHook(
        container: container,
        event: event,
        serverId: serverId,
      );
    } on StateError {
      // Container was disposed while the hook was running.
    } catch (e, s) {
      _log.warning('hook ${kind.name} for $serverId failed: $e', e, s);
    } finally {
      _inFlight.remove(key);
    }
  }

  void dispose() {
    _disposed = true;
    _lastStatusAt.clear();
    _connected.clear();
    _failing.clear();
    _inFlight.clear();
    _inventoryQueue.clear();
  }
}

/// What a plugin is told of [error]: its kind, never its words, which may name
/// hosts, accounts and commands.
ffi.PluginServerErrorKind serverErrorKindOf(Err? error) {
  if (error == null) return ffi.PluginServerErrorKind.unreachable;
  if (error case SSHErr(
    type: SSHErrType.interactiveAuth || SSHErrType.passwordChangeRequired,
  )) {
    return ffi.PluginServerErrorKind.interaction;
  }
  return switch (classifyDialFailure(error)) {
    DialFailureClass.verificationMismatch ||
    DialFailureClass.firstContact => ffi.PluginServerErrorKind.verification,
    DialFailureClass.authentication => ffi.PluginServerErrorKind.authentication,
    DialFailureClass.unapprovedCommand ||
    DialFailureClass.userDecision => ffi.PluginServerErrorKind.interaction,
    DialFailureClass.configuration => ffi.PluginServerErrorKind.configuration,
    DialFailureClass.proxyDenial => ffi.PluginServerErrorKind.unreachable,
    DialFailureClass.unreachable =>
      _answered(error)
          ? ffi.PluginServerErrorKind.status
          : ffi.PluginServerErrorKind.unreachable,
  };
}

/// Whether [error] is of a server that was reached, and not of its connection.
bool _answered(Err error) => switch (error) {
  SSHErr(:final type, :final cause) => switch (type) {
    SSHErrType.segments ||
    SSHErrType.writeScript ||
    SSHErrType.getStatus => !_isConnectionLoss(cause),
    _ => false,
  },
  MonitorHttpErr(:final type) => switch (type) {
    MonitorHttpErrType.invalidResponse ||
    MonitorHttpErrType.notGranted ||
    MonitorHttpErrType.forbidden ||
    MonitorHttpErrType.notFound ||
    MonitorHttpErrType.badRequest => true,
    _ => false,
  },
  LocalServerErr() => true,
  _ => false,
};

bool _isConnectionLoss(Object? cause) => switch (cause) {
  SSHSocketError() ||
  SSHStateError() ||
  SSHKeepAliveError() ||
  SSHHandshakeError() ||
  SocketException() ||
  TimeoutException() ||
  HandshakeException() ||
  HttpException() => true,
  _ => false,
};
