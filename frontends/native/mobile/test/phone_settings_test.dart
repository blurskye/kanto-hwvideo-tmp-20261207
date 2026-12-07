import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:kanto/src/settings/machine_defaults_section.dart';
import 'package:kanto/src/settings/phone_settings_dropdown.dart';
import 'package:kanto/src/settings/phone_settings_detail.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/settings/bots_page.dart';
import 'package:kanto/src/settings/about_page.dart';
import 'package:kanto/src/settings/connected_machines_page.dart';
import 'package:kanto/src/settings/general_profile_page.dart';
import 'package:kanto/src/settings/model_overrides_page.dart';
import 'package:kanto/src/settings/skills_page.dart';
import 'package:kanto/src/settings/tools_permissions_page.dart';
import 'package:kanto/src/settings/phone_preferences.dart';
import 'package:kanto/src/settings/settings_screen.dart';
import 'package:kanto/src/settings/shortcuts_page.dart';

import 'package:kanto/src/theme.dart';

import 'support/banner.dart';
import 'support/fake_bridge.dart';
import 'support/golden_fonts.dart';

Future<void> pumpPhone(
  WidgetTester tester,
  Widget page,
  FakeBridge bridge, {
  ThemeData? theme,
}) async {
  tester.view.physicalSize = const Size(390, 844);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  final preferences = PhonePreferences(bridge);
  await preferences.load();
  await tester.pumpWidget(
    PhonePreferencesScope(
      preferences: preferences,
      child: MaterialApp(
        home: page,
        theme: theme,
        debugShowCheckedModeBanner: !autoUpdateGoldenFiles,
      ),
    ),
  );
  await tester.pumpAndSettle();
}

class _ShortcutBridge extends FakeBridge {
  int reads = 0;
  bool rejectReads = false;
  final writes = <Map<String, dynamic>>[];

  @override
  Future<String> shortcutSettings() async {
    reads++;
    if (rejectReads) throw StateError('private shortcut read');
    return super.shortcutSettings();
  }

  @override
  Future<String> saveShortcutSettings(String overrides) async {
    writes.add(jsonDecode(overrides) as Map<String, dynamic>);
    throw StateError('private shortcut write');
  }
}

class _PreferencesBridge extends FakeBridge {
  int reads = 0;
  int writes = 0;
  bool rejectRead = false;

  @override
  Future<api.DevicePreferences> devicePreferences({bool reset = false}) async {
    reads++;
    if (rejectRead) throw StateError('raw-read-marker');
    return super.devicePreferences(reset: reset);
  }

  @override
  Future<void> saveDevicePreferences(api.DevicePreferences value) {
    writes++;
    return super.saveDevicePreferences(value);
  }
}

const _poolSelection = {
  'kind': 'pool_alias',
  'pool_id': 'pool-one',
  'alias_id': 'alias-one',
  'revision': 3,
};

class _DefaultsBridge extends FakeBridge {
  int agentReads = 0;
  int defaultSaves = 0;

  @override
  Future<List<api.AgentChoice>> agents(String machineId) async {
    if (++agentReads == 1) throw StateError('private lookup detail');
    return super.agents(machineId);
  }

  @override
  Future<void> saveMachineDefaults(String machineId, String request) async {
    defaultSaves++;
    await super.saveMachineDefaults(machineId, request);
    final saved = jsonDecode(request) as Map<String, dynamic>;
    saved['revision'] = (saved['revision'] as int) + 1;
    defaultsValue = jsonEncode(saved);
  }
}

void main() {
  group('keyboard shortcuts', () {
    setUpAll(loadPhoneFonts);

    testWidgets(
      'shortcuts recover quietly and show selection commands in Chat',
      (tester) async {
        final bridge = _ShortcutBridge()..rejectReads = true;
        await pumpPhone(
          tester,
          ShortcutsPage(bridge: bridge),
          bridge,
          theme: kantoTheme(Brightness.dark),
        );
        expect(bridge.reads, 1);
        expect(find.textContaining('private shortcut read'), findsNothing);
        expect(find.text('Retry'), findsNothing);
        expect(
          find.text('Could not load shortcuts. You can restore defaults.'),
          findsOneWidget,
        );
        expect(
          tester
              .widget<PhoneSettingsTile>(
                find.widgetWithText(PhoneSettingsTile, 'Restore defaults'),
              )
              .onTap,
          isNotNull,
        );
        expect(
          find.text('Device shortcuts have not loaded yet.'),
          findsNothing,
        );
        await tester.tap(find.text('Restore defaults'));
        await tester.pumpAndSettle();
        await tester.tap(find.text('Restore'));
        await tester.pumpAndSettle();
        expect(bridge.writes.single, isEmpty);
        expect(
          find.text("Couldn't restore the shortcuts."),
          findsOneWidget,
        );

        bridge.rejectReads = false;
        final readsBeforeRecovery = bridge.reads;
        await tester.pump(const Duration(seconds: 1));
        await tester.pumpAndSettle();
        expect(bridge.reads, readsBeforeRecovery + 1);
        for (final title in [
          'Select model',
          'Select main agent',
          'Select thinking',
        ]) {
          await tester.enterText(find.byType(TextField), title);
          await tester.pumpAndSettle();
          expect(find.widgetWithText(InkWell, title), findsOneWidget);
          expect(find.text('Chat'), findsOneWidget);
          expect(find.text('Runtime'), findsNothing);
        }
      },
    );

    testWidgets('rejected shortcut restores and saves keep the bindings', (
      tester,
    ) async {
      final bridge = _ShortcutBridge();
      final row = bridge.shortcutRows.firstWhere(
        (r) => r['id'] == 'app.tools.expand',
      );
      bridge.shortcutOverrides[row['id'] as String] = row['chords'];
      await pumpPhone(
        tester,
        ShortcutsPage(bridge: bridge),
        bridge,
        theme: kantoTheme(Brightness.dark),
      );
      const restoreMessage = "Couldn't restore the shortcuts.";
      const saveMessage = "Couldn't save the shortcut.";
      await tester.scrollUntilVisible(
        find.text('Restore defaults'),
        300,
        scrollable: find.byType(Scrollable).first,
      );
      await tester.tap(find.text('Restore defaults'));
      await tester.pumpAndSettle();
      expect(find.text('Restore all shortcuts?'), findsOneWidget);
      await tester.tap(find.text('Restore'));
      await tester.pumpAndSettle();
      expect(bridge.writes.single, isEmpty);
      expect(find.text(restoreMessage), findsOneWidget);
      if (autoUpdateGoldenFiles) {
        await expectLater(
          find.byType(MaterialApp),
          matchesGoldenFile('goldens/capture_shortcuts_restore.png'),
        );
      }
      expect(find.textContaining('private shortcut write'), findsNothing);

      await dismissBanner(tester);
      // The search sits at the top; the list scrolled past it to Restore.
      await tester.scrollUntilVisible(
        find.byType(TextField),
        -300,
        scrollable: find.byType(Scrollable).first,
      );
      await tester.enterText(find.byType(TextField), 'Expand tool results');
      await tester.pumpAndSettle();
      await tester.tap(find.byWidgetPredicate(
        (widget) => widget is Text && widget.data == 'Expand tool results',
      ));
      await tester.pumpAndSettle();
      expect(find.text(restoreMessage), findsNothing);
      expect(find.text('Press keys to replace'), findsOneWidget);
      await tester.sendKeyEvent(LogicalKeyboardKey.f8);
      await tester.pump();
      await tester.tap(find.text('Save'));
      await tester.pumpAndSettle();
      expect(bridge.writes.last['app.tools.expand'].single['key'], 'F8');
      expect(bridge.writes, hasLength(2));
      expect(bridge.shortcutOverrides['app.tools.expand'].single['key'], 'o');
      expect(
        find.text('Choose a binding, then press the keys you want.'),
        findsOneWidget,
      );
      expect(find.text('F8'), findsOneWidget);
      expect(find.text(saveMessage), findsOneWidget);
      if (autoUpdateGoldenFiles) {
        await expectLater(
          find.byType(MaterialApp),
          matchesGoldenFile('goldens/capture_shortcuts_save.png'),
        );
      }
      expect(find.textContaining('private shortcut write'), findsNothing);
      await dismissBanner(tester);
      // A tap above the sheet closes it.
      await tester.tapAt(const Offset(195, 40));
      await tester.pumpAndSettle();
      expect(find.text(saveMessage), findsNothing);
    });
  });

  testWidgets(
    'the machine picker recovers silently without losing the choice',
    (tester) async {
      // The picker only shows with a second machine to switch to.
      final bridge = FakeBridge(
        machines: [
          api.MachineSummary(id: 'desk', label: 'Desk', isDefault: true),
          api.MachineSummary(id: 'lab', label: 'Lab', isDefault: false),
        ],
      )..failPairedReads = 2;
      await pumpPhone(
        tester,
        Scaffold(
          body: PhoneSettingsMachinePicker(
            bridge: bridge,
            value: 'desk',
            onChanged: (_) {},
          ),
        ),
        bridge,
      );
      expect(find.textContaining('load machines'), findsNothing);
      expect(find.textContaining('paired read detail'), findsNothing);
      await tester.pump(const Duration(seconds: 1));
      await tester.pump(const Duration(seconds: 2));
      await tester.pump();
      expect(bridge.pairedReads, 3);
      expect(find.text('Desk'), findsOneWidget);
    },
  );

  testWidgets(
    'defaults keep a missing choice and retry a rejected draft explicitly',
    (tester) async {
      final bridge = _DefaultsBridge()
        ..defaultsValue = jsonEncode({
          'revision': 1,
          'selection': {
            'agent_id': 'saved-agent',
            'provider_id': 'p',
            'model_id': 'saved-model',
            'thinking_variant': 'High',
            'model_selection': _poolSelection,
          },
        })
        ..agentChoices = [
          api.AgentChoice(
            id: 'main',
            name: 'Main',
            isMainAgent: true,
            isSubagent: false,
            defaultEffort: '',
            defaultEffortLabel: '',
          ),
        ]
        ..settingsSaveFails = true;
      await pumpPhone(
        tester,
        Scaffold(
          body: MachineDefaultsSection(bridge: bridge, machineId: 'desk'),
        ),
        bridge,
      );
      final fields = find.byType(PhoneSettingsDropdown<String>);
      expect(
        tester.widget<PhoneSettingsDropdown<String>>(fields.first).onChanged,
        isNull,
      );
      expect(find.text('saved-agent'), findsOneWidget);
      expect(find.text('Saved model'), findsOneWidget);
      expect(find.text('saved-model'), findsNothing);
      expect(find.text('High'), findsOneWidget);
      expect(find.textContaining('unavailable'), findsNothing);
      expect(find.textContaining('private lookup detail'), findsNothing);
      await tester.pump(const Duration(seconds: 1));
      await tester.pumpAndSettle();
      expect(bridge.agentReads, 2);
      expect(find.text('saved-agent'), findsOneWidget);

      Future<void> pickMain() async {
        await tester.tap(fields.first);
        await tester.pumpAndSettle();
        await tester.tap(find.text('Main').last);
        await tester.pumpAndSettle();
      }

      await pickMain();
      expect(find.text('Main'), findsOneWidget);
      expect(find.text("Couldn't save."), findsOneWidget);
      expect(banner, findsOneWidget);
      expect(bridge.defaultSaves, 1);
      await dismissBanner(tester);
      bridge.settingsSaveFails = false;
      await pickMain();
      expect(banner, findsNothing);
      expect(bridge.defaultSaves, 2);
      final request = jsonDecode(bridge.savedDefaults.single);
      expect(request['revision'], 1);
      expect(request['selection']['agent_id'], 'main');
      expect(request['selection']['model_selection'], _poolSelection);
      expect(jsonDecode(bridge.defaultsValue)['revision'], 2);
    },
  );

  testWidgets('preferences keep the last value during a quiet read retry', (
    tester,
  ) async {
    final bridge = _PreferencesBridge();
    final preferences = PhonePreferences(bridge);
    addTearDown(preferences.dispose);
    await preferences.load();
    final original = preferences.value;
    var changes = 0;
    preferences.addListener(() => changes++);
    bridge.rejectRead = true;
    await preferences.load();
    expect(preferences.value, same(original));
    expect(changes, 0);

    bridge.rejectRead = false;
    bridge.devicePreferencesValue = original!.copyWith(showStats: true);
    await tester.pump(const Duration(seconds: 1));
    expect(bridge.reads, 3);
    expect(preferences.value?.showStats, isTrue);
    expect(changes, 1);
  });

  testWidgets('General rolls back a rejected change and shows one toast', (
    tester,
  ) async {
    final bridge = _PreferencesBridge()..devicePreferencesSaveFails = true;
    await pumpPhone(
      tester,
      GeneralProfilePage(
        bridge: bridge,
        machineId: null,
        onOpenMachine: (_) async {},
      ),
      bridge,
    );
    await tester.scrollUntilVisible(
      find.text('Ctrl+Enter'),
      200,
      scrollable: find.byType(Scrollable).first,
    );
    await tester.tap(find.text('Enter'));
    await tester.pumpAndSettle();

    expect(bridge.writes, 1);
    expect(find.text("Couldn't save."), findsOneWidget);
    expect(banner, findsOneWidget);
    expect(find.textContaining("Couldn't save phone settings."), findsNothing);
    final preferences = PhonePreferencesScope.of(
      tester.element(find.byType(GeneralProfilePage)),
    );
    expect(preferences.value?.sendShortcut, api.PhoneSendShortcut.controlEnter);

    await dismissBanner(tester);
    bridge.devicePreferencesSaveFails = false;
    await tester.tap(find.text('Enter'));
    await tester.pumpAndSettle();
    expect(banner, findsNothing);
    expect(
      bridge.devicePreferencesSaves.single.sendShortcut,
      api.PhoneSendShortcut.enter,
    );
  });

  testWidgets('Codemode opens model overrides on the selected machine', (
    tester,
  ) async {
    final bridge = FakeBridge(
      machines: const [
        api.MachineSummary(id: 'one', label: 'One', isDefault: true),
        api.MachineSummary(id: 'two', label: 'Two', isDefault: false),
      ],
    );
    await pumpPhone(
      tester,
      ToolsPermissionsPage(bridge: bridge, machineId: 'one'),
      bridge,
    );
    await tester.tap(find.text('One'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Two').last);
    await tester.pumpAndSettle();
    await tester.ensureVisible(find.text('Codemode per model'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Codemode per model'));
    await tester.pumpAndSettle();
    final page = tester.widget<ModelOverridesPage>(
      find.byType(ModelOverridesPage),
    );
    expect(page.bridge, same(bridge));
    expect(page.machineId, 'two');
    expect(find.text('Defaults for every model'), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  testWidgets('index search keeps its query when returning from a page', (
    tester,
  ) async {
    final bridge = FakeBridge();
    await pumpPhone(
      tester,
      SettingsScreen(bridge: bridge),
      bridge,
    );
    expect(find.text('General'), findsOneWidget);
    expect(find.text('Chat & input'), findsNothing);
    await tester.enterText(find.byType(TextField), 'appearance');
    await tester.pumpAndSettle();
    expect(find.text('General'), findsNothing);
    await tester.tap(find.text('Appearance'));
    await tester.pumpAndSettle();
    expect(find.text('Color scheme'), findsOneWidget);
    await tester.tap(find.byTooltip('Back to settings'));
    await tester.pumpAndSettle();
    expect(
      tester.widget<TextField>(find.byType(TextField)).controller?.text ??
          tester
              .state<EditableTextState>(find.byType(EditableText))
              .textEditingValue
              .text,
      'appearance',
    );
    expect(find.text('Appearance'), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  testWidgets('General holds the chat settings; Chat & input is gone', (
    tester,
  ) async {
    final bridge = FakeBridge();
    await pumpPhone(
      tester,
      SettingsScreen(bridge: bridge),
      bridge,
    );
    await tester.tap(find.text('General'));
    await tester.pumpAndSettle();
    for (final label in [
      'Open with',
      'Send with',
      'Paste files as attachments',
      'Copy buttons',
      'Sound when a chat ends',
    ]) {
      await tester.scrollUntilVisible(
        find.text(label),
        200,
        scrollable: find.byType(Scrollable).first,
      );
      expect(find.text(label), findsOneWidget);
    }
    expect(find.text('Chat & input'), findsNothing);
    expect(find.text('Expand received reasoning'), findsNothing);
    expect(tester.takeException(), isNull);
  });

  testWidgets('the index uses the mock groups and searches keywords', (
    tester,
  ) async {
    final bridge = FakeBridge();
    await pumpPhone(tester, SettingsScreen(bridge: bridge), bridge);
    expect(find.text('Settings'), findsOneWidget);
    for (final group in ['App', 'AI', 'Tools', 'Machine', 'Data & updates']) {
      await tester.dragUntilVisible(
        find.text(group),
        find.byType(ListView),
        const Offset(0, -200),
      );
      expect(find.text(group), findsOneWidget);
    }
    await tester.drag(find.byType(ListView), const Offset(0, 3000));
    await tester.pumpAndSettle();
    // Shortcuts need a keyboard and mouse; the phone has neither here.
    expect(find.text('Shortcuts'), findsNothing);
    for (final (query, label, page) in <(String, String, Type)>[
      ('Skills', 'Skills', SkillsPage),
      ('bot defaults', 'Bots', BotsPage),
      ('paired devices', 'Machines', ConnectedMachinesPage),
      ('diagnostics', 'About', AboutUpdatesPage),
    ]) {
      await tester.enterText(find.byType(TextField), query);
      await tester.pumpAndSettle();
      // The row, not the search field that holds the same word.
      await tester.tap(
        find.byWidgetPredicate((widget) => widget is Text && widget.data == label),
      );
      await tester.pumpAndSettle();
      expect(find.byType(page), findsOneWidget);
      await tester.tap(find.byTooltip('Back to settings').last);
      await tester.pumpAndSettle();
    }
    await tester.enterText(find.byType(TextField), 'co');
    await tester.pumpAndSettle();
    expect(find.text('Connectors'), findsOneWidget);
    expect(find.text('Appearance'), findsOneWidget);
    expect(find.text('Memory'), findsNothing);
    expect(tester.takeException(), isNull);
  });

  testWidgets('index shows an empty search result and no workflow entries', (
    tester,
  ) async {
    final bridge = FakeBridge();
    await pumpPhone(
      tester,
      SettingsScreen(bridge: bridge),
      bridge,
    );
    await tester.enterText(find.byType(TextField), 'workflow');
    await tester.pumpAndSettle();
    expect(find.text('No settings found'), findsOneWidget);
  });

}
