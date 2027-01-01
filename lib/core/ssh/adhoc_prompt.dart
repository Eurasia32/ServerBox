import 'package:flutter/widgets.dart';

/// How to authenticate to a host the Agent wants to reach.
///
/// Exactly one of the two: a password typed for this connection only, or one
/// of the private keys already in the app.
@immutable
class AdHocSshCredential {
  const AdHocSshCredential.password(String this.password) : keyId = null;

  const AdHocSshCredential.privateKey(String this.keyId) : password = null;

  final String? password;
  final String? keyId;
}

/// What the user decided to save an ad-hoc host as.
@immutable
class AdHocServerSaveResult {
  const AdHocServerSaveResult({
    required this.name,
    this.monitorAddr,
    this.monitorPwd,
  });

  final String name;

  /// Where this server's `monitor` agent answers, when it has one.
  final String? monitorAddr;
  final String? monitorPwd;
}

typedef AdHocSshCredentialPromptCallback =
    Future<AdHocSshCredential?> Function({
      required String user,
      required String host,
      required int port,
      BuildContext? context,
    });

typedef AdHocSshSaveServerPromptCallback =
    Future<AdHocServerSaveResult?> Function({
      required String suggestedName,
      String? suggestedMonitorAddr,
      BuildContext? context,
    });

/// How ad-hoc SSH credential and save-server prompts reach the user: installed
/// at launch by `installAdHocSshSheet`. Both fail closed (returning null) until
/// installed.
abstract final class AdHocSshSheet {
  static AdHocSshCredentialPromptCallback showCredential =
      ({required user, required host, required port, context}) =>
          Future.value(null);

  static AdHocSshSaveServerPromptCallback showSaveServer =
      ({required suggestedName, suggestedMonitorAddr, context}) =>
          Future.value(null);
}

/// Asks the user how to authenticate to a host the Agent wants to connect to.
///
/// A dialog rather than a tool argument, and this is the whole point of it:
/// `AgentCommand.arguments` is written into the conversation verbatim and
/// persisted with it, so a password passed that way would sit in the
/// transcript for as long as the conversation does — and go back to the model
/// on every following turn. What the model gets instead is an opaque session
/// id.
///
/// Returns null when the user declines, which the caller must treat as "do not
/// connect" rather than "connect without a credential".
Future<AdHocSshCredential?> promptAdHocSshCredential({
  required String user,
  required String host,
  required int port,
  BuildContext? context,
}) => AdHocSshSheet.showCredential(
  user: user,
  host: host,
  port: port,
  context: context,
);

/// Asks whether to keep an ad-hoc host as a server, and under what name.
///
/// This dialog is the review step for saving, which is why `add_server` does
/// not also raise a confirmation: what would be confirmed is exactly what is
/// being filled in here, and it can be cancelled from here.
///
/// The monitor agent's credentials are collected here for the same reason the
/// SSH password is: the alternative is the Agent reading them off the machine
/// with a shell command, whose output goes into the conversation.
Future<AdHocServerSaveResult?> promptSaveAdHocServer({
  required String suggestedName,
  String? suggestedMonitorAddr,
  BuildContext? context,
}) => AdHocSshSheet.showSaveServer(
  suggestedName: suggestedName,
  suggestedMonitorAddr: suggestedMonitorAddr,
  context: context,
);
