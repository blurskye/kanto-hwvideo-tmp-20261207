import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/chat/pending_sends.dart';
import 'package:kanto/src/grabber_sheet.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/settings/hook_activity_page.dart';
import 'package:kanto/src/settings/hook_editor_page.dart';
import 'package:kanto/src/settings/hooks_page.dart';
import 'package:kanto/src/settings/skills_page.dart';
import 'package:kanto/src/settings/extensions_mcp_page.dart';
import 'package:kanto/src/settings/pools_models_page.dart';
import 'package:kanto/src/settings/scheduled_page.dart';
import 'package:kanto/src/settings/schedule_editor.dart';
import 'package:kanto/src/settings/schedule_parts.dart';
import 'package:kanto/src/settings/phone_settings_detail.dart';
import 'package:kanto/src/settings/phone_settings_dropdown.dart';
import 'package:kanto/src/theme.dart';

import 'support/banner.dart';
import 'support/fake_bridge.dart';
import 'support/golden_fonts.dart';

Future<void> pump(WidgetTester tester, Widget page) async {
  tester.view.physicalSize = const Size(780, 1688);
  tester.view.devicePixelRatio = 2;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  await tester.pumpWidget(
    MaterialApp(
      theme: kantoTheme(Brightness.dark),
      debugShowCheckedModeBanner: !autoUpdateGoldenFiles,
      home: page,
    ),
  );
  await tester.pumpAndSettle();
}

class _HookBridge extends FakeBridge {
  _HookBridge() {
    hooks = [
      {
        'id': 'saved',
        'revision': 1,
        'enabled': true,
        'draft': {...newHookDraft(null), 'name': 'Saved hook'},
      },
    ];
  }

  bool failList = false;
  bool failActivity = false;
  bool failIdentity = false;
  int listReads = 0;
  int enableCalls = 0;
  int importCalls = 0;
  int testCalls = 0;
  String? testId;
  final tested = Completer<String>();
  String? recorded;

  @override
  Future<String> hooksList(String machineId) async {
    listReads++;
    if (failList) {
      failList = false;
      throw StateError('Private diagnostic');
    }
    return super.hooksList(machineId);
  }

  @override
  Future<String> hookIdentity(String machineId) async {
    if (failIdentity) throw StateError('Private diagnostic');
    return super.hookIdentity(machineId);
  }

  @override
  Future<String> enableHook(String machineId, String request) async {
    enableCalls++;
    throw StateError('Private diagnostic');
  }

  @override
  Future<String> importHooks(String machineId, String request) async {
    importCalls++;
    throw StateError('Private diagnostic');
  }

  @override
  Future<String> hookActivity(String machineId, String request) async {
    if (failActivity) {
      failActivity = false;
      throw StateError('Private diagnostic');
    }
    return jsonEncode({
      'invocations': recorded == null
          ? []
          : [
              {
                'id': 'invocation',
                'event_id': testId,
                'is_test': true,
                'event': 'before_success',
                'state': recorded,
                'summary': 'The hook finished.',
                'output': 'Private diagnostic',
                'started_at': 12,
                'definition_revision': 1,
                'duration_ms': 20,
                'output_withheld': true,
              },
            ],
    });
  }

  @override
  Future<String> testHook(String machineId, String request) {
    testCalls++;
    testId = jsonDecode(request)['operation_id'] as String;
    return tested.future;
  }
}

// Import sits in the Add hook menu, as in the mock.
Future<void> _openImport(WidgetTester tester) async {
  await tester.tap(find.text('Add hook'));
  await tester.pumpAndSettle();
  await tester.tap(find.text('Import JSON…'));
  await tester.pumpAndSettle();
}

void main() {
  if (autoUpdateGoldenFiles) setUpAll(loadPhoneFonts);
  testWidgets('hook list recovers from a missed read without a message', (
    tester,
  ) async {
    final bridge = _HookBridge()..failList = true;
    await pump(tester, HooksPage(bridge: bridge, machineId: 'desk'));
    expect(find.textContaining('Private diagnostic'), findsNothing);
    expect(find.textContaining('Loading saved hooks'), findsNothing);
    await tester.pump(const Duration(seconds: 1));
    await tester.pumpAndSettle();
    expect(bridge.listReads, 2);
    expect(find.text('Saved hook'), findsOneWidget);
  });

  testWidgets('rejected hook toggle keeps the row and shows one message', (
    tester,
  ) async {
    final bridge = _HookBridge();
    await pump(tester, HooksPage(bridge: bridge, machineId: 'desk'));
    await tester.tap(find.byType(Switch));
    await tester.pumpAndSettle();
    expect(bridge.enableCalls, 1);
    expect(find.text('Saved hook'), findsOneWidget);
    expect(tester.widget<Switch>(find.byType(Switch)).value, isTrue);
    expect(bannerWith("Couldn't turn the hook off."), findsOneWidget);
    if (autoUpdateGoldenFiles) {
      await expectLater(
        find.byType(MaterialApp),
        matchesGoldenFile('goldens/capture_hooks_toggle.png'),
      );
    }
    expect(find.textContaining('Private diagnostic'), findsNothing);
  });

  testWidgets('hook import keeps malformed input with plain validation', (
    tester,
  ) async {
    await pump(tester, HooksPage(bridge: _HookBridge(), machineId: 'desk'));
    await _openImport(tester);
    await tester.enterText(find.byType(TextField).last, '{oops');
    await tester.pump();
    await tester.tap(find.text('Preview'));
    await tester.pumpAndSettle();
    expect(find.text('That JSON is not valid.'), findsOneWidget);
    expect(find.text('{oops'), findsOneWidget);
    expect(find.textContaining('FormatException'), findsNothing);
  });

  testWidgets('uncertain hook import cannot be sent twice', (tester) async {
    final bridge = _HookBridge();
    await pump(tester, HooksPage(bridge: bridge, machineId: 'desk'));
    await _openImport(tester);
    await tester.enterText(
      find.byType(TextField).last,
      jsonEncode([newHookDraft(null)]),
    );
    await tester.pump();
    await tester.tap(find.text('Preview'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Import 1'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Cancel'));
    await tester.pumpAndSettle();
    await _openImport(tester);
    expect(find.text("Couldn't confirm the import."), findsOneWidget);
    expect(find.textContaining('Private diagnostic'), findsNothing);
    expect(
      tester
          .widget<FilledButton>(find.widgetWithText(FilledButton, 'Import 1'))
          .onPressed,
      isNull,
    );
    expect(bridge.importCalls, 1);
  });

  testWidgets('hook editor keeps invalid fields and rejected edits', (
    tester,
  ) async {
    final bridge = _HookBridge()..failIdentity = true;
    await pump(
      tester,
      HookEditorPage(bridge: bridge, machineId: 'desk', id: 'new'),
    );
    await tester.enterText(
      find.byKey(const ValueKey('Project-relative file path')),
      'README.md',
    );
    await tester.tap(
      find.widgetWithText(PhoneSettingsDropdown<String>, 'When'),
    );
    await tester.pumpAndSettle();
    await tester.tap(find.text('Before tool'));
    await tester.pumpAndSettle();
    final scroll = find.byType(Scrollable).first;
    final more = find.text('More settings');
    await tester.scrollUntilVisible(more, 120, scrollable: scroll);
    await tester.tap(more);
    await tester.pumpAndSettle();
    final order = find.byKey(const ValueKey('Order'));
    final tools = find.byKey(const ValueKey('Tools'));
    final save = find.text('Save hook');
    await tester.scrollUntilVisible(tools, 120, scrollable: scroll);
    await tester.enterText(tools, '[');
    await tester.scrollUntilVisible(save, 120, scrollable: scroll);
    await tester.tap(save);
    await tester.pumpAndSettle();
    expect(find.text('Check the fields and try again.'), findsOneWidget);
    expect(bridge.hookSaves, isEmpty);
    await tester.scrollUntilVisible(tools, -120, scrollable: scroll);
    await tester.enterText(tools, '[]');
    await tester.scrollUntilVisible(order, 120, scrollable: scroll);
    await tester.enterText(order, 'many');
    await tester.scrollUntilVisible(save, 120, scrollable: scroll);
    await tester.tap(save);
    await tester.pumpAndSettle();
    expect(find.text('Check the fields and try again.'), findsOneWidget);
    await tester.scrollUntilVisible(order, -120, scrollable: scroll);
    await tester.enterText(order, '4');
    await tester.scrollUntilVisible(save, 120, scrollable: scroll);
    await tester.tap(save);
    await tester.pumpAndSettle();
    expect(find.text("Couldn't save the hook."), findsOneWidget);
    await tester.scrollUntilVisible(order, -120, scrollable: scroll);
    expect(tester.widget<TextField>(order).controller!.text, '4');
    expect(find.textContaining('Private diagnostic'), findsNothing);
  });

  testWidgets(
    'hook editor saves the selected project and exact filters and order',
    (tester) async {
      final bridge = _HookBridge()
        ..botProjectsValue = const [
          api.ProjectChoice(value: 'p-2', label: 'Project two'),
        ];
      await pump(
        tester,
        HookEditorPage(bridge: bridge, machineId: 'desk', id: 'new'),
      );
      await tester.tap(
        find.widgetWithText(PhoneSettingsDropdown<String>, 'Project'),
      );
      await tester.pumpAndSettle();
      await tester.tap(find.text('Project two'));
      await tester.pumpAndSettle();
      await tester.tap(
        find.widgetWithText(PhoneSettingsDropdown<String>, 'When'),
      );
      await tester.pumpAndSettle();
      await tester.tap(find.text('Before tool'));
      await tester.pumpAndSettle();

      final save = find.text('Save hook');
      final path = find.byKey(const ValueKey('Project-relative file path'));
      final scroll = find.byType(Scrollable).first;
      await tester.scrollUntilVisible(save, 120, scrollable: scroll);
      await tester.tap(save);
      await tester.pumpAndSettle();
      expect(find.text('Check the fields and try again.'), findsOneWidget);
      expect(bridge.hookSaves, isEmpty);

      await tester.scrollUntilVisible(path, -120, scrollable: scroll);
      await tester.enterText(path, 'README.md');
      final more = find.text('More settings');
      await tester.scrollUntilVisible(more, 120, scrollable: scroll);
      await tester.tap(more);
      await tester.pumpAndSettle();

      final order = find.byKey(const ValueKey('Order'));
      final tools = find.byKey(const ValueKey('Tools'));
      await tester.ensureVisible(tools);
      await tester.enterText(tools, '["file_patch"]');
      await tester.scrollUntilVisible(
        order,
        120,
        scrollable: find.byType(Scrollable).first,
      );
      await tester.enterText(order, '4');
      await tester.scrollUntilVisible(
        save,
        120,
        scrollable: find.byType(Scrollable).first,
      );
      await tester.tap(save);
      await tester.pumpAndSettle();
      expect(bridge.hookSaves.single['draft'], {
        'schema_version': 1,
        'name': 'New hook',
        'event': 'before_tool',
        'scope': {'kind': 'machine'},
        'filter': {
          'tool_kinds': ['file_patch'],
          'file_globs': [],
          'outcomes': [],
        },
        'action': {
          'kind': 'check',
          'check': {
            'kind': 'file_exists',
            'directory_id': 'p-2',
            'path': 'README.md',
          },
        },
        'timeout_seconds': 30,
        'failure_policy': 'required',
        'order': 4,
      });

      await tester.scrollUntilVisible(path, -120, scrollable: scroll);
      await tester.enterText(path, '');
      final compare = find.text('Read and compare saved hook');
      await tester.scrollUntilVisible(compare, 120, scrollable: scroll);
      await tester.tap(compare);
      await tester.pumpAndSettle();
      await tester.tap(find.text('Load theirs'));
      await tester.pumpAndSettle();
      await tester.scrollUntilVisible(path, -120, scrollable: scroll);
      expect(tester.widget<TextField>(path).controller!.text, 'README.md');

      await tester.enterText(path, '');
      FocusManager.instance.primaryFocus?.unfocus();
      await tester.pumpAndSettle();
      final saveButton = find.widgetWithText(FilledButton, 'Save hook');
      await tester.scrollUntilVisible(saveButton, 120, scrollable: scroll);
      await tester.pumpAndSettle();
      expect(tester.widget<FilledButton>(saveButton).onPressed, isNotNull);
      expect(saveButton.hitTestable(), findsOneWidget);
      await tester.tap(saveButton);
      await tester.pumpAndSettle();
      expect(bridge.hookSaves, hasLength(1));
      expect(find.text('Check the fields and try again.'), findsOneWidget);
    },
  );

  testWidgets(
    'hook activity retries quietly and confirms an uncertain test without replay',
    (tester) async {
      final bridge = _HookBridge()..failActivity = true;
      await pump(
        tester,
        HookActivityPage(
          bridge: bridge,
          machineId: 'desk',
          row: bridge.hooks.single,
        ),
      );
      expect(find.textContaining('Private diagnostic'), findsNothing);
      await tester.pump(const Duration(seconds: 1));
      await tester.pumpAndSettle();
      expect(find.text('No activity yet'), findsOneWidget);
      await tester.tap(find.text('Test saved action…'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Run test action'));
      await tester.pumpAndSettle();
      const message = "Couldn't get the test result.";
      expect(find.text(message), findsNothing);
      bridge.recorded = 'pending';
      bridge.tested.completeError(StateError('Private diagnostic'));
      await tester.pumpAndSettle();
      expect(find.textContaining('Waiting'), findsOneWidget);
      expect(find.text(message), findsNothing);
      bridge.recorded = 'unknown';
      bridge.machineUpdates.add(
        const api.MachineUpdate.attentionChanged(count: 0),
      );
      await tester.pumpAndSettle();
      expect(find.text(message), findsOneWidget);
      expect(find.textContaining('unknown'), findsNothing);
      expect(find.textContaining('Private diagnostic'), findsNothing);
      await tester.tap(find.text('Refresh'));
      await tester.pumpAndSettle();
      expect(
        tester
            .widget<TextButton>(
              find.widgetWithText(TextButton, 'Test saved action…'),
            )
            .onPressed,
        isNull,
      );
      expect(bridge.testCalls, 1);
      bridge.recorded = 'passed';
      bridge.machineUpdates.add(
        const api.MachineUpdate.attentionChanged(count: 0),
      );
      await tester.pumpAndSettle();
      expect(find.textContaining('Done'), findsOneWidget);
      expect(find.text(message), findsNothing);
      expect(bridge.testCalls, 1);
    },
  );

  testWidgets('settings dropdown marks only the selected option', (tester) async {
    String? selected;
    await pump(tester, Scaffold(body: PhoneSettingsDropdown<String>(
      initialValue: 'one',
      decoration: const InputDecoration(labelText: 'Choice'),
      items: const [
        DropdownMenuItem(value: 'one', child: Text('First')),
        DropdownMenuItem(value: 'two', child: Text('Second')),
        DropdownMenuItem(value: 'missing', enabled: false, child: Text('Unavailable')),
      ],
      onChanged: (value) => selected = value,
    )));
    await tester.tap(find.text('First'));
    await tester.pumpAndSettle();
    PhoneSheetRow row(String label) =>
        tester.widget<PhoneSheetRow>(find.widgetWithText(PhoneSheetRow, label));
    expect(row('First').selected, isTrue);
    expect(row('Second').selected, isFalse);
    expect(row('Unavailable').selected, isFalse);
    expect(row('Unavailable').onTap, isNull);
    expect(
      find.byWidgetPredicate((w) => w is PhoneSheetRow && w.selected),
      findsOneWidget,
    );
    await tester.tap(find.widgetWithText(PhoneSheetRow, 'Second'));
    await tester.pumpAndSettle();
    expect(selected, 'two');
  });

  testWidgets('skills preview is read before the chosen source is installed', (
    tester,
  ) async {
    final bridge = FakeBridge()
      ..skillPreviews = jsonEncode([
        {
          'name': 'review',
          'description': 'Review changes',
          'has_scripts': true,
          'files': [
            {'path': 'SKILL.md', 'bytes': 20},
          ],
          'total_files': 1,
          'instructions': 'Review carefully',
        },
      ]);
    await pump(tester, SkillsPage(bridge: bridge, machineId: 'desk'));
    await tester.tap(find.text('Add skill'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('From folder…'));
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextField), '/skills/review');
    await tester.pump();
    await tester.tap(find.text('Preview'));
    await tester.pumpAndSettle();
    expect(bridge.previewSource, '/skills/review');
    expect(bridge.installedSkills, isEmpty);
    await tester.enterText(find.byType(TextField), '/different');
    await tester.pump();
    expect(bridge.installedSkills, isEmpty);
    await tester.tap(find.text('Preview'));
    await tester.pumpAndSettle();
    expect(find.text('Has scripts'), findsOneWidget);
    await tester.tap(find.widgetWithText(PhoneSheetAction, 'Install'));
    await tester.pumpAndSettle();
    expect(jsonDecode(bridge.installedSkills.single), {
      'source': '/different',
      'name': 'review',
      'scope': 'personal',
      'project_directory_id': null,
    });
  });

  testWidgets(
    'instruction bundle installs exact text and failed saves retain the draft',
    (tester) async {
      final bridge = FakeBridge()..settingsSaveFails = true;
      await pump(tester, ExtensionsMcpPage(bridge: bridge, machineId: 'desk'));
      await tester.tap(find.text('Add extension'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Instruction bundle'));
      await tester.pumpAndSettle();
      expect(find.text('Add instruction bundle'), findsOneWidget);
      expect(find.text('Starts off'), findsOneWidget);
      await tester.enterText(find.byType(TextFormField).at(0), 'Review');
      await tester.enterText(find.byType(TextFormField).at(1), '1.2.3');
      await tester.enterText(
        find.byType(TextFormField).at(2),
        'Review 日本語\nexactly',
      );
      await tester.tap(find.text('Install'));
      await tester.pumpAndSettle();
      expect(
        find.text("Couldn't save the instructions."),
        findsOneWidget,
      );
      expect(find.textContaining('Save failed'), findsNothing);
      expect(bridge.installedExtensions, isEmpty);
      expect(find.text('Review'), findsOneWidget);
      expect(find.text('1.2.3'), findsOneWidget);
      expect(find.text('Review 日本語\nexactly'), findsOneWidget);
      bridge.settingsSaveFails = false;
      await tester.tap(find.text('Install'));
      await tester.pumpAndSettle();
      final bundle = jsonDecode(bridge.installedExtensions.single)['bundle'];
      expect(bundle['text'], 'Review 日本語\nexactly');
      expect(bundle['kind'], 'instructions');
    },
  );

  testWidgets(
    'remote MCP server saves a definition without enabling or grants',
    (tester) async {
      final bridge = FakeBridge();
      await pump(tester, ExtensionsMcpPage(bridge: bridge, machineId: 'desk'));
      await tester.tap(find.text('Add server'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('New server'));
      await tester.pumpAndSettle();
      await tester.enterText(find.byType(TextFormField).at(0), 'Docs');
      await tester.enterText(
        find.byType(TextFormField).at(1),
        'https://example.test/mcp',
      );
      await tester.tap(find.text('Save'));
      await tester.pumpAndSettle();
      final request = jsonDecode(bridge.savedMcpServers.single);
      expect(request['expected_revision'], isNull);
      expect(request['definition']['transport'], {
        'kind': 'streamable_http',
        'endpoint': 'https://example.test/mcp',
        'bearer': null,
      });
      expect(request.containsKey('enabled'), isFalse);
      expect(request.containsKey('granted_tools'), isFalse);
    },
  );

  testWidgets('a new pool routes its accounts under one name', (
    tester,
  ) async {
    final bridge = FakeBridge()
      ..poolFormValue = jsonEncode({
        'draft': {
          'slug': '',
          'label': '',
          'description': '',
          'paused': false,
          'members': [],
          'aliases': [],
          'strategy': 'quota_aware',
          'max_alternates': 1,
          'limits': {
            'concurrent_operations': 4,
            'physical_attempts': null,
            'reserved_tokens': null,
          },
          'reset_policy': 'manual_only',
        },
        'accounts': [
          {
            'provider_id': 'openai',
            'id': 'acc-1',
            'label': 'Main',
            'models': [
              {'id': 'gpt-5', 'label': 'GPT-5', 'protocol': 'OpenAiResponses'},
            ],
            'conversation_models': ['gpt-5'],
          },
        ],
        'routing_strategies': {'quota_aware': 'Most quota left'},
      });
    await pump(tester, PoolsModelsPage(bridge: bridge, machineId: 'desk'));
    expect(find.text('No pools yet'), findsOneWidget);
    await tester.tap(find.text('Add pool'));
    await tester.pumpAndSettle();
    expect(find.text('New pool'), findsOneWidget);
    expect(find.text('No accounts yet'), findsOneWidget);
    expect(find.text('Pick accounts by'), findsNothing);
    final add = find.widgetWithText(PhoneSheetAction, 'Add pool');
    expect(tester.widget<PhoneSheetAction>(add).onPressed, isNull);

    await tester.enterText(find.byType(TextField).first, 'Main pool');
    await tester.pump();
    expect(find.text('Chats pick it as main-pool'), findsOneWidget);
    // Without an account, Add pool says what is missing and saves nothing.
    await tester.tap(add);
    await tester.pumpAndSettle();
    expect(find.text('Add an account.'), findsOneWidget);
    expect(bridge.savedPools, isEmpty);

    await tester.tap(find.text('Add account'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Main'));
    await tester.pumpAndSettle();
    expect(find.textContaining('GPT-5'), findsOneWidget);
    await tester.tap(add);
    await tester.pumpAndSettle();
    final request = jsonDecode(bridge.savedPools.single);
    expect(request['expected_revision'], 0);
    final draft = request['draft'];
    expect((draft['label'], draft['slug'], draft['paused']), (
      'Main pool',
      'main-pool',
      false,
    ));
    // The machine's routing defaults are kept.
    expect(draft['limits']['concurrent_operations'], 4);
    expect(draft['members'], [
      {
        'provider_id': 'openai',
        'account_id': 'acc-1',
        'enabled': true,
        'priority': 0,
        'weight': 1,
      },
    ]);
    final alias = draft['aliases'].single;
    expect(alias['slug'], 'main-pool');
    expect(alias['targets'].single['model_id'], 'gpt-5');
    expect(alias['targets'].single['protocol'], 'OpenAiResponses');
    expect(find.text('New pool'), findsNothing);
  });

  testWidgets('leaving a typed pool asks before discarding it', (tester) async {
    final bridge = FakeBridge();
    await pump(tester, PoolsModelsPage(bridge: bridge, machineId: 'desk'));
    await tester.tap(find.text('Add pool'));
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextField).first, 'Draft pool');
    await tester.pump();
    await tester.tap(find.byTooltip('Back'));
    await tester.pumpAndSettle();
    expect(find.text('Discard this pool?'), findsOneWidget);
    await tester.tapAt(const Offset(10, 10));
    await tester.pumpAndSettle();
    expect(find.text('Draft pool'), findsOneWidget);
    await tester.tap(find.byTooltip('Back'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Discard'));
    await tester.pumpAndSettle();
    expect(find.text('New pool'), findsNothing);
    expect(bridge.savedPools, isEmpty);
  });

  testWidgets(
    'new schedule opens machine-owned task, timing and limits fields',
    (tester) async {
      await pump(
        tester,
        ScheduledPage(
          pendingSends: PendingSends(),
          bridge: FakeBridge(),
          machineId: 'desk',
        ),
      );
      expect(
        find.text('Runs that need confirmation wait for approval.'),
        findsNothing,
      );
      expect(find.text('How schedules run'), findsNothing);
      expect(find.text('Nothing scheduled yet'), findsOneWidget);
      await tester.tap(find.text('Add schedule').last);
      await tester.pumpAndSettle();
      expect(find.byType(ScheduleEditor), findsOneWidget);
      expect(find.text('New schedule'), findsOneWidget);
      expect(find.text('Approval'), findsNothing);
      expect(find.text('Prompt'), findsOneWidget);
      expect(find.text('Bot'), findsOneWidget);
      await tester.scrollUntilVisible(
        find.text('Create'),
        500,
        scrollable: find
            .descendant(
              of: find.byType(ScheduleEditor),
              matching: find.byType(Scrollable),
            )
            .first,
      );
      expect(find.text('Access'), findsOneWidget);
      expect(find.text('Model calls'), findsOneWidget);
      expect(find.text('On'), findsOneWidget);
      final paused = find.descendant(
        of: find.widgetWithText(ScheduleLine, 'On'),
        matching: find.byType(Switch),
      );
      expect(tester.widget<Switch>(paused).value, isFalse);
      final pausedTarget = find.ancestor(
        of: paused,
        matching: find.byType(PhoneSettingsSwitch),
      );
      await tester.ensureVisible(pausedTarget);
      await tester.pump();
      await tester.tap(pausedTarget);
      await tester.pumpAndSettle();
      expect(tester.widget<Switch>(paused).value, isTrue);
      expect(find.byType(PhoneSettingsDetail), findsOneWidget);
      await tester.ensureVisible(find.text('Create'));
      await tester.pumpAndSettle();
      if (autoUpdateGoldenFiles) {
        await expectLater(
          find.byType(MaterialApp),
          matchesGoldenFile('goldens/capture_schedule_no_approval.png'),
        );
      }
      // Access is one radio row per level, Workspace write first chosen.
      bool on(String title) => tester
          .widget<ScheduleChoiceRow>(
            find.widgetWithText(ScheduleChoiceRow, title),
          )
          .on;
      final bridge = FakeBridge();
      expect(
        [
          for (final row in tester.widgetList<ScheduleChoiceRow>(
            find.byType(ScheduleChoiceRow),
          ))
            row.title,
        ],
        [for (final option in bridge.accessOptions) option.title],
      );
      expect(on('Workspace write'), isTrue);
      final review = find.widgetWithText(ScheduleChoiceRow, 'Auto-review');
      await tester.ensureVisible(review);
      await tester.pump();
      if (autoUpdateGoldenFiles) {
        await expectLater(
          find.byType(MaterialApp),
          matchesGoldenFile('goldens/capture_schedule_access.png'),
        );
      }
      await tester.tap(review);
      await tester.pumpAndSettle();
      expect(on('Auto-review'), isTrue);
      expect(on('Workspace write'), isFalse);
    },
  );
}
