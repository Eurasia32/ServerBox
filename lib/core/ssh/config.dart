import 'dart:convert';
import 'dart:ffi';
import 'dart:io';
import 'package:crypto/crypto.dart' show sha1;
import 'package:fl_lib/fl_lib.dart';
import 'package:flutter/foundation.dart' show visibleForTesting;
import 'package:server_box/data/model/route/credential.dart' as route;

/// Utility class for OpenSSH config path/token expansion and existence checks.
abstract final class SSHConfig {

  static String? get _homePath {
    final homePath = isWindows
        ? Platform.environment['USERPROFILE']
        : Platform.environment['HOME'];
    if (homePath == null || homePath.isEmpty) {
      return null;
    }
    return homePath;
  }

  static final _identityFileToken = RegExp(r'%([%duhnpr])');

  static String expandIdentityFile(
    String path, {
    required String hostname,
    required String remoteUser,
    String? originalHost,
    int port = 22,
  }) {
    final home = _homePath ?? '';
    final localUser =
        Platform.environment['USER'] ?? Platform.environment['USERNAME'] ?? '';
    final tokens = {
      '%': '%',
      'd': home,
      'u': localUser,
      'h': hostname,
      'n': originalHost ?? hostname,
      'p': '$port',
      'r': remoteUser,
    };
    final expanded = path.replaceAllMapped(
      _identityFileToken,
      (m) => tokens[m[1]!]!,
    );
    return _expandTilde(expanded);
  }

  /// The socket an `IdentityAgent` value names, as OpenSSH reads one:
  /// `SSH_AUTH_SOCK` (or any `$NAME`) is that variable's value, anything else
  /// a path expanded as [_expandSocketPath] does. Null when it names a
  /// variable that is not set, or a token this does not know.
  static String? expandIdentityAgent(
    String value, {
    required String hostname,
    required String remoteUser,
    String? originalHost,
    int port = 22,
    @visibleForTesting Map<String, String>? environment,
  }) {
    final env = environment ?? Platform.environment;
    if (value == route.SshCredential.authSock) return _variable(env, value);
    if (_envVariable.firstMatch(value) case final m?) {
      return _variable(env, m[1]!);
    }
    return _expandSocketPath(
      value,
      env: env,
      hostname: hostname,
      remoteUser: remoteUser,
      originalHost: originalHost,
      port: port,
    );
  }

  /// The socket an OpenSSH master for this host listens on, as a
  /// `ControlPath` names it; null for one naming a variable that is not set,
  /// or a token this does not know.
  ///
  /// The host is lowercased first, as OpenSSH does before expanding either
  /// `%h` or `%C`. `%C` is its connection hash: SHA-1 of the local host name,
  /// the host, the port, the remote user and the `ProxyJump` value, which a
  /// host with a jump of its own would need and this does not have, so that
  /// one's master is not found.
  static String? expandControlPath(
    String value, {
    required String hostname,
    required String remoteUser,
    String? originalHost,
    int port = 22,
    @visibleForTesting Map<String, String>? environment,
    @visibleForTesting String? localHost,
  }) {
    final env = environment ?? Platform.environment;
    final thisHost = localHost ?? Platform.localHostname;
    final host = hostname.toLowerCase();
    return _expandSocketPath(
      value,
      env: env,
      hostname: host,
      remoteUser: remoteUser,
      originalHost: originalHost,
      port: port,
      localHost: thisHost,
      extra: {
        'C': sha1
            .convert(utf8.encode('$thisHost$host$port$remoteUser'))
            .toString(),
        'j': '',
      },
    );
  }

  /// [value] with `~`, `${NAME}` and the tokens `%%`, `%d`, `%u`, `%i`, `%h`,
  /// `%n`, `%k`, `%p`, `%r`, `%l` and `%L` (and [extra]'s) expanded in one
  /// pass, so a value never has its own text read for tokens again.
  static String? _expandSocketPath(
    String value, {
    required Map<String, String> env,
    required String hostname,
    required String remoteUser,
    required String? originalHost,
    required int port,
    String? localHost,
    Map<String, String> extra = const {},
  }) {
    final thisHost = localHost ?? Platform.localHostname;
    final tokens = {
      '%': '%',
      'd': _homePath ?? '',
      'u': env['USER'] ?? env['USERNAME'] ?? '',
      'i': ?_localUid,
      'h': hostname,
      'n': originalHost ?? hostname,
      'k': originalHost ?? hostname,
      'p': '$port',
      'r': remoteUser,
      'l': thisHost,
      'L': thisHost.split('.').first,
      ...extra,
    };
    var unresolved = false;
    final expanded = value.replaceAllMapped(_pathReference, (m) {
      final v = m[1] != null ? _variable(env, m[1]!) : tokens[m[2]];
      if (v == null) unresolved = true;
      return v ?? '';
    });
    return unresolved ? null : _expandTilde(expanded);
  }

  static String? _variable(Map<String, String> env, String name) {
    final v = env[name];
    return v == null || v.isEmpty ? null : v;
  }

  /// This process's numeric user id; none on Windows, which has no such
  /// thing.
  static final String? _localUid = () {
    if (Platform.isWindows) return null;
    try {
      final getuid = DynamicLibrary.process()
          .lookupFunction<Uint32 Function(), int Function()>('getuid');
      return '${getuid()}';
    } catch (_) {
      return null;
    }
  }();

  static final _envVariable = RegExp(r'^\$([A-Za-z_][A-Za-z0-9_]*)$');
  static final _pathReference = RegExp(
    r'\$\{([A-Za-z_][A-Za-z0-9_]*)\}|%(.?)',
  );

  static String _expandTilde(String path) {
    if (!path.startsWith('~')) return path;
    final separator = path.indexOf(RegExp(r'[/\\]'));
    final user = path.substring(1, separator == -1 ? path.length : separator);
    final suffix = separator == -1 ? '' : path.substring(separator);
    if (user.isEmpty) {
      final home = _homePath;
      return home == null ? path : '$home$suffix';
    }

    final localUser =
        Platform.environment['USER'] ?? Platform.environment['USERNAME'];
    if (user == localUser && _homePath != null) return '$_homePath$suffix';
    if (!Platform.isWindows && RegExp(r'^[A-Za-z0-9._-]+$').hasMatch(user)) {
      try {
        for (final line in File('/etc/passwd').readAsLinesSync()) {
          final fields = line.split(':');
          if (fields.length > 5 && fields.first == user) {
            return '${fields[5]}$suffix';
          }
        }
      } catch (_) {}
    }
    return path;
  }

  /// Candidate SSH config paths, including the macOS user-home fallback.
  static List<String> get _possibleConfigPaths {
    final paths = <String>[];
    final homePath = _homePath;

    if (homePath != null) {
      paths.add('$homePath/.ssh/config');

      // Sandboxed apps may report a container home instead of the user's home.
      if (isMacOS) {
        final username = Platform.environment['USER'];
        if (username != null) {
          paths.add('/Users/$username/.ssh/config');
        }
      }
    }

    return paths;
  }

  /// Returns the first existing SSH config file from the candidate paths.
  static (File?, bool) configExists([String? configPath]) {
    if (configPath != null) {
      final homePath = _homePath;
      if (homePath == null) {
        Loggers.app.warning(
          'Cannot determine home directory for SSH config parsing.',
        );
        return (null, false);
      }
      final expandedPath = configPath.replaceFirst('~', homePath);
      final file = File(expandedPath);
      return (file, file.existsSync());
    }

    for (final path in _possibleConfigPaths) {
      final file = File(path);
      if (file.existsSync()) return (file, true);
    }

    return (null, false);
  }

  /// Async variant of [configExists] that avoids blocking the UI thread.
  static Future<(File?, bool)> configExistsAsync([String? configPath]) async {
    if (configPath != null) {
      final homePath = _homePath;
      if (homePath == null) {
        Loggers.app.warning(
          'Cannot determine home directory for SSH config parsing.',
        );
        return (null, false);
      }
      final expandedPath = configPath.replaceFirst('~', homePath);
      final file = File(expandedPath);
      return (file, await file.exists());
    }
    for (final path in _possibleConfigPaths) {
      final file = File(path);
      if (await file.exists()) return (file, true);
    }
    return (null, false);
  }
}
