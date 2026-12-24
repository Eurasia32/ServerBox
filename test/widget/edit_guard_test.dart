/// The editors beside a list: what is typed in one is asked about before another
/// record, or another page, takes its place.
library;

import 'dart:async';

import 'package:fl_lib/fl_lib.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:server_box/core/extension/context/locale.dart' as app_locale;
import 'package:server_box/data/model/bmc/bmc_credential.dart';
import 'package:server_box/data/model/route/credential.dart';
import 'package:server_box/data/model/route/node.dart';
import 'package:server_box/data/model/server/private_key_info.dart';
import 'package:server_box/data/model/server/tailscale_account.dart';
import 'package:server_box/data/store/stores.dart';
import 'package:server_box/generated/l10n/l10n.dart';
import 'package:server_box/view/page/bmc/credential/list.dart';
import 'package:server_box/view/page/private_key/list.dart';
import 'package:server_box/view/page/route/credentials_page.dart';
import 'package:server_box/view/page/route/nodes_page.dart';
import 'package:server_box/view/page/tailscale/list.dart';

import '../helpers/rust_lib_helper.dart';
import '../helpers/test_db.dart';

void main() {
  setUpAll(initRustLibForTest);
  setUp(openTestDb);
  tearDown(closeTestDb);

  Future<void> frames(WidgetTester tester) async {
    for (var i = 0; i < 12; i++) {
      await tester.pump(const Duration(milliseconds: 50));
    }
  }

  /// [page] pushed over a page saying `below`, wide enough for its pane.
  Future<NavigatorState> open(WidgetTester tester, Widget page) async {
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(1200, 900);
    addTearDown(tester.view.reset);
    final navigator = GlobalKey<NavigatorState>();
    await tester.pumpWidget(
      ProviderScope(
        child: MaterialApp(
          navigatorKey: navigator,
          localizationsDelegates: app_locale.appLocalizationsDelegates,
          supportedLocales: AppLocalizations.supportedLocales,
          home: Builder(
            builder: (context) {
              app_locale.l10n = AppLocalizations.of(context)!;
              context.setLibL10n();
              return const Scaffold(body: Text('below'));
            },
          ),
        ),
      ),
    );
    unawaited(navigator.currentState!.push(AppPageRoute<void>(builder: (_) => Scaffold(body: page))));
    await frames(tester);
    addTearDown(() => tester.pumpWidget(const SizedBox.shrink()));
    return navigator.currentState!;
  }

  final asks = find.text;
  Finder field(String text) => find.widgetWithText(TextField, text);

  Future<void> answer(WidgetTester tester, String text) async {
    expect(asks(app_locale.l10n.discardUnsaved), findsOneWidget);
    await tester.tap(find.text(text));
    await frames(tester);
    expect(asks(app_locale.l10n.discardUnsaved), findsNothing);
  }

  final pages = <String, (Widget, void Function(), List<String>)>{
    'private keys': (
      const PrivateKeysListPage(),
      () {
        for (final name in ['alpha', 'beta']) {
          Stores.key.put(PrivateKeyInfo(id: name, name: name, key: 'k-$name'));
        }
      },
      ['alpha', 'beta'],
    ),
    'BMC accounts': (
      const BmcCredentialsListPage(),
      () {
        for (final name in ['alpha', 'beta']) {
          Stores.bmcCredential.put(BmcCredential(id: name, name: name, user: 'u-$name', pwd: 'p'));
        }
      },
      ['alpha', 'beta'],
    ),
    'Tailscale accounts': (
      const TailscaleAccountsListPage(),
      () {
        for (final name in ['alpha', 'beta']) {
          Stores.tailscaleAccount.put(TailscaleAccount(id: name, name: name));
        }
      },
      ['alpha', 'beta'],
    ),
    'shared credentials': (
      const SharedCredentialsPage(),
      () {
        for (final name in ['alpha', 'beta']) {
          Stores.credential.put(SshCredential(id: name, name: name, user: 'u-$name'));
        }
      },
      ['alpha', 'beta'],
    ),
    'shared nodes': (
      const SharedNodesPage(),
      () {
        for (final name in ['alpha', 'beta']) {
          Stores.node.put(CommandNode(id: name, name: name, command: 'run $name'));
        }
      },
      ['alpha', 'beta'],
    ),
  };

  for (final MapEntry(key: what, value: (page, seed, names)) in pages.entries) {
    testWidgets('$what: an edit is asked about before it goes', (tester) async {
      seed();
      final navigator = await open(tester, page);
      final [first, second] = names;
      await tester.tap(find.text(first).first);
      await frames(tester);
      expect(field(first), findsOneWidget);

      // Nothing typed: nothing asked.
      await tester.tap(find.text(second).first);
      await frames(tester);
      expect(asks(app_locale.l10n.discardUnsaved), findsNothing);
      expect(field(second), findsOneWidget);

      await tester.enterText(field(second), 'renamed');
      await tester.pump();
      await tester.tap(find.text(first).first);
      await frames(tester);
      await answer(tester, libL10n.cancel);
      expect(field('renamed'), findsOneWidget);

      // Nor does the page go with it.
      unawaited(navigator.maybePop());
      await frames(tester);
      await answer(tester, libL10n.cancel);
      expect(field('renamed'), findsOneWidget);

      await tester.tap(find.text(first).first);
      await frames(tester);
      await answer(tester, libL10n.ok);
      expect(field(first), findsOneWidget);
      unawaited(navigator.maybePop());
      await frames(tester);
      expect(find.text('below'), findsOneWidget);
      expect(tester.takeException(), isNull);
    });
  }

  testWidgets('picking the kind of a new one is no edit', (tester) async {
    pages['shared credentials']!.$2();
    await open(tester, const SharedCredentialsPage());
    await tester.tap(find.byTooltip(libL10n.add).first);
    await frames(tester);
    await tester.tap(find.text(credentialKindLabel(CredentialKind.proxy)).last);
    await frames(tester);
    await tester.tap(find.text(credentialKindLabel(CredentialKind.ssh)).last);
    await frames(tester);
    await tester.tap(find.text('alpha').first);
    await frames(tester);
    expect(asks(app_locale.l10n.discardUnsaved), findsNothing);
    expect(field('alpha'), findsOneWidget);
  });
}
