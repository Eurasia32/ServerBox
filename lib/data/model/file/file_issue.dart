/// What a failed file operation actually means.
///
/// The same four answers arrive as `PathNotFoundException` from `dart:io`, as
/// `SftpStatusError` from a server, and as an HTTP status from a monitor agent.
/// A page that wants to say "this folder is gone" should not have to know which
/// of those it is looking at. Read off the error's type where it has one; only
/// what a shell printed (SCP's commands, sudo) is read by its words.
enum FileIssue {
  /// Nothing there — deleted, renamed, or never existed.
  notFound,

  /// This user is not allowed to. The one that has a way past it, where the
  /// backend has a shell behind it.
  denied,

  /// The far side stopped answering.
  timeout,

  unknown,
}

/// The SFTP subsystem would not open on a connection that is otherwise up.
///
/// [toString] is the original's, so the detail shown on screen is unchanged;
/// `classifyFileError` reads its [cause].
final class SftpUnavailable implements Exception {
  const SftpUnavailable(this.cause);

  final Object cause;

  @override
  String toString() => '$cause';
}
