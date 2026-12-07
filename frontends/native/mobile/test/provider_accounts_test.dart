import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/grabber_sheet.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/settings/phone_settings_dropdown.dart';
import 'package:kanto/src/settings/provider_accounts_page.dart';
import 'package:kanto/src/settings/settings_widgets.dart';

import 'support/banner.dart';
import 'support/fake_bridge.dart';

api.ProviderAccountRow accountRow({
  String label = 'Work key',
  String accountId = 'acct-1',
  bool enabled = true,
  int? revision = 4,
  bool canChange = true,
  String? pending,
  String? statusLine,
}) => api.ProviderAccountRow(
  providerId: 'openai',
  providerLabel: 'OpenAI',
  accountId: accountId,
  label: label,
  statusLine: statusLine ?? 'OpenAI · ${enabled ? 'Ready' : 'Disabled'}',
  enabled: enabled,
  revision: revision,
  canChange: canChange,
  pauseLabel: enabled ? 'Pause' : 'Resume',
  pending: pending,
);

/// The text field under a label-above field.
Finder fieldOf(String label) => find.descendant(
  of: find.widgetWithText(PhoneField, label),
  matching: find.byType(TextField),
);

/// Opens an account's page and chooses Remove connection from its menu.
Future<void> removeFromMenu(WidgetTester tester, String label) async {
  await tester.tap(find.text(label));
  await tester.pumpAndSettle();
  await tester.tap(find.byTooltip('More actions'));
  await tester.pumpAndSettle();
  await tester.tap(find.text('Remove connection'));
  await tester.pumpAndSettle();
}

Future<void> pumpAccounts(WidgetTester tester, FakeBridge bridge) async {
  await tester.pumpWidget(
    MaterialApp(
      home: ProviderAccountsPage(bridge: bridge, machineId: 'machine-a'),
    ),
  );
  await tester.pumpAndSettle();
}

class _RemoveBridge extends FakeBridge {
  @override
  Future<void> deleteProviderAccount({
    required String machineId,
    required String providerId,
    required String accountId,
  }) async {
    await super.deleteProviderAccount(
      machineId: machineId,
      providerId: providerId,
      accountId: accountId,
    );
    accountsPageValue = api.AccountsPage(
      accounts: [
        for (final account in accountsPageValue!.accounts)
          if (account.providerId != providerId || account.accountId != accountId)
            account,
      ],
    );
  }
}

class _ReadBridge extends FakeBridge {
  int accountReads = 0;
  int catalogReads = 0;

  @override
  Future<api.AccountsPage> providerAccountsPage(String machineId) async {
    if (++accountReads == 1) throw StateError('private accounts marker');
    return super.providerAccountsPage(machineId);
  }

  @override
  Future<List<api.ProviderChoice>> apiKeyProviders() async {
    if (++catalogReads == 1) throw StateError('private catalog marker');
    return super.apiKeyProviders();
  }
}

void main() {
  testWidgets('account and catalog reads recover quietly', (tester) async {
    final bridge = _ReadBridge()
      ..accountsPageValue = api.AccountsPage(accounts: [accountRow()])
      ..apiKeyProvidersValue = [
        api.ProviderChoice(id: 'openai', label: 'OpenAI', method: 'api_key'),
      ];
    await pumpAccounts(tester, bridge);
    expect(find.textContaining('private'), findsNothing);
    await tester.pump(const Duration(seconds: 1));
    expect(find.text('Work key'), findsOneWidget);

    await tester.tap(find.text('Add provider'));
    await tester.pumpAndSettle();
    expect(find.textContaining('private'), findsNothing);
    await tester.pump(const Duration(seconds: 1));
    expect(
      find.widgetWithText(PhoneSettingsDropdown<String>, 'OpenAI'),
      findsOneWidget,
    );
    expect(bridge.accountReads, 2);
    expect(bridge.catalogReads, 2);
  });

  testWidgets('shows the provider label and enabled state', (tester) async {
    final bridge = FakeBridge()
      ..accountsPageValue = api.AccountsPage(accounts: [accountRow()]);
    await pumpAccounts(tester, bridge);

    expect(find.text('Work key'), findsOneWidget);
    expect(find.text('OpenAI'), findsOneWidget);
    expect(find.text('OpenAI · Ready'), findsNothing);
    expect(tester.widget<Switch>(find.byType(Switch)).value, isTrue);
    // A short list has no search, and no remove button on the row.
    expect(find.text('Search accounts'), findsNothing);
    expect(find.byTooltip('Remove Work key'), findsNothing);
    expect(find.text('Add provider'), findsOneWidget);

    await tester.tap(find.text('Work key'));
    await tester.pumpAndSettle();
    expect(find.text('Connection'), findsOneWidget);
    expect(find.text('Signed in'), findsOneWidget);
  });

  testWidgets('pausing sends the change with the revision the page read', (
    tester,
  ) async {
    final bridge = FakeBridge()
      ..accountsPageValue = api.AccountsPage(accounts: [accountRow()]);
    await pumpAccounts(tester, bridge);

    await tester.tap(find.byType(Switch));
    await tester.pumpAndSettle();

    final change = bridge.accountChanges.single;
    expect(change.enabled, isFalse);
    expect(change.revision, 4);
    expect(change.label, 'Work key');
  });

  testWidgets('a pending change blocks actions without showing diagnostics', (
    tester,
  ) async {
    final bridge = FakeBridge()
      ..accountsPageValue = api.AccountsPage(
        accounts: [
          accountRow(
            canChange: false,
            pending: 'private pending marker',
            statusLine: 'private status marker',
          ),
        ],
      );
    await pumpAccounts(tester, bridge);

    expect(find.textContaining('private'), findsNothing);
    expect(find.text('OpenAI'), findsOneWidget);
    final control = tester.widget<Switch>(find.byType(Switch));
    expect(control.onChanged, isNull);
  });

  testWidgets('search narrows a long list of accounts', (tester) async {
    final bridge = FakeBridge()
      ..accountsPageValue = api.AccountsPage(
        accounts: [
          accountRow(),
          accountRow(label: 'Team key', accountId: 'acct-2'),
          for (var i = 3; i <= 9; i++)
            accountRow(label: 'Key $i', accountId: 'acct-$i'),
        ],
      );
    await pumpAccounts(tester, bridge);

    await tester.enterText(find.byType(TextField).first, 'Team');
    await tester.pumpAndSettle();

    expect(find.text('Team key'), findsOneWidget);
    expect(find.text('Work key'), findsNothing);
  });

  testWidgets(
    'a rejected connection keeps the label and key for a manual retry',
    (tester) async {
      final bridge = FakeBridge()
        ..apiKeyProvidersValue = [
          api.ProviderChoice(id: 'openai', label: 'OpenAI', method: 'api_key'),
        ];
      await pumpAccounts(tester, bridge);

      await tester.tap(find.text('Add provider'));
      await tester.pumpAndSettle();
      expect(find.text('Add connection'), findsOneWidget);
      final label = fieldOf('Name');
      final key = fieldOf('API key');
      await tester.enterText(label, 'Work connection');
      await tester.enterText(key, 'sk-test');
      await tester.pumpAndSettle();
      bridge.accountActionError = 'private save marker';
      await tester.tap(find.text('Connect'));
      await tester.pumpAndSettle();

      expect(find.text("Couldn't sign in."), findsOneWidget);
      expect(find.textContaining('private save marker'), findsNothing);
      expect(
        tester.widget<TextField>(label).controller!.text,
        'Work connection',
      );
      expect(tester.widget<TextField>(key).controller!.text, 'sk-test');
      expect(bridge.connections, isEmpty);

      bridge.accountActionError = null;
      await tester.tap(find.text('Connect'));
      await tester.pumpAndSettle();

      final connection = bridge.connections.single;
      expect(connection.providerId, 'openai');
      expect(connection.label, 'Work connection');
      expect(connection.credential, 'sk-test');
    },
  );

  testWidgets('switching providers never transfers a masked credential', (
    tester,
  ) async {
    final bridge = FakeBridge()
      ..apiKeyProvidersValue = [
        api.ProviderChoice(id: 'openai', label: 'OpenAI', method: 'api_key'),
        api.ProviderChoice(id: 'claude', label: 'Claude', method: 'api_key'),
      ];
    await pumpAccounts(tester, bridge);
    await tester.tap(find.text('Add provider'));
    await tester.pumpAndSettle();
    final credential = fieldOf('API key');
    await tester.enterText(fieldOf('Name'), 'Main');
    await tester.enterText(credential, 'openai-secret');
    await tester.pump();
    await tester.tap(
      find.widgetWithText(PhoneSettingsDropdown<String>, 'OpenAI'),
    );
    await tester.pumpAndSettle();
    await tester.tap(find.text('Claude').last);
    await tester.pumpAndSettle();
    expect(tester.widget<TextField>(credential).controller!.text, isEmpty);
    expect(
      tester
          .widget<PhoneSheetAction>(
            find.widgetWithText(PhoneSheetAction, 'Connect'),
          )
          .onPressed,
      isNull,
    );
    expect(bridge.connections, isEmpty);
    await tester.enterText(credential, 'anthropic-secret');
    await tester.pumpAndSettle();
    await tester.tap(find.text('Connect'));
    await tester.pumpAndSettle();
    expect(bridge.connections.single.providerId, 'claude');
    expect(bridge.connections.single.credential, 'anthropic-secret');
  });

  testWidgets('removing an account asks first and then removes it', (
    tester,
  ) async {
    final bridge = _RemoveBridge()
      ..accountsPageValue = api.AccountsPage(accounts: [accountRow()]);
    await pumpAccounts(tester, bridge);

    await removeFromMenu(tester, 'Work key');
    expect(find.text('Remove Work key?'), findsOneWidget);
    expect(bridge.removals, isEmpty);
    // A tap outside keeps it.
    await tester.tapAt(const Offset(10, 10));
    await tester.pumpAndSettle();
    expect(bridge.removals, isEmpty);
    expect(find.text('Work key'), findsOneWidget);

    await removeFromMenu(tester, 'Work key');
    expect(bridge.removals, isEmpty);
    await tester.tap(find.widgetWithText(PhoneSheetAction, 'Remove'));
    await tester.pumpAndSettle();

    expect(bridge.removals.single, (
      machineId: 'machine-a',
      providerId: 'openai',
      accountId: 'acct-1',
    ));
    expect(find.text('Work key'), findsNothing);
  });

  testWidgets(
    'rejected toggle and removal keep the account and show one toast',
    (tester) async {
      final bridge = FakeBridge()
        ..accountsPageValue = api.AccountsPage(accounts: [accountRow()])
        ..accountActionError = 'Change not confirmed';
      await pumpAccounts(tester, bridge);

      await tester.tap(find.byType(Switch));
      await tester.pumpAndSettle();

      final toast = find.text("Couldn't save.");
      expect(toast, findsOneWidget);
      expect(tester.widget<Switch>(find.byType(Switch)).value, isTrue);
      await dismissBanner(tester);
      await removeFromMenu(tester, 'Work key');
      expect(toast, findsNothing);
      await tester.tap(find.widgetWithText(PhoneSheetAction, 'Remove'));
      await tester.pumpAndSettle();
      expect(toast, findsNothing);
      expect(
        find.text("Couldn't remove the account."),
        findsOneWidget,
      );
      expect(find.text('Work key'), findsOneWidget);
      expect(find.textContaining('Change not confirmed'), findsNothing);
      expect(bridge.accountChanges, isEmpty);
      expect(bridge.removals, isEmpty);
    },
  );
}
