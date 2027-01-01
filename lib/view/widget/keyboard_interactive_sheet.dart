import 'package:dartssh2/dartssh2.dart';
import 'package:fl_lib/fl_lib.dart';
import 'package:material_ui/material_ui.dart';
import 'package:server_box/core/app_navigator.dart';
import 'package:server_box/core/extension/context/locale.dart';
import 'package:server_box/core/ssh/auth.dart';
import 'package:server_box/core/utils/app_foreground.dart';
import 'package:server_box/data/model/server/server_private_info.dart';

/// Installs the SSH keyboard-interactive prompt sheet behind
/// [KeyboardInteractiveSheet.show]. Once, at launch.
void installKeyboardInteractiveSheet() =>
    KeyboardInteractiveSheet.show = _showKeyboardInteractiveSheet;

Future<List<String>?> _showKeyboardInteractiveSheet(
  Spi spi,
  SSHUserInfoRequest request, {
  BuildContext? preferredContext,
  required ValueChanged<VoidCallback> onDismissReady,
  required VoidCallback onCancel,
}) async {
  // Never open a dialog once the engine is detaching. On a desktop also with
  // the window hidden: it is found there afterwards.
  if (WidgetsBinding.instance.lifecycleState == AppLifecycleState.detached) {
    return null;
  }
  if (!isDesktop && !isAppForeground()) return null;

  final context = preferredContext?.mounted == true
      ? preferredContext
      : AppNavigator.context;
  if (context == null || !context.mounted) return null;

  final fieldsKey = GlobalKey<_KeyboardInteractiveFieldsState>();
  final requestName = KeyboardInteractiveAuth.sanitizePromptText(request.name);
  final instruction = KeyboardInteractiveAuth.sanitizePromptText(
    request.instruction,
  );
  final title = requestName.isNotEmpty ? requestName : libL10n.authRequired;

  return await context.showSheet<List<String>>(
    title: title,
    titleMaxLines: 2,
    dismissible: false,
    // Its own handle: a prompt raised over this one shares its route, and a
    // pop would take that one and leave this up.
    onShown: onDismissReady,
    childBuilder: (dialogContext) => _KeyboardInteractiveFields(
      key: fieldsKey,
      spi: spi,
      instruction: instruction,
      prompts: request.prompts,
      onSubmit: () =>
          dialogContext.popSheet(fieldsKey.currentState?.responses),
    ),
    actionsBuilder: (dialogContext) => [
      Btn.cancel(
        onTap: () {
          onCancel();
          dialogContext.popSheet();
        },
      ),
      Btn.ok(
        onTap: () => dialogContext.popSheet(fieldsKey.currentState?.responses),
      ),
    ],
  );
}

String _promptLabel(SSHUserInfoPrompt prompt, int index) {
  if (KeyboardInteractiveAuth.isOtpPrompt(prompt)) {
    return l10n.sshVerificationCode;
  }
  if (KeyboardInteractiveAuth.isAccountPasswordPrompt(prompt)) {
    return libL10n.pwd;
  }

  final label = KeyboardInteractiveAuth.sanitizePromptText(prompt.promptText);
  if (label.isNotEmpty) return label;
  return '${libL10n.authRequired} ${index + 1}';
}

String? _promptHint(SSHUserInfoPrompt prompt) {
  if (!KeyboardInteractiveAuth.isOtpPrompt(prompt) &&
      !KeyboardInteractiveAuth.isAccountPasswordPrompt(prompt)) {
    return null;
  }
  final hint = KeyboardInteractiveAuth.sanitizePromptText(prompt.promptText);
  return hint.isEmpty ? null : hint;
}

class _KeyboardInteractiveFields extends StatefulWidget {
  final Spi spi;
  final String instruction;
  final List<SSHUserInfoPrompt> prompts;
  final VoidCallback onSubmit;

  const _KeyboardInteractiveFields({
    super.key,
    required this.spi,
    required this.instruction,
    required this.prompts,
    required this.onSubmit,
  });

  @override
  State<_KeyboardInteractiveFields> createState() =>
      _KeyboardInteractiveFieldsState();
}

class _KeyboardInteractiveFieldsState
    extends State<_KeyboardInteractiveFields> {
  late final List<TextEditingController> _controllers = [
    for (var i = 0; i < widget.prompts.length; i++) TextEditingController(),
  ];

  List<String> get responses => [
    for (final controller in _controllers) controller.text,
  ];

  @override
  void dispose() {
    for (final controller in _controllers) {
      controller.dispose();
    }
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return SingleChildScrollView(
      child: ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 480),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text('${libL10n.server}: ${widget.spi.name}'),
            if (widget.instruction.isNotEmpty) ...[
              const SizedBox(height: 12),
              SelectableText(widget.instruction),
            ],
            const SizedBox(height: 12),
            for (var i = 0; i < widget.prompts.length; i++) ...[
              Input(
                key: ValueKey('ssh-keyboard-interactive-$i'),
                controller: _controllers[i],
                label: _promptLabel(widget.prompts[i], i),
                hint: _promptHint(widget.prompts[i]),
                autoFocus: i == 0,
                obscureText: !widget.prompts[i].echo,
                type: widget.prompts[i].echo
                    ? TextInputType.text
                    : TextInputType.visiblePassword,
                action: i == widget.prompts.length - 1
                    ? TextInputAction.done
                    : TextInputAction.next,
                suggestion: false,
                onSubmitted: i == widget.prompts.length - 1
                    ? (_) => widget.onSubmit()
                    : null,
              ),
              if (i != widget.prompts.length - 1) const SizedBox(height: 8),
            ],
          ],
        ),
      ),
    );
  }
}
