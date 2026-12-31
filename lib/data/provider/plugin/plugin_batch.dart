import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:server_box/data/model/server/server_private_info.dart';
import 'package:server_box/data/provider/plugin/plugin_service.dart';
import 'package:server_box/src/rust/api/plugin.dart' as ffi;

enum PluginBatchStatus {
  waiting,
  running,
  done,
  failed,

  /// Stopped by the person, before or while it ran.
  cancelled,
}

/// One server of a [PluginBatch].
final class PluginBatchEntry {
  PluginBatchEntry(this.spi);

  final Spi spi;

  PluginBatchStatus get status => _status;
  PluginBatchStatus _status = PluginBatchStatus.waiting;

  /// What the command answered, once it is done.
  String? get said => _said;
  String? _said;

  /// Why it did not run or did not end well, once it failed.
  Object? get error => _error;
  Object? _error;
}

/// Runs one command on several servers, a few at a time: one that fails leaves
/// the others to it.
final class PluginBatch extends ChangeNotifier {
  PluginBatch({
    required List<Spi> servers,
    required this.runOn,
    required this.createCancelHandle,
  }) : entries = [for (final spi in servers) PluginBatchEntry(spi)];

  static const maxAtOnce = 4;

  final List<PluginBatchEntry> entries;
  final Future<ffi.PluginCommandAnswer> Function(
    Spi spi,
    PluginCancelHandle cancel,
  )
  runOn;
  final PluginCancelHandle Function() createCancelHandle;

  final _running = <PluginCancelHandle>{};
  Future<void>? _activeRun;
  bool _disposed = false;

  bool get isRunning =>
      _activeRun != null ||
      entries.any(
        (e) => switch (e.status) {
          PluginBatchStatus.waiting || PluginBatchStatus.running => true,
          _ => false,
        },
      );

  int count(PluginBatchStatus status) =>
      entries.where((e) => e.status == status).length;

  /// Runs those that wait, until none does. Re-entrant calls share the active
  /// run instead of starting overlapping worker pools.
  Future<void> run() {
    if (_disposed) return Future.value();
    final active = _activeRun;
    if (active != null) return active;
    if (!entries.any((e) => e.status == PluginBatchStatus.waiting)) {
      return Future.value();
    }
    late final Future<void> future;
    future = _runWorkers().whenComplete(() {
      if (identical(_activeRun, future)) {
        _activeRun = null;
        _changed();
      }
    });
    _activeRun = future;
    return future;
  }

  Future<void> _runWorkers() async {
    Future<void> worker() async {
      while (!_disposed) {
        final next = entries
            .where((e) => e.status == PluginBatchStatus.waiting)
            .firstOrNull;
        if (next == null) return;
        await _run(next);
      }
    }

    await Future.wait([for (var i = 0; i < maxAtOnce; i++) worker()]);
  }

  /// Runs those again that failed or were stopped.
  Future<void> retry() {
    if (_disposed) return Future.value();
    final active = _activeRun;
    if (active != null) return active;
    for (final entry in entries) {
      switch (entry.status) {
        case PluginBatchStatus.failed || PluginBatchStatus.cancelled:
          entry
            .._status = PluginBatchStatus.waiting
            .._error = null;
        case PluginBatchStatus.waiting ||
            PluginBatchStatus.running ||
            PluginBatchStatus.done:
      }
    }
    _changed();
    return run();
  }

  /// Stops those that run, and leaves out those that wait.
  void cancel() {
    var changed = false;
    for (final entry in entries) {
      if (entry._status == PluginBatchStatus.waiting) {
        entry._status = PluginBatchStatus.cancelled;
        changed = true;
      }
    }
    for (final handle in _running.toList()) {
      if (!handle.isCancelled) {
        handle.cancel();
        changed = true;
      }
    }
    if (changed) _changed();
  }

  Future<void> _run(PluginBatchEntry entry) async {
    PluginCancelHandle? cancel;
    entry._status = PluginBatchStatus.running;
    try {
      cancel = createCancelHandle();
      _running.add(cancel);
      _changed();
      if (_disposed || cancel.isCancelled) {
        entry._status = PluginBatchStatus.cancelled;
        return;
      }
      switch (await runOn(entry.spi, cancel)) {
        case ffi.PluginCommandAnswer_Done(:final text):
          entry._said = text?.trim();
          entry._status = PluginBatchStatus.done;
        case ffi.PluginCommandAnswer_Refused(:final detail):
          entry._error = ffi.PluginBridgeError.invalidArguments(detail: detail);
          entry._status = PluginBatchStatus.failed;
      }
    } on ffi.PluginBridgeError_Cancelled {
      entry._status = PluginBatchStatus.cancelled;
    } catch (e) {
      entry._error = e;
      entry._status = PluginBatchStatus.failed;
    } finally {
      if (cancel != null) {
        _running.remove(cancel);
        cancel.dispose();
      }
      _changed();
    }
  }

  void _changed() {
    if (!_disposed) notifyListeners();
  }

  @override
  void dispose() {
    _disposed = true;
    cancel();
    super.dispose();
  }
}
