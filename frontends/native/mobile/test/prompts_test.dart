import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/settings/phone_settings_detail.dart';
import 'package:kanto/src/settings/prompt_stack.dart';
import 'package:kanto/src/settings/prompts_page.dart';

import 'support/fake_bridge.dart';

const _atlas = api.PhoneStackOwner.agent(id: 'atlas');

const _own = api.PhonePromptBlock(
  id: 'own',
  part_: api.PhonePromptPart.system,
  on_: true,
  content: api.PhoneBlockContent.own(),
);

const _terse = api.PhonePromptBlock(
  id: 'b1',
  part_: api.PhonePromptPart.system,
  on_: true,
  content: api.PhoneBlockContent.linked(promptId: 'terse'),
);

const _main = api.AgentChoice(
  id: 'main',
  name: 'Main',
  isMainAgent: true,
  isSubagent: false,
  defaultEffort: '',
  defaultEffortLabel: '',
);

Future<void> _pump(WidgetTester tester, Widget page) async {
  tester.view.physicalSize = const Size(390, 844);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  await tester.pumpWidget(MaterialApp(home: page));
  await tester.pumpAndSettle();
}

/// Atlas's stack on its own, as the agent editor shows it.
Future<void> _stack(WidgetTester tester, FakeBridge bridge) async {
  final own = TextEditingController(text: 'Plan before acting.');
  addTearDown(own.dispose);
  await _pump(
    tester,
    Scaffold(
      body: ListView(
        children: [
          PromptStackSection(
            bridge: bridge,
            machineId: 'm',
            owner: _atlas,
            ownerName: 'Atlas',
            own: own,
            onOwnChanged: () {},
          ),
        ],
      ),
    ),
  );
}

FakeBridge _withStack(List<api.PhonePromptBlock> blocks) {
  final bridge = FakeBridge()..agentChoices = const [_main];
  bridge.promptStacks[_atlas] = api.PhonePromptStack(
    revision: 1,
    ownerText: 'Plan before acting.',
    blocks: blocks,
    remindEvery: 1,
  );
  return bridge;
}

Finder _switchIn(String title) => find.descendant(
  of: find.ancestor(
    of: find.text(title),
    matching: find.byType(PhoneSettingsTile),
  ),
  matching: find.byType(PhoneSettingsSwitch),
);

void main() {
  testWidgets('the library says who uses each prompt and adds new ones', (
    tester,
  ) async {
    final bridge = FakeBridge()
      ..promptUses = const [
        api.PhonePromptUse(
          owner: _atlas,
          ownerName: 'Atlas',
          promptId: 'terse',
          part_: api.PhonePromptPart.system,
          on_: true,
          mode: api.PhonePromptUseMode.linked,
        ),
      ];
    await _pump(tester, PromptsPage(bridge: bridge, machineId: 'm'));
    expect(find.text('Terse replies'), findsOneWidget);
    expect(find.text('Used by Atlas'), findsOneWidget);
    expect(find.text('Every agent and bot'), findsOneWidget);

    await tester.tap(find.text('New prompt'));
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextField).first, 'Cite sources');
    await tester.enterText(find.byType(TextField).at(1), 'Link every claim.');
    await tester.pump();
    await tester.tap(find.text('Add prompt'));
    await tester.pumpAndSettle();
    final added = bridge.librarySaves.single;
    expect(added.name, 'Cite sources');
    expect(added.body, 'Link every claim.');
    expect(added.part_, api.PhonePromptPart.system);
    expect(added.everyone, isEmpty);
    expect(find.text('Add prompt'), findsNothing);
    expect(find.text('Cite sources'), findsWidgets);
  });

  testWidgets('a prompt saves switches at once and words after a pause', (
    tester,
  ) async {
    final bridge = FakeBridge();
    await _pump(tester, PromptsPage(bridge: bridge, machineId: 'm'));
    await tester.tap(find.text('Terse replies'));
    await tester.pumpAndSettle();

    await tester.tap(_switchIn('In the system prompt'));
    await tester.pumpAndSettle();
    expect(bridge.librarySaves.single.everyone, [api.PhonePromptPart.system]);

    await tester.enterText(find.byType(TextField).at(1), 'Be brief.');
    await tester.pump(const Duration(milliseconds: 300));
    expect(bridge.librarySaves, hasLength(1));
    await tester.pump(const Duration(milliseconds: 400));
    await tester.pumpAndSettle();
    expect(bridge.librarySaves.last.body, 'Be brief.');
    expect(bridge.librarySaves.last.everyone, [api.PhonePromptPart.system]);
  });

  testWidgets('deleting a prompt says who loses it', (tester) async {
    final bridge = FakeBridge()
      ..promptUses = const [
        api.PhonePromptUse(
          owner: _atlas,
          ownerName: 'Atlas',
          promptId: 'terse',
          part_: api.PhonePromptPart.system,
          on_: true,
          mode: api.PhonePromptUseMode.linked,
        ),
      ];
    await _pump(tester, PromptsPage(bridge: bridge, machineId: 'm'));
    await tester.tap(find.text('Terse replies'));
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('More actions'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Delete Terse replies'));
    await tester.pumpAndSettle();
    expect(find.text('Delete Terse replies?'), findsOneWidget);
    expect(
      find.text('It goes from Atlas. Copies stay as written text.'),
      findsOneWidget,
    );
    await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
    await tester.pumpAndSettle();
    expect(bridge.libraryDeletes, ['terse']);
    expect(find.text('Terse replies'), findsNothing);
    expect(find.text('New prompt'), findsOneWidget);
  });

  testWidgets('a stack switch saves, and a change elsewhere is kept', (
    tester,
  ) async {
    final bridge = _withStack(const [_own, _terse])..stackConflicts = 1;
    await _stack(tester, bridge);
    expect(find.text('Instructions  2 on'), findsOneWidget);
    expect(find.text('Plan before acting.'), findsOneWidget);
    expect(find.text('No reminders yet'), findsOneWidget);

    await tester.tap(_switchIn('Terse replies'));
    await tester.pumpAndSettle();
    final (owner, saved) = bridge.stackSaves.single;
    expect(owner, _atlas);
    expect(saved.blocks.map((block) => (block.id, block.on_)), [
      ('own', true),
      ('b1', false),
    ]);
    expect(find.text('Instructions  1 on'), findsOneWidget);
    expect(find.textContaining('changed elsewhere'), findsNothing);
  });

  testWidgets('library prompts add linked or as a copy', (tester) async {
    final bridge = _withStack(const [_own]);
    await _stack(tester, bridge);

    Future<void> pick() async {
      await tester.tap(find.text('Add prompt').first);
      await tester.pumpAndSettle();
      await tester.tap(find.text('From library…'));
      await tester.pumpAndSettle();
    }

    await pick();
    expect(find.text('Kanto'), findsNothing);
    await tester.tap(find.text('Terse replies'));
    await tester.pumpAndSettle();
    final linked = bridge.stackSaves.last.$2.blocks.last;
    expect(linked.part_, api.PhonePromptPart.system);
    expect(
      linked.content,
      const api.PhoneBlockContent.linked(promptId: 'terse'),
    );

    await pick();
    expect(find.text('Added'), findsOneWidget);
    await tester.tap(find.byTooltip('Add Compaction as a copy'));
    await tester.pumpAndSettle();
    final copy = bridge.stackSaves.last.$2.blocks.last;
    expect(
      copy.content,
      const api.PhoneBlockContent.copy(
        promptId: 'kanto-compaction',
        body: 'Keep the goal, the decisions and the open work.',
      ),
    );
    expect(bridge.stackSaves, hasLength(2));
  });

  testWidgets('Copy to… adds the block to another agent', (tester) async {
    final bridge = _withStack(const [_own, _terse]);
    await _stack(tester, bridge);
    await tester.tap(find.text('Terse replies'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Copy to…'));
    await tester.pumpAndSettle();
    expect(find.text('Agents'), findsOneWidget);
    await tester.tap(find.text('Main'));
    await tester.pumpAndSettle();
    final (owner, saved) = bridge.stackSaves.single;
    expect(owner, const api.PhoneStackOwner.agent(id: 'main'));
    expect(
      saved.blocks.last.content,
      const api.PhoneBlockContent.linked(promptId: 'terse'),
    );
    expect(find.text('Copied to Main.'), findsOneWidget);
  });

  testWidgets('Full prompt shows what the model gets', (tester) async {
    final bridge = _withStack(const [_own])
      ..promptPreviewValue = const api.PhonePromptPreview(
        system: 'Be brief.',
        reminder: '',
        remindEvery: 1,
      );
    await _stack(tester, bridge);
    await tester.tap(find.text('Full prompt'));
    await tester.pumpAndSettle();
    expect(find.text('Atlas · about 3 tokens'), findsOneWidget);
    expect(find.text('Be brief.'), findsOneWidget);
    await tester.tap(find.text('Reminder prompt'));
    await tester.pumpAndSettle();
    expect(find.text('No reminders.'), findsOneWidget);
  });
}
