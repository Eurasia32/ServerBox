import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:server_box/core/extension/context/locale.dart';
import 'package:server_box/data/model/terminal/virtual_key.dart';
import 'package:server_box/data/store/stores.dart';
import 'package:server_box/generated/l10n/l10n.dart';
import 'package:server_box/generated/l10n/l10n_en.dart';
import 'package:server_box/view/page/ssh/page/virt_key_intro.dart';

import '../../helpers/test_db.dart';

void main() {
  setUp(openTestDb);
  tearDown(closeTestDb);

  Future<List<String>> take(WidgetTester tester, List<VirtualKey> keys) async {
    late BuildContext context;
    await tester.pumpWidget(
      MaterialApp(
        localizationsDelegates: appLocalizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        home: Builder(
          builder: (c) {
            context = c;
            return const SizedBox.shrink();
          },
        ),
      ),
    );
    return [for (final e in VirtKeyIntroStep.take(context, keys)) e.body];
  }

  final lock = AppLocalizationsEn().virtKeyIntroModifiersTip;

  testWidgets('a new install is told everything, once', (tester) async {
    final told = await take(tester, VirtualKey.values);
    expect(told.length, greaterThan(1));
    expect(told, contains(lock));
    expect(await take(tester, VirtualKey.values), isEmpty);
  });

  testWidgets('one that has been through it is told of the lock, once', (
    tester,
  ) async {
    Stores.setting.virtualKeyIntroShown.put(true);
    expect(await take(tester, VirtualKey.values), [lock]);
    expect(await take(tester, VirtualKey.values), isEmpty);
  });

  testWidgets('where a tap already stays on, the lock is not told of', (
    tester,
  ) async {
    Stores.setting.sshVirtualKeyAutoOff.put(false);
    final told = await take(tester, VirtualKey.values);
    expect(told, isNotEmpty);
    expect(told, isNot(contains(lock)));
    expect(await take(tester, VirtualKey.values), isEmpty);
    // Until it does not.
    Stores.setting.sshVirtualKeyAutoOff.put(true);
    expect(await take(tester, VirtualKey.values), [lock]);
  });

  testWidgets('a bar without modifiers leaves it for one that has them', (
    tester,
  ) async {
    Stores.setting.virtualKeyIntroShown.put(true);
    expect(await take(tester, [VirtualKey.esc, VirtualKey.up]), isEmpty);
    expect(await take(tester, [VirtualKey.ctrl]), [lock]);
  });
}
