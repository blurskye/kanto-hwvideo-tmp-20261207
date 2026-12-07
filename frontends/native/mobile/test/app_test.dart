import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/app.dart';
import 'package:kanto/src/chat/chat_screen.dart';
import 'package:kanto/src/dashboard/dashboard_screen.dart';
import 'package:kanto/src/pairing/pairing_screen.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/settings/phone_preferences.dart';

import 'support/banner.dart';
import 'support/fake_bridge.dart';

void main() {
  testWidgets('startup quietly retries reads before opening pairing', (
    tester,
  ) async {
    final bridge = FakeBridge()
      ..failInitializations = 2
      ..failPairedReads = 1;
    await tester.pumpWidget(KantoApp(bridge: bridge));
    expect(find.text('Retry'), findsNothing);
    expect(find.textContaining('startup read detail'), findsNothing);
    expect(find.byType(PairingScreen), findsNothing);

    await tester.pumpAndSettle();
    expect(find.text('Retry'), findsNothing);
    expect(find.textContaining('paired read detail'), findsNothing);
    expect(find.byType(PairingScreen), findsOneWidget);
    expect(bridge.pairedReads, 2);
  });

  testWidgets('a persistent registry failure offers a safe retry', (
    tester,
  ) async {
    final bridge = FakeBridge()..failPairedReads = 100;
    await tester.pumpWidget(KantoApp(bridge: bridge));
    await tester.pumpAndSettle();
    expect(bridge.pairedReads, greaterThan(1));
    expect(find.text("Couldn't read saved phone data."), findsOneWidget);
    expect(find.textContaining('paired read detail'), findsNothing);
    expect(find.byType(PairingScreen), findsNothing);

    bridge.failPairedReads = 0;
    await tester.tap(find.text('Retry'));
    await tester.pumpAndSettle();
    expect(find.byType(PairingScreen), findsOneWidget);
  });

  testWidgets('unreadable preferences do not block chats or get replaced', (
    tester,
  ) async {
    final bridge = _StartupBridge()
      ..failPreferenceReads = 100
      ..devicePreferencesValue = phonePreferences(theme: api.PhoneTheme.dark);
    await tester.pumpWidget(KantoApp(bridge: bridge));
    await tester.pumpAndSettle();
    expect(find.text('Retry'), findsNothing);
    expect(find.byType(ChatScreen), findsOneWidget);
    expect(bridge.devicePreferencesSaves, isEmpty);
    expect(
      tester.widget<MaterialApp>(find.byType(MaterialApp)).themeMode,
      ThemeMode.system,
    );

    bridge.failPreferenceReads = 0;
    await tester.pump(const Duration(seconds: 2));
    await tester.pumpAndSettle();
    expect(
      tester.widget<MaterialApp>(find.byType(MaterialApp)).themeMode,
      ThemeMode.dark,
    );
    expect(find.byType(ChatScreen), findsOneWidget);
  });

  testWidgets('Pair keeps the ticket and clears its plain failure on retry', (
    tester,
  ) async {
    const machine = api.MachineSummary(
      id: 'm1',
      label: 'Laptop',
      isDefault: true,
    );
    final bridge = FakeBridge()
      ..failPairs = 1
      ..pairResult = machine;
    api.MachineSummary? paired;
    await tester.pumpWidget(
      MaterialApp(
        home: PairingScreen(
          bridge: bridge,
          onPaired: (machine) => paired = machine,
        ),
      ),
    );
    await tester.enterText(find.byType(TextField), 'saved-ticket');
    await tester.pump();
    await tester.tap(find.text('Pair'));
    await tester.pumpAndSettle();
    expect(find.text("Couldn't reach the machine."), findsOneWidget);
    expect(find.textContaining('private pairing detail'), findsNothing);
    final field = tester.widget<TextField>(find.byType(TextField));
    expect(field.controller!.text, 'saved-ticket');
    expect(field.obscureText, isTrue);
    expect(bridge.pairTickets, ['saved-ticket']);

    await dismissBanner(tester);
    await tester.tap(find.text('Pair'));
    await tester.pumpAndSettle();
    expect(find.text("Couldn't reach the machine."), findsNothing);
    expect(paired, machine);
    expect(bridge.pairTickets, ['saved-ticket', 'saved-ticket']);
  });

  testWidgets('the saved theme and text scale reach the whole app', (
    tester,
  ) async {
    tester.platformDispatcher.textScaleFactorTestValue = 1.2;
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
    final bridge = FakeBridge()
      ..devicePreferencesValue = phonePreferences(
        theme: api.PhoneTheme.dark,
        scale: 125,
      );
    await tester.pumpWidget(KantoApp(bridge: bridge));
    await tester.pumpAndSettle();

    expect(
      tester.widget<MaterialApp>(find.byType(MaterialApp)).themeMode,
      ThemeMode.dark,
    );
    final context = tester.element(find.byType(Scaffold).first);
    expect(MediaQuery.textScalerOf(context).scale(10), 15);
  });

  testWidgets('each saved destination opens after a transient read failure', (
    tester,
  ) async {
    for (final destination in api.PhoneStartupDestination.values) {
      final bridge = _StartupBridge()..failPreferenceReads = 1;
      await bridge.saveDevicePreferences(
        phonePreferences().copyWith(
          startupDestination: destination,
          lastChats: const [api.RememberedChat(machineId: 'a', chatId: 1)],
        ),
      );
      await tester.pumpWidget(KantoApp(bridge: bridge));
      await tester.pumpAndSettle();
      switch (destination) {
        case api.PhoneStartupDestination.lastChat:
          expect(tester.widget<ChatScreen>(find.byType(ChatScreen)).chatId, 1);
          expect(bridge.creates, isEmpty);
        case api.PhoneStartupDestination.newChat:
          expect(tester.widget<ChatScreen>(find.byType(ChatScreen)).chatId, 3);
          expect(bridge.creates, ['a']);
        case api.PhoneStartupDestination.dashboard:
          expect(find.byType(DashboardScreen), findsOneWidget);
          expect(bridge.creates, isEmpty);
      }
      expect(bridge.sends, isEmpty);
      await tester.pumpWidget(const SizedBox.shrink());
      await tester.pumpAndSettle();
    }
  });

  testWidgets('restores and refreshes a remembered chat beyond the first page', (
    tester,
  ) async {
    final bridge = _StartupBridge()..hideRememberedFromFirstPage = true;
    await bridge.saveDevicePreferences(
      phonePreferences().copyWith(
        lastChats: const [api.RememberedChat(machineId: 'a', chatId: 1)],
      ),
    );
    await tester.pumpWidget(KantoApp(bridge: bridge));
    await tester.pumpAndSettle();
    final chat = tester.widget<ChatScreen>(find.byType(ChatScreen));
    expect((chat.machineId, chat.chatId), ('a', 1));
    expect(bridge.sidebarCursors.toSet(), {null});
    expect(bridge.rememberedReads, [1]);
    expect(chat.botId, 'research');
    expect(chat.projectTitle, 'Field notes');
    expect(chat.openingChat?.seenThrough, 12);
    expect(chat.openingChat?.lastMessageId, 20);

    Future<void> sidebarChanged() async {
      bridge.machineUpdates.add(const api.MachineUpdate.dataChanged(
        machineId: 'a',
        domain: api.PhoneChangeDomain.sidebar,
      ));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 300));
      await tester.pumpAndSettle();
    }

    bridge.groups[0] = const api.ProjectGroup(
      projectId: 3,
      title: 'Field notes',
      chats: [
        api.ChatSummary(
          id: 1,
          title: 'Remembered',
          botIds: [],
          lastMessageId: 21,
          unread: 0,
        ),
      ],
    );
    await sidebarChanged();
    final updated = tester.widget<ChatScreen>(find.byType(ChatScreen));
    expect(updated.chatId, 1);
    expect(updated.botId, isNull);
    expect(updated.projectTitle, 'Field notes');
    expect(updated.openingChat?.lastMessageId, 21);

    bridge.groups.removeAt(0);
    await sidebarChanged();
    final missing = tester.widget<ChatScreen>(find.byType(ChatScreen));
    expect(missing.chatId, 1);
    expect(missing.openingChat, isNull);
    expect(missing.projectTitle, isNull);
    expect(bridge.rememberedReads, [1, 1, 1]);
    expect(bridge.sidebarCursors.toSet(), {null});
  });

  testWidgets(
    'an inaccessible remembered chat leaves other machines and drafts alone',
    (tester) async {
      final bridge = _StartupBridge()..draftText = 'Keep my draft';
      await bridge.saveDevicePreferences(
        phonePreferences().copyWith(
          lastChats: const [
            api.RememberedChat(machineId: 'a', chatId: 99),
            api.RememberedChat(machineId: 'b', chatId: 4),
          ],
        ),
      );
      await tester.pumpWidget(KantoApp(bridge: bridge));
      await tester.pumpAndSettle();
      final chat = tester.widget<ChatScreen>(find.byType(ChatScreen));
      expect((chat.machineId, chat.chatId), ('a', 2));
      expect(find.text('Keep my draft'), findsOneWidget);
      expect(bridge.saves, isEmpty);
      expect(bridge.sends, isEmpty);
      expect(
        bridge.devicePreferencesValue.lastChats,
        contains(const api.RememberedChat(machineId: 'b', chatId: 4)),
      );
    },
  );
}

class _StartupBridge extends FakeBridge {
  _StartupBridge()
    : super(
        machines: const [
          api.MachineSummary(id: 'a', label: 'A', isDefault: true),
          api.MachineSummary(id: 'b', label: 'B', isDefault: false),
        ],
        groups: [
          const api.ProjectGroup(
            projectId: 3,
            title: 'Field notes',
            chats: [
              api.ChatSummary(
                unread: 0,
                id: 1,
                title: 'Remembered',
                botIds: ['research'],
                seenThrough: 12,
                lastMessageId: 20,
              ),
            ],
          ),
          const api.ProjectGroup(
            title: 'Chats',
            chats: [
              api.ChatSummary(
                id: 2,
                title: 'Newest',
                botIds: [],
                unread: 0,
              ),
            ],
          ),
        ],
      );

  final List<String> creates = [];
  final sidebarCursors = <String?>[];
  final rememberedReads = <int>[];
  bool hideRememberedFromFirstPage = false;
  int failPreferenceReads = 0;

  @override
  Future<api.ChatSidebar> chatSidebar(String machineId, {String? after}) async {
    sidebarCursors.add(after);
    if (!hideRememberedFromFirstPage || after != null) {
      return super.chatSidebar(machineId, after: after);
    }
    return const api.ChatSidebar(
      revision: 0,
      next: 'next',
      groups: [
        api.ProjectGroup(projectId: 3, title: 'Field notes', chats: []),
        api.ProjectGroup(
          title: 'Chats',
          chats: [
            api.ChatSummary(
              id: 2,
              title: 'Newest',
              botIds: [],
              unread: 0,
            ),
          ],
        ),
      ],
    );
  }

  @override
  Future<api.RememberedChatSummary?> rememberedChat(String machineId, int chatId) {
    rememberedReads.add(chatId);
    return super.rememberedChat(machineId, chatId);
  }

  @override
  Future<api.DevicePreferences> devicePreferences({bool reset = false}) async {
    if (failPreferenceReads > 0) {
      failPreferenceReads--;
      throw const FormatException('unreadable preferences');
    }
    return super.devicePreferences(reset: reset);
  }

  @override
  Future<int> createChat(String machineId, int? projectId) async {
    creates.add(machineId);
    return 3;
  }
}
