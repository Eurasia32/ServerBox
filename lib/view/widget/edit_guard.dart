import 'dart:async';

import 'package:fl_lib/fl_lib.dart';
import 'package:flutter/widgets.dart';
import 'package:server_box/core/extension/context/locale.dart';

/// An editor's unsaved edits, asked about before they go: with the page it is
/// on, or with another record opened in its place ([mayReplace]).
class EditGuard extends StatelessWidget {
  const EditGuard({
    super.key,
    required this.listenable,
    required this.isDirty,
    required this.child,
  });

  /// What changes with a keystroke. The rest is seen when the editor builds.
  final Listenable listenable;
  final bool Function() isDirty;
  final Widget child;

  @override
  Widget build(BuildContext context) => ListenBuilder(
    listenable: listenable,
    builder: () => PopGuard(
      enabled: isDirty(),
      confirm: () => _confirm(context),
      child: child,
    ),
  );

  /// Whether the editor under [context], in a pane beside its list, may give way
  /// to another: it has nothing unsaved, or the user lets go of it.
  static Future<bool> mayReplace(BuildContext? context) async {
    final guard = _of(context);
    if (guard == null || !guard.widget.isDirty()) return true;
    return _confirm(guard.context);
  }

  static bool _confirming = false;

  static ({EditGuard widget, BuildContext context})? _of(BuildContext? within) {
    if (within == null) return null;
    ({EditGuard widget, BuildContext context})? found;
    void visit(Element element) {
      if (found != null) return;
      if (element.widget case final EditGuard guard) {
        found = (widget: guard, context: element);
      } else {
        element.visitChildElements(visit);
      }
    }

    if (within is Element) {
      visit(within);
    } else {
      within.visitChildElements(visit);
    }
    return found;
  }

  static Future<bool> _confirm(BuildContext context) async {
    if (_confirming) return false;
    _confirming = true;
    try {
      return await context.showSheet<bool>(
            title: libL10n.attention,
            child: Text(l10n.discardUnsaved),
            actions: Btnx.cancelRedOk,
          ) ==
          true;
    } finally {
      _confirming = false;
    }
  }
}
