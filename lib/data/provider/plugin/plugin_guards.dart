import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:logging/logging.dart';
import 'package:server_box/core/plugin/plugin_objection.dart';
import 'package:server_box/data/provider/plugin/plugins.dart';
import 'package:server_box/src/rust/api/plugin.dart' as ffi;

final _log = Logger('PluginGuards');

final _lastGuardWarmRetry = Expando<DateTime>('guardWarmRetry');
const _guardWarmRetryCooldown = Duration(seconds: 5);

String _guardActionKind(ffi.PluginGuardedAction action) => switch (action) {
  ffi.PluginGuardedAction_Container() => 'container',
  ffi.PluginGuardedAction_Power() => 'power',
  ffi.PluginGuardedAction_FileDelete() => 'file-delete',
};

/// The plugins that do not let [action] be done to [serverId]
/// (`sbm:app/guards`). Asked before the app does it, whoever asked for it: a
/// person, or an MCP client. What a command line does is not asked about.
///
/// Pass [warm] = `true` from background entry points (such as App MCP) that may
/// handle requests before the home UI initializes [pluginsProvider].
Future<List<ffi.PluginObjection>> pluginObjections(
  ProviderContainer container,
  String serverId,
  ffi.PluginGuardedAction action, {
  bool warm = false,
}) async {
  final exists = container.read(pluginsProvider.exists);
  if (!exists && !warm) return const [];
  final List<ffi.PluginInfo> plugins;
  try {
    if (exists && container.read(pluginsProvider).hasError) {
      final now = DateTime.now();
      final last = _lastGuardWarmRetry[container];
      if (last != null && now.difference(last) < _guardWarmRetryCooldown) {
        return const [];
      }
      _lastGuardWarmRetry[container] = now;
      container.invalidate(pluginsProvider);
    }
    plugins = (await container.read(pluginsProvider.future)).plugins;
  } catch (e, s) {
    _log.warning('no plugins to ask', e, s);
    return const [];
  }
  final service = container.read(pluginServiceProvider);
  final kind = _guardActionKind(action);
  final guards = [
    for (final p in plugins)
      if (p.enabled &&
          p.pendingPermissions.isEmpty &&
          p.revoked == null &&
          p.tripped == null &&
          p.approvedPermissions.contains('guard') &&
          service.isServerAllowed(p.id, serverId) &&
          p.guards != null &&
          p.guards!.actions.contains(kind))
        p,
  ];
  if (guards.isEmpty) return const [];
  final timeoutByPlugin = {
    for (final p in guards) p.id: p.guards!.timeoutMs,
  };
  try {
    return await service.guard(
      container: container,
      serverId: serverId,
      action: action,
      timeoutByPlugin: timeoutByPlugin,
    );
  } catch (e, s) {
    _log.warning('guards could not be asked', e, s);
    return [
      for (final p in guards)
        if (p.guards!.failClosed)
          ffi.PluginObjection(id: p.id, title: p.title, reason: null),
    ];
  }
}

/// Why the plugins do not let [action] be done to [serverId], a line for each;
/// null when they do.
Future<String?> guardRefusal(
  ProviderContainer container,
  String serverId,
  ffi.PluginGuardedAction action,
) async {
  final objections = await pluginObjections(container, serverId, action);
  if (objections.isEmpty) return null;
  return objections.map((o) => objectionText(o.title, o.reason)).join('\n');
}
