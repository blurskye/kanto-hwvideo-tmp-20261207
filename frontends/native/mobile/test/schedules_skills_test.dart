import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/bridge.dart' show AccessOptions;
import 'package:kanto/src/chat/pending_sends.dart';
import 'package:kanto/src/grabber_sheet.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/settings/schedule_editor.dart';
import 'package:kanto/src/settings/schedule_page.dart';
import 'package:kanto/src/settings/schedule_parts.dart';
import 'package:kanto/src/settings/scheduled_page.dart';
import 'package:kanto/src/settings/settings_widgets.dart';
import 'package:kanto/src/settings/skills_page.dart';
import 'package:kanto/src/theme.dart';

import 'support/banner.dart';
import 'support/fake_bridge.dart';
import 'support/golden_fonts.dart';

const _readError = 'Private machine detail';
const _pauseFailure = "Couldn't pause the schedule.";
const _removeFailure = "Couldn't delete the schedule.";
const _installFailure = "Couldn't install the skill.";
const _dailyTiming = {
  'kind': 'daily',
  'timezone': 'UTC',
  'hour': 9,
  'minute': 0,
  'ambiguous': 'earlier',
  'gap': 'skip',
};

/// A saved schedule on Sonnet · Work, as the machine lists it.
api.ScheduleRow _row(
  String id,
  String name, {
  int revision = 2,
  bool paused = false,
  int? nextAt,
  String? supportReason,
  Map<String, dynamic> timing = _dailyTiming,
}) => api.ScheduleRow(
  id: id,
  revision: revision,
  name: name,
  paused: paused,
  nextAt: nextAt,
  supportReason: supportReason,
  needsApproval: false,
  definition: jsonEncode({
    'name': name,
    'prompt': 'Read the notes',
    'project_directory_id': null,
    'bot_id': null,
    'agent_id': null,
    'selection': {
      'kind': 'direct',
      'provider_id': 'provider',
      'account_id': 'account',
      'model_id': 'model',
    },
    'timing': timing,
    'overlap': 'skip_while_active',
    'missed': {'kind': 'skip'},
    'approval': 'ask_each_time',
    'limits': {
      'model_attempts': 8,
      'tool_calls': 16,
      'parallel_workers': 2,
      'elapsed_seconds': 300,
    },
    'paused': paused,
  }),
);

final _schedule = _row('daily', 'Morning summary');
const _skill = api.PhoneSkillCopy(
  target: api.PhoneSkillTarget(
    name: 'review',
    scope: api.PhoneSkillScope.personal,
  ),
  description: 'Reviews changes',
  enabled: true,
  path: '/skills/review',
  precedence: 1,
  updatable: false,
  scopeLabel: 'Global',
);

class _FailingBridge extends FakeBridge {
  int scheduleReadFailures = 1, choiceReadFailures = 1, skillReadFailures = 1;
  bool rejectChanges = true, rejectPreview = false;
  final scheduleAttempts = <String>[];
  int previewAttempts = 0, installAttempts = 0, toggleAttempts = 0;
  String? scheduleRequest;
  Future<void>? installReply;
  final skillCursors = <String?>[];
  final skillScopes = <api.PhoneSkillListingScope>[];
  final skillPages = <String?, api.PhoneSkillPage>{};

  @override
  Future<api.ScheduleListPage> schedulesList(
    String machineId, {
    String? after,
  }) async {
    if (scheduleReadFailures > 0) {
      scheduleReadFailures--;
      throw StateError(_readError);
    }
    return super.schedulesList(machineId, after: after);
  }

  @override
  Future<String> poolForm(String machineId) async {
    if (choiceReadFailures-- > 0) throw StateError(_readError);
    return super.poolForm(machineId);
  }

  @override
  Future<void> setSchedulePaused({
    required String machineId,
    required String id,
    required int revision,
    required bool paused,
  }) async {
    scheduleAttempts.add(paused ? 'pause' : 'resume');
    if (rejectChanges) throw StateError(_readError);
    return super.setSchedulePaused(
      machineId: machineId,
      id: id,
      revision: revision,
      paused: paused,
    );
  }

  @override
  Future<void> removeSchedule({
    required String machineId,
    required String id,
    required int revision,
  }) async {
    scheduleAttempts.add('remove');
    throw StateError(_readError);
  }

  @override
  Future<api.ScheduleRow> saveSchedule(String machineId, String request) async {
    scheduleRequest = request;
    throw StateError(_readError);
  }

  @override
  Future<api.PhoneSkillPage> skillsList(
    String machineId, {
    api.PhoneSkillListingScope scope =
        const api.PhoneSkillListingScope.personal(),
    int limit = 100,
    String? cursor,
  }) async {
    if (skillReadFailures > 0) {
      skillReadFailures--;
      throw StateError(_readError);
    }
    skillCursors.add(cursor);
    skillScopes.add(scope);
    final page = skillPages.remove(cursor);
    if (page != null) return page;
    return super.skillsList(
      machineId,
      scope: scope,
      limit: limit,
      cursor: cursor,
    );
  }

  @override
  Future<void> setSkillEnabled({
    required String machineId,
    required String name,
    required bool enabled,
  }) async {
    toggleAttempts++;
    if (rejectChanges) throw StateError(_readError);
    return super.setSkillEnabled(
      machineId: machineId,
      name: name,
      enabled: enabled,
    );
  }

  @override
  Future<String> previewSkills(String machineId, String source) async {
    previewAttempts++;
    if (rejectPreview) throw StateError(_readError);
    return super.previewSkills(machineId, source);
  }

  @override
  Future<void> installSkill(String machineId, String request) async {
    installAttempts++;
    if (rejectChanges) throw StateError(_readError);
    await installReply;
    return super.installSkill(machineId, request);
  }
}

/// Two paired machines, each with its own schedules.
class _MachinesBridge extends FakeBridge {
  _MachinesBridge()
    : super(
        machines: const [
          api.MachineSummary(id: 'desk', label: 'Desk', isDefault: true),
          api.MachineSummary(id: 'laptop', label: 'Laptop', isDefault: false),
        ],
      );

  final perMachine = <String, List<api.ScheduleRow>>{};
  final pausedOn = <String>[];

  @override
  Future<api.ScheduleListPage> schedulesList(
    String machineId, {
    String? after,
  }) async => api.ScheduleListPage(schedules: perMachine[machineId] ?? []);

  @override
  Future<void> setSchedulePaused({
    required String machineId,
    required String id,
    required int revision,
    required bool paused,
  }) async => pausedOn.add(machineId);
}

Future<void> pump(WidgetTester tester, Widget page) async {
  await tester.pumpWidget(MaterialApp(home: page));
  await tester.pumpAndSettle();
}

/// Opens the schedule page's ⋯ menu and picks [action].
Future<void> _menu(WidgetTester tester, String action) async {
  await tester.tap(find.byTooltip('Schedule actions'));
  await tester.pumpAndSettle();
  await tester.tap(find.text(action));
  await tester.pumpAndSettle();
}

/// A listed schedule's on switch.
Finder _switchOf(String id) => find.descendant(
  of: find.byKey(ValueKey('schedule-$id')),
  matching: find.byType(Switch),
);

/// A phone-sized view, as the mock's phone frame.
void _phoneSize(WidgetTester tester) {
  tester.view.physicalSize = const Size(390, 844);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
}

/// A schedule form's typed field: name or prompt.
Finder _field(String name) => find.byKey(ValueKey('schedule-$name'));

/// Picks Sonnet on Work in the Model sheet.
Future<void> _chooseSonnet(WidgetTester tester) async {
  final model = find.text('Choose a model');
  // A field just typed into scrolls its caret on screen, and a list ignores
  // taps while it scrolls: let that finish first.
  await tester.pumpAndSettle();
  await tester.ensureVisible(model);
  await tester.pumpAndSettle();
  await tester.tap(model);
  await tester.pumpAndSettle();
  await tester.tap(find.text('Sonnet').last);
  await tester.pumpAndSettle();
}

/// Scheduled with [bridge]'s schedules, then [name]'s page.
Future<void> _openPage(WidgetTester tester, FakeBridge bridge, String name) async {
  await pump(
    tester,
    ScheduledPage(bridge: bridge, machineId: 'desk', pendingSends: PendingSends()),
  );
  await tester.tap(find.text(name));
  await tester.pumpAndSettle();
}

const _sonnetForm = {
  'accounts': [
    {
      'id': 'account',
      'label': 'Work',
      'provider_id': 'provider',
      'conversation_models': ['model'],
      'models': [
        {'id': 'model', 'label': 'Sonnet'},
      ],
    },
  ],
};

void main() {
  setUpAll(loadPhoneFonts);

  testWidgets('Scheduled lists one card per day, on first and soonest first', (
    tester,
  ) async {
    final now = DateTime.now();
    int at(int days, int hour) =>
        DateTime(now.year, now.month, now.day + days, hour, 1)
            .millisecondsSinceEpoch ~/
        1000;
    final bridge = FakeBridge()
      ..schedulesValue = [
        _row('late', 'Late check', nextAt: at(0, 23)),
        _row('weekly', 'Weekly pass', nextAt: at(3, 9)),
        _row('early', 'Early check', nextAt: at(0, 0)),
        _row('off', 'Old digest', paused: true),
        _row('nightly', 'Nightly build', nextAt: at(1, 2)),
      ];
    await pump(
      tester,
      ScheduledPage(bridge: bridge, machineId: 'desk', pendingSends: PendingSends()),
    );

    final heads = ['Today  2', 'Tomorrow  1', 'Later  1', 'Off  1'];
    for (final head in heads) {
      expect(find.text(head), findsOneWidget);
    }
    double top(Finder finder) => tester.getTopLeft(finder).dy;
    for (var index = 1; index < heads.length; index++) {
      expect(top(find.text(heads[index - 1])), lessThan(top(find.text(heads[index]))));
    }
    expect(top(find.text('Early check')), lessThan(top(find.text('Late check'))));
    expect(find.text('Today 0:01'), findsOneWidget);
    expect(find.text('Tomorrow 2:01'), findsOneWidget);
    // An off schedule says when it would run.
    expect(find.text('Every day 9:00'), findsOneWidget);
    // Only the last card ends in Add schedule.
    expect(find.text('Add schedule'), findsOneWidget);
    expect(top(find.text('Add schedule')), greaterThan(top(find.text('Old digest'))));
  });

  testWidgets('an empty Scheduled says so and offers Add schedule', (
    tester,
  ) async {
    await pump(
      tester,
      ScheduledPage(
        bridge: FakeBridge(),
        machineId: 'desk',
        pendingSends: PendingSends(),
      ),
    );
    expect(find.text('Nothing scheduled yet'), findsOneWidget);
    expect(find.text('Add schedule'), findsOneWidget);
    expect(find.byTooltip('Add schedule'), findsOneWidget);
  });

  testWidgets('Scheduled lists every machine, each head naming its machine', (
    tester,
  ) async {
    final bridge = _MachinesBridge()
      ..perMachine['desk'] = [_row('daily', 'Morning summary', paused: true)]
      ..perMachine['laptop'] = [_row('nightly', 'Nightly build', paused: true)];
    await pump(
      tester,
      ScheduledPage(bridge: bridge, machineId: 'desk', pendingSends: PendingSends()),
    );
    expect(find.text('Off · Desk  1'), findsOneWidget);
    expect(find.text('Off · Laptop  1'), findsOneWidget);
    expect(find.text('Morning summary'), findsOneWidget);
    expect(find.text('Nightly build'), findsOneWidget);
    // A schedule's switch saves on its own machine.
    await tester.tap(_switchOf('nightly'));
    await tester.pumpAndSettle();
    expect(bridge.pausedOn, ['laptop']);
    expect(find.text('Add schedule'), findsOneWidget);
  });

  testWidgets('schedule reads recover quietly and a rejected switch uses one '
      'toast', (tester) async {
    final bridge = _FailingBridge()
      ..schedulesValue = [
        _schedule,
        _row(
          'paused',
          'Evening summary',
          revision: 1,
          paused: true,
          supportReason: 'The selected pool is unavailable.',
        ),
      ];
    await pump(
      tester,
      ScheduledPage(bridge: bridge, machineId: 'desk', pendingSends: PendingSends()),
    );
    expect(find.textContaining(_readError), findsNothing);
    expect(find.text('Morning summary'), findsNothing);
    await tester.pump(const Duration(seconds: 1));
    await tester.pump();
    expect(find.text('Morning summary'), findsOneWidget);
    expect(find.text('Evening summary'), findsOneWidget);

    await tester.tap(_switchOf('daily'));
    await tester.pumpAndSettle();
    expect(find.text(_pauseFailure), findsOneWidget);
    expect(find.textContaining(_readError), findsNothing);
    await dismissBanner(tester);

    // One this machine can't run says why instead of turning on.
    await tester.tap(_switchOf('paused'));
    await tester.pumpAndSettle();
    expect(find.text('The selected pool is unavailable.'), findsOneWidget);
    expect(find.text(_pauseFailure), findsNothing);
    expect(bridge.scheduleAttempts, ['pause']);
  });

  testWidgets('a switch saves its revision and moves the schedule to Off', (
    tester,
  ) async {
    final now = DateTime.now();
    final bridge = FakeBridge()
      ..schedulesValue = [
        _row(
          'daily',
          'Morning summary',
          nextAt:
              DateTime(now.year, now.month, now.day + 1, 9)
                  .millisecondsSinceEpoch ~/
              1000,
        ),
      ];
    await pump(
      tester,
      ScheduledPage(bridge: bridge, machineId: 'desk', pendingSends: PendingSends()),
    );
    expect(find.text('Tomorrow  1'), findsOneWidget);
    await tester.tap(_switchOf('daily'));
    await tester.pumpAndSettle();

    expect(bridge.pauseChanges, [(id: 'daily', revision: 2, paused: true)]);
    expect(find.text('Off  1'), findsOneWidget);
    expect(tester.widget<Switch>(_switchOf('daily')).value, isFalse);
  });

  testWidgets('a schedule page shows its runs, and a run its report', (
    tester,
  ) async {
    final bridge = FakeBridge()..schedulesValue = [_schedule];
    await _openPage(tester, bridge, 'Morning summary');
    expect(find.text('History'), findsOneWidget);
    expect(find.text('Settings'), findsOneWidget);
    expect(find.text('Every day 9:00'), findsOneWidget);
    expect(find.text('No runs yet'), findsOneWidget);

    bridge.scheduleHistoryValue = const api.ScheduleHistoryPage(
      runs: [
        api.ScheduleRunRow(
          id: 'test-run',
          dueAt: 1795222800,
          outcome: 'Done',
          delivery: 'Unknown',
          manual: true,
          chatId: 4,
          summary: 'Two new papers, both on the list.',
          report: 'Two new papers look at sample-size bias.\n\nBoth are listed.',
        ),
        api.ScheduleRunRow(
          id: 'stopped',
          dueAt: 1795136400,
          outcome: 'Failed',
          delivery: 'Not sent',
          manual: false,
          reason: 'The source fetch timed out.',
        ),
      ],
    );
    await tester.drag(find.byType(ListView).first, const Offset(0, 350));
    await tester.pumpAndSettle();

    expect(find.text('No runs yet'), findsNothing);
    expect(find.textContaining('Test run · Delivery unknown'), findsOneWidget);
    // A run without a summary is named by how it ended, beside its chip.
    expect(find.text('Failed'), findsNWidgets(2));
    await tester.tap(find.text('Two new papers, both on the list.'));
    await tester.pumpAndSettle();
    expect(find.text('Delivery unknown · Test run'), findsOneWidget);
    expect(find.text('Report'), findsOneWidget);
    expect(find.text('Two new papers look at sample-size bias.'), findsOneWidget);
    expect(find.text('Both are listed.'), findsOneWidget);
    expect(find.text('Open run'), findsOneWidget);

    await tester.pageBack();
    await tester.pumpAndSettle();
    await tester.tap(find.text('Failed').first);
    await tester.pumpAndSettle();
    // What stopped it is its report; there is no chat to open.
    expect(find.text('The source fetch timed out.'), findsOneWidget);
    expect(find.text('Open run'), findsNothing);
  });

  testWidgets('Settings saves as you go against the revision each save '
      'returns', (tester) async {
    tester.view.physicalSize = const Size(390, 844);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);
    final bridge = FakeBridge()
      ..poolFormValue = jsonEncode(_sonnetForm)
      ..schedulesValue = [_schedule];
    await _openPage(tester, bridge, 'Morning summary');
    await tester.tap(find.text('Settings'));
    await tester.pumpAndSettle();
    // Opening the form saves nothing, and it has no Create or Save.
    expect(bridge.savedSchedules, isEmpty);
    expect(find.text('Create'), findsNothing);
    final name = _field('name');
    expect(tester.widget<TextField>(name).controller!.text, 'Morning summary');

    await tester.enterText(name, 'Morning digest');
    await tester.pump(const Duration(milliseconds: 500));
    expect(bridge.savedSchedules, isEmpty);
    await tester.pump(const Duration(milliseconds: 150));
    await tester.pump();
    final first = jsonDecode(bridge.savedSchedules.single);
    expect(first['id'], 'daily');
    expect(first['expected_revision'], 2);
    expect(first['definition']['name'], 'Morning digest');
    expect(first['definition']['prompt'], 'Read the notes');
    expect(first['definition']['selection']['account_id'], 'account');
    expect(first['definition']['timing'], _dailyTiming);
    final mark = tester.widget<AnimatedOpacity>(
      find.ancestor(of: find.text('Saved'), matching: find.byType(AnimatedOpacity)),
    );
    expect(mark.opacity, 1);
    // The hero follows the saved schedule.
    expect(find.text('Morning digest'), findsWidgets);

    // A choice saves at once, against the revision the last save returned.
    final on = find.descendant(
      of: find.widgetWithText(ScheduleLine, 'On'),
      matching: find.byType(Switch),
    );
    await tester.ensureVisible(on);
    await tester.pump();
    await tester.tap(on);
    await tester.pump();
    await tester.pump();
    final second = jsonDecode(bridge.savedSchedules.last);
    expect(bridge.savedSchedules, hasLength(2));
    expect(second['expected_revision'], 3);
    expect(second['definition']['paused'], isTrue);
    await tester.pump(const Duration(milliseconds: 1700));
    expect(
      tester
          .widget<AnimatedOpacity>(
            find.ancestor(
              of: find.text('Saved'),
              matching: find.byType(AnimatedOpacity),
            ),
          )
          .opacity,
      0,
    );

    await tester.pageBack();
    await tester.pumpAndSettle();
    expect(find.text('Morning digest'), findsOneWidget);
    expect(find.text('Off  1'), findsOneWidget);
  });

  testWidgets('a change made during a save saves next with its revision', (
    tester,
  ) async {
    final bridge = FakeBridge()
      ..poolFormValue = jsonEncode(_sonnetForm)
      ..schedulesValue = [_schedule];
    await _openPage(tester, bridge, 'Morning summary');
    await tester.tap(find.text('Settings'));
    await tester.pumpAndSettle();
    final wait = bridge.scheduleSaveWait = Completer<void>();
    final name = _field('name');
    await tester.enterText(name, 'Morning digest');
    await tester.pump(const Duration(milliseconds: 700));
    expect(bridge.savedSchedules, hasLength(1));
    await tester.enterText(name, 'Morning notes');
    await tester.pump(const Duration(milliseconds: 700));
    // The second waits for the first.
    expect(bridge.savedSchedules, hasLength(1));
    bridge.scheduleSaveWait = null;
    wait.complete();
    await tester.pump();
    await tester.pump();
    final saves = [for (final save in bridge.savedSchedules) jsonDecode(save)];
    expect(saves.map((save) => save['expected_revision']), [2, 3]);
    expect(saves.last['definition']['name'], 'Morning notes');
  });

  testWidgets('Pause in the page menu goes through the form', (tester) async {
    final bridge = FakeBridge()
      ..poolFormValue = jsonEncode(_sonnetForm)
      ..schedulesValue = [_schedule];
    await _openPage(tester, bridge, 'Morning summary');
    await _menu(tester, 'Pause');
    final saved = jsonDecode(bridge.savedSchedules.single);
    expect(saved['expected_revision'], 2);
    expect(saved['definition']['paused'], isTrue);
    expect(find.textContaining('Paused · Every day 9:00'), findsOneWidget);
    await tester.tap(find.byTooltip('Schedule actions'));
    await tester.pumpAndSettle();
    expect(find.text('Resume'), findsOneWidget);
  });

  testWidgets('deleting a schedule asks first and says so on Scheduled', (
    tester,
  ) async {
    final bridge = FakeBridge()..schedulesValue = [_schedule];
    await _openPage(tester, bridge, 'Morning summary');
    await _menu(tester, 'Delete schedule');
    expect(find.text('Delete schedule?'), findsOneWidget);
    expect(find.text('Upcoming runs stop. Past runs are kept.'), findsOneWidget);
    bridge.schedulesValue = [];
    await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
    await tester.pumpAndSettle();

    expect(bridge.removedSchedules.single, 'daily');
    expect(find.byType(SchedulePage), findsNothing);
    expect(find.text('Deleted Morning summary.'), findsOneWidget);
    expect(find.text('Nothing scheduled yet'), findsOneWidget);
  });

  testWidgets('a rejected delete stays on the page with one toast', (
    tester,
  ) async {
    final bridge = _FailingBridge()
      ..scheduleReadFailures = 0
      ..schedulesValue = [_schedule];
    await _openPage(tester, bridge, 'Morning summary');
    await _menu(tester, 'Delete schedule');
    await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
    await tester.pumpAndSettle();
    expect(find.text(_removeFailure), findsOneWidget);
    expect(find.byType(SchedulePage), findsOneWidget);
    expect(find.textContaining(_readError), findsNothing);
  });

  testWidgets('Run now retries with the same operation id', (tester) async {
    final bridge = FakeBridge()
      ..failRunsNow = 1
      ..schedulesValue = [_schedule];
    await _openPage(tester, bridge, 'Morning summary');

    await _menu(tester, 'Run now');
    expect(find.text("Couldn't run the schedule."), findsOneWidget);
    // The banner sits over the top bar; swipe it away like a person would.
    await dismissBanner(tester);
    await _menu(tester, 'Run now');
    expect(find.text("Couldn't run the schedule."), findsNothing);
    final runs = bridge.schedulesRunNow;
    expect(runs.map((run) => (run.id, run.revision)), [
      ('daily', 2),
      ('daily', 2),
    ]);
    // The unconfirmed start is retried, never started again under a new id.
    expect(runs.first.operationId, runs.last.operationId);
    expect(bridge.scheduleIdsIssued, 1);
  });

  testWidgets('Run now on a schedule this machine cannot run says why', (
    tester,
  ) async {
    final bridge = FakeBridge()
      ..schedulesValue = [
        _row(
          'stuck',
          'Evening summary',
          supportReason: 'The selected pool is unavailable.',
        ),
      ];
    await _openPage(tester, bridge, 'Evening summary');
    await _menu(tester, 'Run now');
    expect(find.text('The selected pool is unavailable.'), findsOneWidget);
    expect(bridge.schedulesRunNow, isEmpty);
  });

  testWidgets('a dashboard link opens its schedule\'s page', (tester) async {
    final bridge = FakeBridge()..schedulesValue = [_schedule];
    await pump(
      tester,
      ScheduledPage(
        bridge: bridge,
        machineId: 'desk',
        pendingSends: PendingSends(),
        openId: 'daily',
      ),
    );
    expect(find.byType(SchedulePage), findsOneWidget);
    await tester.pageBack();
    await tester.pumpAndSettle();
    // Coming back doesn't open it again.
    expect(find.byType(SchedulePage), findsNothing);
    expect(find.text('Morning summary'), findsOneWidget);
  });

  testWidgets(
    'schedule choices recover quietly and a rejected save keeps the draft',
    (tester) async {
      _phoneSize(tester);
      final bridge = _FailingBridge()..poolFormValue = jsonEncode(_sonnetForm);
      await tester.pumpWidget(
        MaterialApp(
          debugShowCheckedModeBanner: false,
          theme: kantoTheme(Brightness.dark),
          home: ScheduleEditor(bridge: bridge, machineId: 'desk'),
        ),
      );
      await tester.pumpAndSettle();
      expect(find.textContaining(_readError), findsNothing);
      expect(find.text('Name'), findsNothing);
      await tester.pump(const Duration(seconds: 1));
      await tester.pump();
      await tester.enterText(_field('name'), 'Morning summary');
      await tester.enterText(_field('prompt'), 'Read the notes');
      await _chooseSonnet(tester);
      // Each limit steps down its ladder.
      for (final label in const [
        'Model calls',
        'Tool calls',
        'Agents at once',
        'Time limit',
      ]) {
        final fewer = find.bySemanticsLabel('Fewer ${label.toLowerCase()}');
        await tester.ensureVisible(fewer);
        await tester.pump();
        await tester.tap(fewer);
        await tester.pump();
      }
      FocusManager.instance.primaryFocus?.unfocus();
      final save = find.text('Create');
      await tester.ensureVisible(save);
      await tester.pump();
      await tester.tap(save);
      await tester.pumpAndSettle();

      const line = "Couldn't save the schedule.";
      expect(find.text(line), findsOneWidget);
      expect(find.textContaining(_readError), findsNothing);
      expect(
        tester.widget<TextField>(_field('name')).controller!.text,
        'Morning summary',
      );
      final definition = jsonDecode(bridge.scheduleRequest!)['definition'];
      expect(definition['prompt'], 'Read the notes');
      expect(definition['selection']['account_id'], 'account');
      expect(definition['limits'], {
        'model_attempts': 6,
        'tool_calls': 12,
        'parallel_workers': 1,
        'elapsed_seconds': 120,
      });
      expect(definition['approval'], 'ask_each_time');
      expect(definition['timing']['kind'], 'daily');
      // A new schedule runs in this phone's own zone.
      expect(definition['timing']['timezone'], 'Europe/Berlin');
      expect(definition['workflow'], isNull);
      await expectLater(
        find.byType(MaterialApp),
        matchesGoldenFile('goldens/phone_schedule_save_dark.png'),
      );
      await dismissBanner(tester);
      final more = find.bySemanticsLabel('More time limit');
      await tester.ensureVisible(more);
      await tester.pump();
      await tester.tap(more);
      await tester.pump();
      expect(find.text(line), findsNothing);
      expect(
        find.descendant(
          of: find.byType(ScheduleStepper),
          matching: find.text('5 min'),
        ),
        findsOneWidget,
      );
    },
  );

  testWidgets('a new schedule says what is missing only after Create', (
    tester,
  ) async {
    _phoneSize(tester);
    final bridge = FakeBridge()..poolFormValue = jsonEncode(_sonnetForm);
    await pump(tester, ScheduleEditor(bridge: bridge, machineId: 'desk'));
    expect(find.text('Enter a name.'), findsNothing);
    expect(find.text('Choose a model.'), findsNothing);
    final create = find.text('Create');
    await tester.ensureVisible(create);
    await tester.pump();
    await tester.tap(create);
    await tester.pumpAndSettle();
    expect(find.text('Enter a name.'), findsOneWidget);
    expect(find.text('Enter a prompt.'), findsOneWidget);
    expect(find.text('Choose a model.'), findsOneWidget);
    expect(bridge.savedSchedules, isEmpty);
    await tester.enterText(_field('name'), 'Garden check');
    await tester.pump();
    expect(find.text('Enter a name.'), findsNothing);

    // Once needs a day; the Day row offers Today first.
    final once = find.text('Once');
    await tester.ensureVisible(once);
    await tester.pump();
    await tester.tap(once);
    await tester.pumpAndSettle();
    expect(find.text('Choose a day.'), findsOneWidget);
    await tester.tap(find.text('Day'));
    await tester.pumpAndSettle();
    expect(find.text('Today'), findsOneWidget);
    expect(find.text('Tomorrow'), findsOneWidget);
    await tester.tap(find.text('Tomorrow'));
    await tester.pumpAndSettle();
    expect(find.text('Choose a day.'), findsNothing);
    expect(
      find.descendant(
        of: find.byType(SchedulePickerRow),
        matching: find.text('Tomorrow'),
      ),
      findsOneWidget,
    );
  });

  testWidgets('the time sheet picks the hour on a wheel and a zone by city', (
    tester,
  ) async {
    _phoneSize(tester);
    final bridge = FakeBridge()..poolFormValue = jsonEncode(_sonnetForm);
    await pump(tester, ScheduleEditor(bridge: bridge, machineId: 'desk'));
    await tester.enterText(_field('name'), 'Garden check');
    await tester.enterText(_field('prompt'), 'Look at the beds');
    await _chooseSonnet(tester);
    // The zone row hides while the schedule runs in local time.
    expect(find.text('Time zone'), findsNothing);
    final time = find.text('9:00');
    await tester.ensureVisible(time);
    await tester.pump();
    await tester.tap(time);
    await tester.pumpAndSettle();
    final hours = find.byType(ScheduleWheel).first;
    await tester.tap(find.descendant(of: hours, matching: find.text('10')));
    await tester.pumpAndSettle();
    expect(find.text('Local'), findsOneWidget);

    await tester.tap(find.text('Time zone'));
    await tester.pumpAndSettle();
    expect(find.text('Local time'), findsOneWidget);
    await tester.enterText(find.byType(TextField).last, 'tok');
    await tester.pumpAndSettle();
    expect(find.text('Local time'), findsNothing);
    await tester.tap(find.text('Tokyo'));
    await tester.pumpAndSettle();
    // Back on the wheels, and the form behind shows the zone row.
    expect(find.text('Done'), findsOneWidget);
    expect(find.text('Tokyo'), findsNWidgets(2));
    await tester.tap(find.text('Done'));
    await tester.pumpAndSettle();
    expect(find.text('10:00'), findsOneWidget);
    expect(
      find.descendant(
        of: find.widgetWithText(SchedulePickerRow, 'Time zone'),
        matching: find.text('Tokyo'),
      ),
      findsOneWidget,
    );

    final create = find.text('Create');
    await tester.ensureVisible(create);
    await tester.pump();
    await tester.tap(create);
    await tester.pumpAndSettle();
    final timing = jsonDecode(bridge.savedSchedules.single)['definition']['timing'];
    expect(timing['hour'], 10);
    expect(timing['minute'], 0);
    expect(timing['timezone'], 'Asia/Tokyo');
  });

  testWidgets('After an event runs a saved workflow in a project', (
    tester,
  ) async {
    _phoneSize(tester);
    final bridge = FakeBridge()
      ..poolFormValue = jsonEncode(_sonnetForm)
      ..projectChoices = const [
        api.ProjectChoice(value: 'd:dir-1', label: 'Garden'),
      ]
      ..scheduleWorkflowsValue = const [
        api.ScheduleWorkflowRow(
          id: 'tidy',
          revision: 3,
          title: 'Nightly tidy',
          description: 'Sorts the notes',
        ),
      ];
    await pump(tester, ScheduleEditor(bridge: bridge, machineId: 'desk'));
    await tester.enterText(_field('name'), 'After work');
    await tester.enterText(_field('prompt'), 'Tidy up');
    await _chooseSonnet(tester);
    final event = find.text('After an event');
    await tester.ensureVisible(event);
    await tester.pump();
    await tester.tap(event);
    await tester.pumpAndSettle();
    // A workflow run starts its own chat, and has no clock.
    expect(find.text('Chat'), findsNothing);
    expect(find.text('Repeat'), findsNothing);
    expect(find.text('Chat finished'), findsOneWidget);

    final create = find.text('Create');
    await tester.ensureVisible(create);
    await tester.pump();
    await tester.tap(create);
    await tester.pumpAndSettle();
    expect(find.text('Choose a workflow.'), findsOneWidget);
    expect(find.text('Choose a project.'), findsOneWidget);
    expect(bridge.savedSchedules, isEmpty);

    await tester.ensureVisible(find.text('Workflow'));
    await tester.pump();
    await tester.tap(find.text('Workflow'));
    await tester.pumpAndSettle();
    expect(find.text('Sorts the notes'), findsOneWidget);
    await tester.tap(find.text('Nightly tidy'));
    await tester.pumpAndSettle();
    await tester.ensureVisible(find.text('Project'));
    await tester.pump();
    await tester.tap(find.text('Project'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Garden'));
    await tester.pumpAndSettle();
    await tester.ensureVisible(find.text('Chat failed'));
    await tester.pump();
    await tester.tap(find.text('Chat failed'));
    await tester.pumpAndSettle();
    expect(find.text('Choose a workflow.'), findsNothing);
    await tester.ensureVisible(create);
    await tester.pump();
    await tester.tap(create);
    await tester.pumpAndSettle();

    final definition = jsonDecode(bridge.savedSchedules.single)['definition'];
    expect(definition['timing'], {
      'kind': 'after_project_work',
      'outcomes': ['failed'],
    });
    expect(definition['workflow'], {
      'reference': {'id': 'tidy', 'revision': 3},
      'args': <String, dynamic>{},
    });
    expect(definition['project_directory_id'], 'dir-1');
    expect(definition['target_chat_id'], isNull);
  });

  testWidgets('some days and Run by itself save a weekly, unattended run', (
    tester,
  ) async {
    _phoneSize(tester);
    final bridge = FakeBridge()..poolFormValue = jsonEncode(_sonnetForm);
    await pump(
      tester,
      ScheduledPage(
        bridge: bridge,
        machineId: 'desk',
        pendingSends: PendingSends(),
      ),
    );
    await tester.tap(find.byTooltip('Add schedule'));
    await tester.pumpAndSettle();
    // A new schedule starts with the mock's limits.
    for (final start in const ['8', '16', '2', '5 min']) {
      final value = find.descendant(
        of: find.byType(ScheduleStepper),
        matching: find.text(start),
      );
      await tester.ensureVisible(value);
      expect(value, findsOneWidget);
    }
    await tester.enterText(_field('name'), 'Garden check');
    await tester.enterText(_field('prompt'), 'Look at the beds');
    await _chooseSonnet(tester);

    await tester.ensureVisible(find.text('Some days'));
    await tester.pump();
    await tester.tap(find.text('Some days'));
    await tester.pumpAndSettle();
    const names = [
      'sunday',
      'monday',
      'tuesday',
      'wednesday',
      'thursday',
      'friday',
      'saturday',
    ];
    final expected = {DateTime.now().weekday % 7};
    for (final (letter, day) in const [('W', 3), ('F', 5)]) {
      await tester.tap(find.text(letter));
      await tester.pump();
      if (!expected.remove(day)) expected.add(day);
    }

    final alone = find.text('Run by itself');
    await tester.ensureVisible(alone);
    await tester.pump();
    await tester.tap(alone);
    await tester.pumpAndSettle();
    expect(find.text('Always used when it runs by itself.'), findsOneWidget);
    final create = find.text('Create');
    await tester.ensureVisible(create);
    await tester.pump();
    await tester.tap(create);
    await tester.pumpAndSettle();

    final definition = jsonDecode(bridge.savedSchedules.single)['definition'];
    final timing = definition['timing'];
    expect(timing['kind'], 'weekly');
    expect(timing['days'], [
      for (var day = 0; day < 7; day++)
        if (expected.contains(day)) names[day],
    ]);
    expect(timing['hour'], 9);
    expect(definition['approval'], 'run_by_itself');
    expect(
      definition['access_scope'],
      bridge.accessOption(api.AccessChoice.autoReview).value,
    );
    expect(definition['paused'], isTrue);
    // A saved schedule goes back to the list, in its Off card.
    expect(find.byType(ScheduleEditor), findsNothing);
    expect(find.text('Garden check'), findsOneWidget);
    expect(find.text('Off  1'), findsOneWidget);
  });

  testWidgets(
    'skill cursor loops recover silently and a rejected toggle keeps the choice',
    (tester) async {
      final bridge = _FailingBridge()
        ..skillReadFailures = 0
        ..skillPages.addAll(const {
          null: api.PhoneSkillPage(entries: [], nextCursor: 'a'),
          'a': api.PhoneSkillPage(entries: [], nextCursor: 'b'),
          'b': api.PhoneSkillPage(entries: [_skill], nextCursor: 'a'),
        })
        ..skillsValue = [
          _skill,
          const api.PhoneSkillCopy(
            target: api.PhoneSkillTarget(
              name: 'summarize',
              scope: api.PhoneSkillScope.personal,
            ),
            description: 'Summarizes notes',
            enabled: false,
            path: '/skills/summarize',
            precedence: 1,
            updatable: false,
            scopeLabel: 'Global',
          ),
        ];
      await pump(tester, SkillsPage(bridge: bridge, machineId: 'desk'));
      expect(bridge.skillCursors, [null, 'a', 'b']);
      expect(find.text('review'), findsNothing);
      expect(find.bySemanticsLabel('Loading skills'), findsNothing);
      expect(find.text('Retrying skills…'), findsOneWidget);
      expect(find.text('Retry now'), findsOneWidget);
      expect(find.textContaining(_readError), findsNothing);
      await tester.pump(const Duration(seconds: 1));
      await tester.pump();
      expect(bridge.skillCursors, [null, 'a', 'b', null]);
      final tile = find.widgetWithText(SettingsSwitchRow, 'review');
      await tester.tap(find.descendant(of: tile, matching: find.byType(Switch)));
      await tester.pumpAndSettle();
      expect(
        find.text("Couldn't turn the skill off."),
        findsOneWidget,
      );
      expect(find.textContaining(_readError), findsNothing);
      expect(tester.widget<SettingsSwitchRow>(tile).value, isTrue);
      final offTile = find.widgetWithText(SettingsSwitchRow, 'summarize');
      await tester.tap(
        find.descendant(of: offTile, matching: find.byType(Switch)),
      );
      await tester.pumpAndSettle();
      expect(
        find.text("Couldn't turn the skill on."),
        findsOneWidget,
      );
      expect(tester.widget<SettingsSwitchRow>(offTile).value, isFalse);
      expect(bridge.toggleAttempts, 2);
    },
  );

  testWidgets('preview and install rejections keep the source and review', (
    tester,
  ) async {
    final bridge = _FailingBridge()
      ..rejectPreview = true
      ..skillReadFailures = 0
      ..skillsValue = [_skill]
      ..skillPreviews =
          '[{"name":"review","description":"Review changes","has_scripts":false,"files":[],"total_files":0,"instructions":"Review carefully"}]';
    await pump(tester, SkillsPage(bridge: bridge, machineId: 'desk'));
    await tester.tap(find.text('Add skill'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('From folder…'));
    await tester.pumpAndSettle();
    expect(find.text('Install from folder'), findsOneWidget);
    const source = '/skills/review';
    await tester.enterText(find.byType(TextField), source);
    await tester.pump();
    final preview = find.text('Preview');
    await tester.tap(preview);
    await tester.pumpAndSettle();
    const previewFailure = "Couldn't preview the skill.";
    expect(find.text(previewFailure), findsOneWidget);
    expect(find.text(source), findsOneWidget);

    await dismissBanner(tester);
    bridge.rejectPreview = false;
    await tester.tap(preview);
    await tester.pumpAndSettle();
    expect(find.text(previewFailure), findsNothing);
    bridge.rejectPreview = true;
    await tester.tap(preview);
    await tester.pumpAndSettle();
    expect(find.text(previewFailure), findsOneWidget);
    expect(find.text('Review carefully'), findsOneWidget);
    final install = find.widgetWithText(PhoneSheetAction, 'Install');
    await tester.tap(install);
    await tester.pumpAndSettle();
    expect(find.text(previewFailure), findsNothing);
    expect(find.text(_installFailure), findsOneWidget);
    expect(find.textContaining(_readError), findsNothing);
    expect(find.text('Review carefully'), findsOneWidget);
    expect(find.text(source), findsOneWidget);

    bridge
      ..rejectChanges = false
      ..skillReadFailures = 1;
    await dismissBanner(tester);
    await tester.tap(install);
    await tester.pumpAndSettle();
    expect(find.byType(TextField), findsNothing);
    expect(find.text(_installFailure), findsNothing);
    expect(find.text('review'), findsOneWidget);
    await tester.pump(const Duration(seconds: 1));
    expect(bridge.previewAttempts, 3);
    expect(bridge.installAttempts, 2);
    expect(bridge.installedSkills, hasLength(1));
    expect(jsonDecode(bridge.installedSkills.single)['scope'], 'personal');
    expect(find.text('Installed for you.'), findsOneWidget);
  });

  testWidgets('skills on later pages keep their scopes and can be turned off', (
    tester,
  ) async {
    final bridge = _FailingBridge()
      ..rejectChanges = false
      ..skillReadFailures = 0
      ..skillPages[null] = const api.PhoneSkillPage(
        entries: [],
        nextCursor: 'next',
      )
      ..botProjectsValue = [
        const api.ProjectChoice(value: 'directory-7', label: 'Garden'),
      ]
      ..skillsValue = [_skill];
    await pump(tester, SkillsPage(bridge: bridge, machineId: 'desk'));

    expect(bridge.skillCursors, [null, 'next']);
    expect(find.text('review'), findsOneWidget);
    expect(find.text('Reviews changes'), findsOneWidget);

    bridge.skillsValue = [
      const api.PhoneSkillCopy(
        target: api.PhoneSkillTarget(
          name: 'review',
          scope: api.PhoneSkillScope.project,
          projectDirectoryId: 'directory-7',
        ),
        description: 'Reviews changes',
        enabled: true,
        path: '/garden/.agents/skills/review',
        precedence: 0,
        updatable: false,
        scopeLabel: 'This project',
      ),
      _skill,
    ];
    await tester.tap(find.text('Garden'));
    await tester.pumpAndSettle();
    // Yours and the project's copy, which replaces yours there.
    expect(find.widgetWithText(SettingsSwitchRow, 'review'), findsNWidgets(2));
    expect(
      find.text('Replaces your personal skill · Reviews changes'),
      findsOneWidget,
    );

    await tester.tap(
      find
          .descendant(
            of: find.widgetWithText(SettingsSwitchRow, 'review'),
            matching: find.byType(Switch),
          )
          .first,
    );
    await tester.pumpAndSettle();

    expect(bridge.skillChanges.single.name, 'review');
    expect(bridge.skillChanges.single.enabled, isFalse);
  });
  testWidgets('skill install sends the chosen authorized project directory', (
    tester,
  ) async {
    final reply = Completer<void>();
    final bridge = _FailingBridge()
      ..skillReadFailures = 0
      ..rejectChanges = false
      ..installReply = reply.future
      ..botProjectsValue = [
        const api.ProjectChoice(value: 'directory-7', label: 'Garden'),
      ]
      ..skillPreviews =
          '[{"name":"review","description":"Review changes","has_scripts":false,"files":[],"total_files":0,"instructions":"Review carefully"}]';
    await pump(tester, SkillsPage(bridge: bridge, machineId: 'desk'));
    await tester.tap(find.text('Add skill'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('From folder…'));
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextField), '/skills/review');
    await tester.pump();
    await tester.tap(find.text('Preview'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Install to'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Garden').last);
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(PhoneSheetAction, 'Install'));
    await tester.pumpAndSettle();
    expect(bridge.installAttempts, 1);
    await tester.binding.handlePopRoute();
    await tester.pumpAndSettle();
    expect(find.byType(TextField), findsOneWidget);
    await tester.tapAt(const Offset(12, 12));
    await tester.pumpAndSettle();
    expect(find.byType(TextField), findsOneWidget);

    expect(bridge.skillCursors, [null]);
    reply.complete();
    await tester.pumpAndSettle();
    expect(find.byType(TextField), findsNothing);
    expect(bridge.skillCursors, [null, null]);
    expect(bridge.skillScopes, const [
      api.PhoneSkillListingScope.personal(),
      api.PhoneSkillListingScope.project(directoryId: 'directory-7'),
    ]);
    expect(find.text('No skills yet'), findsNWidgets(2));
    expect(jsonDecode(bridge.installedSkills.single), {
      'source': '/skills/review',
      'name': 'review',
      'scope': 'project',
      'project_directory_id': 'directory-7',
    });
    // The Garden chip is picked and its group shows.
    expect(find.text('Garden'), findsNWidgets(2));

    bridge.botProjectsValue = const [];
    await tester
        .widget<RefreshIndicator>(find.byType(RefreshIndicator))
        .onRefresh();
    await tester.pumpAndSettle();
    expect(find.text('Yours'), findsOneWidget);
    expect(find.text('Garden'), findsNothing);
  });

  testWidgets(
    'git install requires a current preview and sends its commit',
    (tester) async {
      const source = 'https://github.com/owner/skills.git';
      const commit = '0123456789abcdef0123456789abcdef01234567';
      final bridge = FakeBridge()
        ..skillPreviews =
            '[{"name":"review","git_commit":"$commit","description":"Review changes",'
            '"has_scripts":false,"files":[{"path":"SKILL.md","bytes":20}],'
            '"total_files":1,"instructions":"Review carefully"}]';
      await pump(tester, SkillsPage(bridge: bridge, machineId: 'desk'));
      expect(find.byType(TextField), findsNothing);
      await tester.tap(find.text('Add skill'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('From git URL…'));
      await tester.pumpAndSettle();
      await tester.enterText(find.byType(TextField), source);
      await tester.pump();
      final install = find.widgetWithText(PhoneSheetAction, 'Install');
      await tester.tap(install);
      expect(bridge.installedSkills, isEmpty);
      await tester.tap(find.text('Preview'));
      await tester.pumpAndSettle();
      expect(find.text('Files · 1'), findsOneWidget);
      expect(find.text('Review carefully'), findsOneWidget);
      await tester.enterText(
        find.byType(TextField),
        'https://github.com/other/skills.git',
      );
      await tester.pump();
      expect(find.text('Review carefully'), findsNothing);
      await tester.tap(install);
      expect(bridge.installedSkills, isEmpty);
      // A tap outside closes the sheet.
      await tester.tapAt(const Offset(10, 10));
      await tester.pumpAndSettle();
      expect(find.byType(TextField), findsNothing);
      expect(bridge.installedSkills, isEmpty);

      await tester.tap(find.text('Add skill'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('From git URL…'));
      await tester.pumpAndSettle();
      await tester.enterText(find.byType(TextField), source);
      await tester.pump();
      await tester.tap(find.text('Preview'));
      await tester.pumpAndSettle();
      await tester.tap(install);
      await tester.pumpAndSettle();
      expect(jsonDecode(bridge.installedSkills.single), {
        'source': source,
        'name': 'review',
        'git_commit': commit,
        'scope': 'personal',
        'project_directory_id': null,
      });
    },
  );
}
