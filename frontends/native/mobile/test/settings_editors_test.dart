import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/settings/phone_settings_dropdown.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/settings/agent_editor_page.dart';
import 'package:kanto/src/settings/agents_page.dart';
import 'package:kanto/src/settings/media_voice_page.dart';
import 'package:kanto/src/settings/settings_widgets.dart';

import 'support/banner.dart';
import 'support/fake_bridge.dart';

Future<void> pump(WidgetTester tester, Widget page) async {
  tester.view.physicalSize = const Size(390, 844);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  await tester.pumpWidget(MaterialApp(home: page));
  await tester.pumpAndSettle();
}

/// Scrolls the page, not a text field inside it, until [finder] shows.
/// Scrolls [finder] into view, then lays the list out again so a tap lands
/// where it is drawn now, not where it was before the jump.
Future<void> _scrollTo(WidgetTester tester, Finder finder) async {
  await tester.scrollUntilVisible(
    finder,
    200,
    scrollable: find.byType(Scrollable).first,
  );
  await tester.pump();
}

class _AgentReadBridge extends FakeBridge {
  int listReads = 0;
  int menuReads = 0;
  int ruleReads = 0;

  @override
  Future<List<api.AgentRow>> agentRows(String machineId) async {
    if (++listReads == 1) throw StateError('private agent list');
    return super.agentRows(machineId);
  }

  @override
  Future<api.ModelMenu> modelMenu(String machineId) async {
    if (++menuReads == 1) throw StateError('private model list');
    return super.modelMenu(machineId);
  }

  @override
  Future<api.ToolPolicySnapshot> toolRules(String machineId) async {
    if (++ruleReads == 1) throw StateError('private tool list');
    return super.toolRules(machineId);
  }
}

class _MediaReadBridge extends FakeBridge {
  int reads = 0;
  bool rejectRead = false;

  @override
  Future<api.MediaPreferences> loadMediaPreferences(
    String machineId, {
    bool includeChoices = true,
  }) async {
    reads++;
    if (rejectRead) throw StateError('private media read');
    return super.loadMediaPreferences(machineId, includeChoices: includeChoices);
  }
}

void main() {
  testWidgets('partial media choices retry quietly and keep the saved pin', (
    tester,
  ) async {
    final bridge = _MediaReadBridge()
      ..rejectRead = true
      ..mediaPreferences = const api.MediaPreferences(
        revision: 9,
        selections: ['route-1', '', '', '', ''],
        partial: true,
        allowProviderUpload: false,
        allowMicrophone: false,
        captureLimitSeconds: 60,
        autoplaySpeech: false,
        choices: [
          api.MediaModelChoice(
            kind: 0,
            label: 'Other model',
            value: 'route-2',
            available: false,
            reason: 'private reason',
          ),
        ],
      );
    await pump(tester, MediaVoicePage(bridge: bridge, machineId: 'm'));
    expect(find.textContaining('private media read'), findsNothing);
    bridge.rejectRead = false;
    await tester.pump(const Duration(seconds: 1));
    await tester.pumpAndSettle();
    expect(find.text('Saved model'), findsOneWidget);
    expect(find.textContaining('could not be loaded'), findsNothing);
    await tester.tap(find.byType(PhoneSettingsDropdown<String>).first);
    await tester.pumpAndSettle();
    expect(find.text('Other model'), findsOneWidget);
    expect(find.textContaining('private reason'), findsNothing);
    bridge.mediaPreferences = const api.MediaPreferences(
      revision: 9,
      selections: ['route-1', '', '', '', ''],
      partial: false,
      allowProviderUpload: false,
      allowMicrophone: false,
      captureLimitSeconds: 60,
      autoplaySpeech: false,
      choices: [
        api.MediaModelChoice(
          kind: 0,
          label: 'Pinned model',
          value: 'route-1',
          available: true,
        ),
      ],
    );
    Navigator.of(tester.element(find.text('Other model'))).pop();
    await tester.pumpAndSettle();
    await tester.pump(const Duration(seconds: 2));
    await tester.pumpAndSettle();
    expect(bridge.reads, 3);
    expect(
      tester
          .widget<PhoneSettingsDropdown<String>>(
            find.byType(PhoneSettingsDropdown<String>).first,
          )
          .initialValue,
      'route-1',
    );
  });


  testWidgets(
    'agent list and optional lookups recover without touching the draft',
    (tester) async {
      final bridge = _AgentReadBridge()
        ..agentEditor = const api.AgentEditor(
          revision: 3,
          id: '',
          name: '',
          main: false,
          subagent: true,
          description: '',
          provider: 'stored-provider',
          model: 'Saved model',
          thinking: 'high',
          instructions: '',
          icon: 'agent',
          tools: ['custom_tool'],
        );
      await pump(tester, AgentsPage(bridge: bridge, machineId: 'm'));
      expect(find.textContaining('private'), findsNothing);
      await tester.pump(const Duration(seconds: 1));
      expect(bridge.listReads, 2);
      await tester.tap(find.text('Add agent'));
      await tester.pumpAndSettle();
      await tester.enterText(find.byType(TextField).first, 'Keep this draft');
      await tester.pump();
      await _scrollTo(tester, find.text('Saved model'));
      expect(find.text('Saved model'), findsOneWidget);
      expect(find.textContaining('Unavailable'), findsNothing);
      expect(find.textContaining('private'), findsNothing);
      await tester.pump(const Duration(seconds: 1));
      await tester.pumpAndSettle();
      expect((bridge.menuReads, bridge.ruleReads), (2, 2));
      await tester.tap(find.text('Add agent'));
      await tester.pumpAndSettle();
      final saved = bridge.agentEdits.single;
      expect(
        (saved.name, saved.provider, saved.model, saved.thinking),
        ('Keep this draft', 'stored-provider', 'Saved model', 'high'),
      );
      expect(saved.tools, ['custom_tool']);
    },
  );




  testWidgets('new agent editor saves independent roles and instructions', (
    tester,
  ) async {
    final bridge = FakeBridge();
    await pump(tester, AgentEditorPage(bridge: bridge, machineId: 'm', id: ''));
    expect(find.text('New agent'), findsOneWidget);
    expect(find.text('Name your agent'), findsOneWidget);
    // A new agent starts as a subagent, as in the mock.
    expect(find.text('Subagent'), findsOneWidget);
    // The Model section heading and its Model row, then the Effort row.
    expect(find.text('Model'), findsNWidgets(2));
    expect(find.text('Effort'), findsOneWidget);
    expect(find.text('Sections'), findsNothing);
    await tester.enterText(find.byType(TextField).first, 'Reviewer');
    await tester.tap(find.byType(Switch).first);
    await tester.pumpAndSettle();
    expect(find.text('Chats · Subagent'), findsOneWidget);
    final instructions = find.widgetWithText(
      TextField,
      'You review code. Report bugs first.',
    );
    await _scrollTo(tester, instructions);
    await tester.enterText(instructions, 'Report bugs first.');
    bridge.failAgentSave = true;
    await tester.tap(find.text('Add agent'));
    await tester.pumpAndSettle();
    expect(find.text('Report bugs first.'), findsOneWidget);
    expect(banner, findsOneWidget);
    expect(find.text("Couldn't save this agent."), findsOneWidget);
    expect(find.textContaining('These settings changed.'), findsNothing);
    bridge.failAgentSave = false;
    await tester.tap(find.text('Add agent'));
    await tester.pumpAndSettle();
    final saved = bridge.agentEdits.single;
    expect(saved.name, 'Reviewer');
    expect(saved.main, isTrue);
    expect(saved.subagent, isTrue);
    expect(saved.instructions, 'Report bugs first.');
    expect(saved.revision, 1);
    expect(saved.tail, isNull);
  });

  testWidgets('a new agent needs a name before Add agent', (tester) async {
    final bridge = FakeBridge();
    await pump(tester, AgentEditorPage(bridge: bridge, machineId: 'm', id: ''));
    final add = find.widgetWithText(FilledButton, 'Add agent');
    expect(tester.widget<FilledButton>(add).onPressed, isNull);
    await tester.enterText(find.byType(TextField).first, '  ');
    await tester.pump();
    expect(tester.widget<FilledButton>(add).onPressed, isNull);
    await tester.enterText(find.byType(TextField).first, 'Reviewer');
    await tester.pump();
    expect(tester.widget<FilledButton>(add).onPressed, isNotNull);
  });

  testWidgets('back keeps an edited agent until discard is confirmed', (
    tester,
  ) async {
    final bridge = FakeBridge();
    await pump(tester, AgentEditorPage(bridge: bridge, machineId: 'm', id: ''));
    expect(find.text('Cancel'), findsNothing);
    await tester.enterText(find.byType(TextField).first, 'Keep this agent');
    await tester.pump();
    await tester.tap(find.byTooltip('Back'));
    await tester.pumpAndSettle();
    expect(find.text('Discard this agent?'), findsOneWidget);
    expect(find.text("It hasn't been added yet."), findsOneWidget);
    // A tap outside closes the confirm sheet and keeps the draft.
    await tester.tapAt(const Offset(10, 10));
    await tester.pumpAndSettle();
    expect(find.text('Discard this agent?'), findsNothing);
    expect(find.text('Keep this agent'), findsOneWidget);
    expect(bridge.agentEdits, isEmpty);
    expect(tester.takeException(), isNull);
  });

  testWidgets('agent tool selection preserves unknown tool names and avatar', (
    tester,
  ) async {
    final bridge = FakeBridge()
      ..agentEditor = const api.AgentEditor(
        revision: 3,
        id: 'reviewer',
        name: 'Reviewer',
        main: false,
        subagent: true,
        description: '',
        provider: '',
        model: '',
        thinking: '',
        instructions: '',
        icon: 'agent',
        tools: ['custom_tool'],
      );
    await pump(
      tester,
      AgentEditorPage(bridge: bridge, machineId: 'm', id: 'reviewer'),
    );
    await _scrollTo(tester, find.text('custom_tool'));
    expect(find.text('custom_tool'), findsOneWidget);
    // Back to the top: the list builds lazily, so the Name field scrolled
    // away and another field would be first.
    await tester.drag(find.byType(ListView).first, const Offset(0, 3000));
    await tester.pumpAndSettle();
    await tester.enterText(
      find.widgetWithText(TextField, 'Reviewer'),
      'Reviewer 2',
    );
    await tester.pump(const Duration(milliseconds: 700));
    await tester.pumpAndSettle();
    expect(bridge.agentEdits.single.name, 'Reviewer 2');
    expect(bridge.agentEdits.single.tools, ['custom_tool']);
    expect(bridge.agentEdits.single.icon, 'agent');
  });

  testWidgets('Can use saves all tools, read-only tools or a custom list', (
    tester,
  ) async {
    final bridge = FakeBridge()
      ..toolsValue = ['file_read', 'command_run']
      ..agentEditor = const api.AgentEditor(
        revision: 3,
        id: 'reviewer',
        name: 'Reviewer',
        main: false,
        subagent: true,
        description: '',
        provider: '',
        model: '',
        thinking: '',
        instructions: '',
        icon: 'agent',
        tail: api.AgentTailFile(path: 'notes/tail.md', everyTurns: 4),
      );
    await pump(
      tester,
      AgentEditorPage(bridge: bridge, machineId: 'm', id: 'reviewer'),
    );
    await _scrollTo(tester, find.text('notes/tail.md'));
    expect(find.text('notes/tail.md'), findsOneWidget);
    await _scrollTo(tester, find.text('Read only'));
    expect(find.text('command_run'), findsNothing);
    await tester.tap(find.text('Read only'));
    await tester.pumpAndSettle();
    expect(find.text('command_run'), findsNothing);
    await tester.tap(find.text('Custom'));
    await tester.pumpAndSettle();
    await _scrollTo(tester, find.text('command_run'));
    expect(find.text('command_run'), findsOneWidget);
    // Read only saved at once; Custom starts from that list, so nothing
    // changed to save.
    final saved = bridge.agentEdits.single;
    expect(saved.revision, 3);
    expect(saved.tools?.toSet(), {
      'glob',
      'grep',
      'file_read',
      'read_attachment',
      'web_fetch',
    });
    expect(
      saved.tail,
      const api.AgentTailFile(path: 'notes/tail.md', everyTurns: 4),
    );
  });

  testWidgets('Re-read a file saves its path and turns off cleanly', (
    tester,
  ) async {
    final bridge = FakeBridge()
      ..agentEditor = const api.AgentEditor(
        revision: 3,
        id: 'reviewer',
        name: 'Reviewer',
        main: true,
        subagent: false,
        description: '',
        provider: '',
        model: '',
        thinking: '',
        instructions: '',
        icon: 'agent',
      );
    await pump(
      tester,
      AgentEditorPage(bridge: bridge, machineId: 'm', id: 'reviewer'),
    );
    expect(find.text('When to use it'), findsNothing);
    expect(find.text("Chat's model"), findsOneWidget);
    final reread = find.text('Re-read a file');
    await _scrollTo(tester, reread);
    expect(find.text('File'), findsNothing);
    await tester.tap(
      find.descendant(
        of: find.ancestor(of: reread, matching: find.byType(SettingsSwitchRow)),
        matching: find.byType(Switch),
      ),
    );
    await tester.pumpAndSettle();
    // The path and its hint both read tail.md, so take the one field.
    final file = find.widgetWithText(TextField, 'tail.md').first;
    await _scrollTo(tester, file);
    expect(
      bridge.agentEdits.single.tail,
      const api.AgentTailFile(path: 'tail.md', everyTurns: 10),
    );
    await tester.enterText(file, 'docs/tail.md');
    await tester.pump(const Duration(milliseconds: 700));
    await tester.pumpAndSettle();
    expect(
      bridge.agentEdits.last.tail,
      const api.AgentTailFile(path: 'docs/tail.md', everyTurns: 10),
    );
  });

  testWidgets(
    'duplicate and delete rejection leave the edited profile in place',
    (tester) async {
      final bridge = FakeBridge()
        ..agentEditor = const api.AgentEditor(
          revision: 3,
          id: 'reviewer',
          name: 'Reviewer',
          main: false,
          subagent: true,
          description: '',
          provider: '',
          model: '',
          thinking: '',
          instructions: '',
          icon: 'agent',
        );
      await pump(
        tester,
        AgentEditorPage(bridge: bridge, machineId: 'm', id: 'reviewer'),
      );
      bridge.failAgentSave = true;
      await tester.enterText(find.byType(TextField).first, 'My draft');
      // Let the typing autosave run and fail before the menu opens, so its
      // banner is up (and swiped away below) rather than landing on the menu.
      await tester.pump(const Duration(milliseconds: 700));
      await tester.pumpAndSettle();
      for (final action in ['Duplicate', 'Delete Reviewer']) {
        await dismissBanner(tester);
        await tester.tap(find.byTooltip('More actions'));
        await tester.pumpAndSettle();
        await tester.tap(find.text(action));
        await tester.pumpAndSettle();
        if (action == 'Delete Reviewer') {
          expect(find.text('Delete Reviewer?'), findsOneWidget);
          await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
          await tester.pumpAndSettle();
        }
        expect(banner, findsOneWidget);
        expect(find.text("Couldn't save this agent."), findsOneWidget);
        expect(find.textContaining('These settings changed.'), findsNothing);
        expect(find.text('My draft'), findsWidgets);
        await dismissBanner(tester);
      }
      expect(bridge.duplicatedAgents, isEmpty);
      expect(bridge.agentEdits, isEmpty);
      bridge.failAgentSave = false;
      await tester.tap(find.byTooltip('More actions'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Duplicate'));
      await tester.pumpAndSettle();
      // The typed name saves first, so the copy is of the page as it stands.
      expect(bridge.agentEdits.single.name, 'My draft');
      expect(bridge.duplicatedAgents.single, ('m', 'reviewer', 4));
    },
  );

  testWidgets('an agent that exists saves as you go', (tester) async {
    final bridge = FakeBridge()
      ..agentEditor = const api.AgentEditor(
        revision: 3,
        id: 'reviewer',
        name: 'Reviewer',
        main: false,
        subagent: true,
        description: '',
        provider: '',
        model: '',
        thinking: '',
        instructions: '',
        icon: 'agent',
      );
    await pump(
      tester,
      AgentEditorPage(bridge: bridge, machineId: 'm', id: 'reviewer'),
    );
    expect(find.text('Save'), findsNothing);
    expect(find.text('Cancel'), findsNothing);

    // A switch saves at once.
    await tester.tap(find.byType(Switch).first);
    await tester.pump();
    expect(bridge.agentEdits.single.main, isTrue);
    expect(bridge.agentEdits.single.revision, 3);
    await tester.pump();
    final mark = find.ancestor(
      of: find.text('Saved'),
      matching: find.byType(AnimatedOpacity),
    );
    expect(tester.widget<AnimatedOpacity>(mark).opacity, 1);

    // Typing saves after a pause, against the revision the last save gave.
    await tester.enterText(find.byType(TextField).first, 'Reviewer 2');
    await tester.pump(const Duration(milliseconds: 300));
    expect(bridge.agentEdits, hasLength(1));
    await tester.pump(const Duration(milliseconds: 400));
    await tester.pumpAndSettle();
    expect(bridge.agentEdits, hasLength(2));
    expect(bridge.agentEdits.last.name, 'Reviewer 2');
    expect(bridge.agentEdits.last.revision, 4);
    expect(find.text('Reviewer 2'), findsWidgets);

    // A blank name keeps the saved one while the rest still saves.
    await tester.enterText(find.byType(TextField).first, ' ');
    await tester.tap(find.byType(Switch).first);
    await tester.pumpAndSettle();
    expect(bridge.agentEdits.last.name, 'Reviewer 2');
    expect(bridge.agentEdits.last.main, isFalse);

    // Leaving the page keeps what was typed.
    await tester.enterText(find.byType(TextField).first, 'Reviewer 3');
    await tester.pumpWidget(const SizedBox());
    await tester.pump();
    expect(bridge.agentEdits.last.name, 'Reviewer 3');
  });

  testWidgets('a change made while a save runs saves right after it', (
    tester,
  ) async {
    final wait = Completer<void>();
    final bridge = FakeBridge()
      ..agentSaveWait = wait
      ..agentEditor = const api.AgentEditor(
        revision: 3,
        id: 'reviewer',
        name: 'Reviewer',
        main: false,
        subagent: true,
        description: '',
        provider: '',
        model: '',
        thinking: '',
        instructions: '',
        icon: 'agent',
      );
    await pump(
      tester,
      AgentEditorPage(bridge: bridge, machineId: 'm', id: 'reviewer'),
    );
    await tester.tap(find.byType(Switch).first);
    await tester.pump();
    await tester.tap(find.byType(Switch).at(1));
    await tester.pump();
    expect(bridge.agentEdits, isEmpty);
    bridge.agentSaveWait = null;
    wait.complete();
    await tester.pumpAndSettle();
    expect(bridge.agentEdits, hasLength(2));
    expect(bridge.agentEdits.last.revision, 4);
    expect(bridge.agentEdits.last.main, isTrue);
    expect(bridge.agentEdits.last.subagent, isFalse);
  });



  testWidgets('media model and privacy edits save the observed revision', (
    tester,
  ) async {
    final bridge = _MediaReadBridge()
      ..mediaPreferences = const api.MediaPreferences(
        revision: 9,
        selections: ['', '', '', '', ''],
        partial: false,
        allowProviderUpload: false,
        allowMicrophone: false,
        captureLimitSeconds: 60,
        autoplaySpeech: false,
        choices: [
          api.MediaModelChoice(
            kind: 0,
            label: 'Image model · Work',
            value: 'route-1',
            available: true,
          ),
          api.MediaModelChoice(
            kind: 3,
            label: 'Speech model',
            value: 'route-3',
            available: true,
          ),
        ],
      );
    await pump(tester, MediaVoicePage(bridge: bridge, machineId: 'm'));
    await tester.tap(find.byType(PhoneSettingsDropdown<String>).first);
    await tester.pumpAndSettle();
    await tester.tap(find.text('Image model · Work').last);
    await tester.pumpAndSettle();
    expect(find.text('Image model · Work'), findsOneWidget);
    // Reading replies aloud needs Speech on; its switch picks the first model.
    final speech = find.descendant(
      of: find.widgetWithText(PhoneSettingsDropdown<String>, 'Speech'),
      matching: find.byType(Switch),
    );
    await tester.ensureVisible(speech);
    await tester.pump();
    await tester.tap(speech);
    await tester.pumpAndSettle();
    expect(find.text('Speech model'), findsOneWidget);
    for (final label in [
      'Send media to the provider',
      'Use the microphone',
      'Read replies aloud',
    ]) {
      await tester.dragUntilVisible(
        find.text(label),
        find.byType(ListView),
        const Offset(0, -100),
      );
      final toggle = find.descendant(
        of: find.widgetWithText(SettingsSwitchRow, label),
        matching: find.byType(Switch),
      );
      await tester.ensureVisible(toggle);
      await tester.pump();
      await tester.tap(toggle);
      await tester.pumpAndSettle();
    }
    final limit = find.byKey(const ValueKey('recording-limit'));
    await tester.ensureVisible(limit);
    await tester.enterText(limit, '120');
    FocusManager.instance.primaryFocus?.unfocus();
    await tester.dragUntilVisible(
      find.text('Save'),
      find.byType(ListView),
      const Offset(0, -150),
    );
    await tester.ensureVisible(find.text('Save'));
    bridge.failMediaSave = true;
    await tester.tap(find.text('Save'));
    await tester.pumpAndSettle();
    expect(bridge.mediaSaves, isEmpty);
    expect(find.textContaining('These settings changed.'), findsNothing);
    expect(
      find.text("Couldn't save the media settings."),
      findsOneWidget,
    );
    expect(banner, findsOneWidget);
    await dismissBanner(tester);
    bridge
      ..failMediaSave = false
      ..rejectRead = true;
    await tester.ensureVisible(find.text('Save'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Save'));
    await tester.pumpAndSettle();
    final saved = bridge.mediaSaves.single;
    expect(saved.revision, 9);
    expect(saved.selections, ['route-1', '', '', 'route-3', '']);
    expect(saved.allowProviderUpload, isTrue);
    expect(saved.allowMicrophone, isTrue);
    expect(saved.captureLimitSeconds, 120);
    expect(saved.autoplaySpeech, isTrue);
    expect(banner, findsNothing);
    expect(find.text('Save'), findsNothing);
    bridge.rejectRead = false;
    await tester.pump(const Duration(seconds: 1));
    await tester.pumpAndSettle();
    expect(bridge.mediaSaves, hasLength(1));
    expect(banner, findsNothing);
    expect(tester.takeException(), isNull);
  });
}
