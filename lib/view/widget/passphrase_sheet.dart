import 'package:fl_lib/fl_lib.dart';
import 'package:material_ui/material_ui.dart';
import 'package:server_box/core/app_navigator.dart';
import 'package:server_box/core/extension/context/locale.dart';
import 'package:server_box/core/ssh/key_unlock.dart';
import 'package:server_box/core/transport/dial_cancel.dart';

/// Installs the encrypted private key passphrase sheet behind
/// [PassphraseSheet.show]. Once, at launch.
void installPassphraseSheet() => PassphraseSheet.show = _showPassphraseSheet;

Future<String?> _showPassphraseSheet({
  required String keyName,
  required bool retry,
  required DialCancel withdrawn,
}) async {
  final context = AppNavigator.context;
  if (context == null || !context.mounted) {
    throw PrivateKeyUnlock.lockedError(keyName);
  }

  final controller = TextEditingController();
  void Function()? disposeWithdrawn;
  // Disposed with the field, not when the dialog answers. See [DisposeWith].
  try {
    return await context.showSheet<String>(
      title: libL10n.authRequired,
      onShown: (close) => disposeWithdrawn = withdrawn.listen(close),
      childBuilder: (dialogContext) => DisposeWith(
        notifiers: [controller],
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(dialogContext.l10n.sshKeyUnlockTip(keyName)),
            if (retry) ...[
              const SizedBox(height: 8),
              Text(
                dialogContext.l10n.sshKeyPassphraseWrong,
                style: TextStyle(
                  color: Theme.of(dialogContext).colorScheme.error,
                ),
              ),
            ],
            const SizedBox(height: 12),
            Input(
              controller: controller,
              autoFocus: true,
              obscureText: true,
              label: libL10n.pwd,
              icon: Icons.password,
              suggestion: false,
              onSubmitted: (_) => dialogContext.popSheet(controller.text),
            ),
          ],
        ),
      ),
      actionsBuilder: (dialogContext) => [
        Btn.cancel(onTap: () => dialogContext.popSheet()),
        Btn.ok(onTap: () => dialogContext.popSheet(controller.text)),
      ],
    );
  } finally {
    disposeWithdrawn?.call();
  }
}
