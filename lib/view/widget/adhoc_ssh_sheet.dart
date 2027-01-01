import 'package:fl_lib/fl_lib.dart';
import 'package:material_ui/material_ui.dart';
import 'package:server_box/core/app_navigator.dart';
import 'package:server_box/core/extension/context/locale.dart';
import 'package:server_box/core/ssh/adhoc_prompt.dart';
import 'package:server_box/data/store/stores.dart';

/// Installs the ad-hoc SSH credential and save-server sheets behind
/// [AdHocSshSheet]. Once, at launch.
void installAdHocSshSheet() {
  AdHocSshSheet.showCredential = _showAdHocSshCredentialSheet;
  AdHocSshSheet.showSaveServer = _showSaveAdHocServerSheet;
}

Future<AdHocSshCredential?> _showAdHocSshCredentialSheet({
  required String user,
  required String host,
  required int port,
  BuildContext? context,
}) async {
  final ctx = context?.mounted == true ? context : AppNavigator.context;
  if (ctx == null) {
    Loggers.app.warning(
      'Ad-hoc SSH credential prompt skipped: navigator context unavailable.',
    );
    return null;
  }

  final keys = Stores.key.fetch();
  final controller = TextEditingController();
  // The stored key in use, or null for the password. Not offered at all when
  // there are no keys, so the common case stays one field.
  final selectedKeyId = ValueNotifier<String?>(null);

  // Disposed with the field, not when the dialog answers. See [DisposeWith].
  return await ctx.showSheet<AdHocSshCredential>(
    title: ctx.l10n.agentSshConnectTitle,
    dismissible: false,
    child: DisposeWith(
      notifiers: [controller, selectedKeyId],
      child: selectedKeyId.listenVal(
        (keyId) => Builder(
          builder: (context) => Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(ctx.l10n.agentSshConnectTip),
              const SizedBox(height: 12),
              SelectableText(
                '$user@$host:$port',
                style: const TextStyle(fontFamily: 'monospace'),
              ),
              const SizedBox(height: 12),
              if (keys.isNotEmpty)
                InputDropdown<String?>(
                  value: keyId,
                  label: ctx.l10n.agentAuthMethod,
                  items: [null, for (final key in keys) key.id],
                  itemText: (id) => id == null
                      ? libL10n.pwd
                      : keys.firstWhere((key) => key.id == id).name,
                  onChanged: (value) {
                    if (!context.mounted) return;
                    selectedKeyId.value = value;
                  },
                ),
              if (keyId == null)
                Input(
                  controller: controller,
                  autoFocus: true,
                  obscureText: true,
                  label: libL10n.pwd,
                  onSubmitted: (value) =>
                      context.popSheet(AdHocSshCredential.password(value)),
                ),
            ],
          ),
        ),
      ),
    ),
    actionsBuilder: (dialogContext) => [
      Btn.cancel(),
      Btn.text(
        text: libL10n.ok,
        onTap: () {
          final keyId = selectedKeyId.value;
          dialogContext.popSheet(
            keyId == null
                ? AdHocSshCredential.password(controller.text)
                : AdHocSshCredential.privateKey(keyId),
          );
        },
      ),
    ],
  );
}

Future<AdHocServerSaveResult?> _showSaveAdHocServerSheet({
  required String suggestedName,
  String? suggestedMonitorAddr,
  BuildContext? context,
}) async {
  final ctx = context?.mounted == true ? context : AppNavigator.context;
  if (ctx == null) {
    Loggers.app.warning(
      'Save-server prompt skipped: navigator context unavailable.',
    );
    return null;
  }

  final name = TextEditingController(text: suggestedName);
  final addr = TextEditingController(text: suggestedMonitorAddr ?? '');
  final pwd = TextEditingController();
  String? trimmed(TextEditingController c) {
    final value = c.text.trim();
    return value.isEmpty ? null : value;
  }

  return await ctx.showSheet<AdHocServerSaveResult>(
    title: ctx.l10n.agentSaveServerTitle,
    dismissible: false,
    // All three disposed by the tree rather than after the `await`. The
    // name field is autofocused, which is the case that reliably still
    // has an animation running when the route is popped.
    child: DisposeWith(
      notifiers: [name, addr, pwd],
      child: SingleChildScrollView(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(ctx.l10n.agentSaveServerTip),
            const SizedBox(height: 12),
            Input(
              controller: name,
              autoFocus: true,
              label: libL10n.name,
            ),
            const SizedBox(height: 16),
            Text(
              ctx.l10n.agentMonitorOptional,
              style: TextStyle(color: ctx.theme.colorScheme.onSurfaceVariant),
            ),
            const SizedBox(height: 4),
            Input(
              controller: addr,
              type: TextInputType.url,
              label: libL10n.addr,
              hint: 'http://127.0.0.1:3770',
            ),
            Input(
              controller: pwd,
              obscureText: true,
              label: libL10n.pwd,
            ),
          ],
        ),
      ),
    ),
    actionsBuilder: (dialogContext) => [
      Btn.cancel(),
      Btn.text(
        text: libL10n.save,
        onTap: () {
          final value = name.text.trim();
          if (value.isEmpty) return;
          dialogContext.popSheet(
            AdHocServerSaveResult(
              name: value,
              monitorAddr: trimmed(addr),
              monitorPwd: trimmed(pwd),
            ),
          );
        },
      ),
    ],
  );
}
