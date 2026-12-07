import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/settings/projects_page.dart';
import 'package:kanto/src/settings/settings_screen.dart';
import 'package:kanto/src/sidebar/relative_time.dart';

import 'support/fake_bridge.dart';

const _kanto = api.ProjectChoice(
  value: 'p:7',
  label: 'Kanto',
  projectId: 7,
  directoryId: 'dir-7',
  path: '~/projects/kanto',
);

const _notes = api.ProjectChoice(
  value: 'p:8',
  label: 'Notes',
  projectId: 8,
  directoryId: 'dir-8',
  path: '~/notes',
);

api.ChatSummary _chat(int id, {int? ago, bool running = false}) =>
    api.ChatSummary(
      unread: 0,
      id: id,
      title: 'Chat $id',
      botIds: const [],
      runningRunId: running ? 'run-$id' : null,
      updatedAt: ago == null ? null : nowSeconds() - ago,
    );

FakeBridge _bridge({List<api.ChatSummary> chats = const []}) =>
    FakeBridge(
        groups: [
          api.ProjectGroup(projectId: 7, title: 'Kanto', chats: chats),
          api.ProjectGroup(
            projectId: 8,
            title: 'Notes',
            chats: [_chat(99, ago: 60)],
          ),
        ],
      )
      ..projectChoices = const [
        _kanto,
        _notes,
        api.ProjectChoice(value: 'd:/tmp', label: 'tmp', path: '/tmp'),
      ];

const _noProjects = api.BotProjects(
  rows: [],
  anyProject: false,
);

const _gardener = api.BotInfo(
  id: 'gardener',
  name: 'Gardener',
  icon: '',
  avatarSeed: 'gardener',
  instructions: '',
  agentId: 'main',
  provider: 'deepseek',
  model: 'flash',
  effort: 'low',
  tag: '',
  browser: false,
  engine: api.BotEngine.host(),
  askFirst: [],
  secrets: [],
  projects: _noProjects,
  revision: 1,
);

const _madeKanto = api.ProjectChoice(
  value: 'p:7',
  label: 'Kanto',
  projectId: 7,
  directoryId: 'dir-7',
  path: '~/projects/kanto',
  madeBy: 'gardener',
);

api.SecretRow _yourSecret(String id, String name) => api.SecretRow(
  name: name,
  state: 'Configured',
  id: id,
  revision: 3,
  definition: '{"name":"$name"}',
);

final _opened = <int>[];
var _schedules = 0;

Future<void> _pumpList(WidgetTester tester, FakeBridge bridge) async {
  tester.view.physicalSize = const Size(390, 844);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  _opened.clear();
  _schedules = 0;
  await tester.pumpWidget(
    MaterialApp(
      home: ProjectsPage(
        bridge: bridge,
        machineId: 'm',
        onOpenChat: (chat) => _opened.add(chat.id),
        onOpenSchedules: () => _schedules++,
      ),
    ),
  );
  await tester.pumpAndSettle();
}

/// The page's own list; the name and path fields scroll too.
Future<void> _scrollTo(WidgetTester tester, Finder finder) =>
    tester.scrollUntilVisible(
      finder,
      200,
      scrollable: find.byType(Scrollable).first,
    );

Future<void> _openKanto(WidgetTester tester) async {
  await tester.tap(find.text('Kanto'));
  await tester.pumpAndSettle();
}

void main() {
  testWidgets('the list shows saved projects with their folders', (
    tester,
  ) async {
    await _pumpList(tester, _bridge());

    expect(find.text('Kanto'), findsOneWidget);
    expect(find.text('~/projects/kanto'), findsOneWidget);
    expect(find.text('Notes'), findsOneWidget);
    // A folder opened without saving it is not a project.
    expect(find.text('tmp'), findsNothing);
    expect(find.text('Add project'), findsOneWidget);
  });

  testWidgets('an empty machine says so and Add project creates one', (
    tester,
  ) async {
    final bridge = FakeBridge();
    await _pumpList(tester, bridge);
    expect(find.text('No projects yet'), findsOneWidget);

    await tester.tap(find.text('Add project'));
    await tester.pumpAndSettle();
    expect(find.text('Create project'), findsOneWidget);
    await tester.enterText(find.byType(TextField).last, 'Garden');
    await tester.tap(find.text('Create'));
    await tester.pumpAndSettle();
    expect(bridge.createdProjects, ['Garden']);
  });

  testWidgets('a failed create is one toast', (tester) async {
    final bridge = FakeBridge()..createProjectError = StateError('private');
    await _pumpList(tester, bridge);
    await tester.tap(find.text('Add project'));
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextField).last, 'Garden');
    await tester.tap(find.text('Create'));
    await tester.pumpAndSettle();

    expect(find.text("Couldn't save the project."), findsOneWidget);
    expect(find.textContaining('private'), findsNothing);
  });

  testWidgets('the detail shows the folder, chats newest first and secrets', (
    tester,
  ) async {
    final chats = [_chat(1, ago: 3 * 86400), _chat(2, ago: 120)];
    final bridge = _bridge(chats: chats)
      ..secretsValue = [
        api.SecretRow(
          name: 'GITHUB_TOKEN',
          state: 'Configured',
          id: 'gh',
          revision: 1,
          definition: '{"name":"GITHUB_TOKEN","owner":{"kind":"project","id":"dir-7"}}',
        ),
      ];
    await _pumpList(tester, bridge);
    await _openKanto(tester);

    expect(find.text('Project'), findsOneWidget);
    expect(find.text('Path'), findsOneWidget);
    expect(find.text('~/projects/kanto'), findsOneWidget);
    expect(find.text('Chats  2'), findsOneWidget);
    expect(
      tester.getTopLeft(find.text('Chat 2')).dy,
      lessThan(tester.getTopLeft(find.text('Chat 1')).dy),
    );
    expect(find.text('2m ago'), findsOneWidget);
    expect(find.text('3d ago'), findsOneWidget);
    // Chats of other projects stay out.
    expect(find.text('Chat 99'), findsNothing);
    expect(bridge.projectSecretReads, ['dir-7']);
    await _scrollTo(tester, find.text('GITHUB_TOKEN'));
    expect(find.text('Token · Only this project'), findsOneWidget);

    await tester.tap(find.text('Chat 2'));
    await tester.pumpAndSettle();
    expect(_opened, [2]);
  });

  testWidgets('six chats show, then Show all', (tester) async {
    await _pumpList(
      tester,
      _bridge(chats: [for (var i = 1; i <= 8; i++) _chat(i, ago: i * 60)]),
    );
    await _openKanto(tester);

    expect(find.text('Chat 6'), findsOneWidget);
    expect(find.text('Chat 7'), findsNothing);
    await _scrollTo(tester, find.text('Show all 8'));
    await tester.tap(find.text('Show all 8'));
    await tester.pumpAndSettle();
    expect(find.text('Chat 8'), findsOneWidget);
    expect(find.text('Show less'), findsOneWidget);
  });

  testWidgets('the name saves after a pause against the shown name', (
    tester,
  ) async {
    final bridge = _bridge();
    await _pumpList(tester, bridge);
    await _openKanto(tester);

    await tester.enterText(find.byType(TextField).first, 'Kanto app');
    await tester.pump(const Duration(milliseconds: 700));
    await tester.pumpAndSettle();
    expect(bridge.projectRenames, [
      (projectId: 7, expectedTitle: 'Kanto', title: 'Kanto app'),
    ]);
    expect(find.text('Kanto app'), findsWidgets);
  });

  testWidgets('a failed rename puts the name back with one toast', (
    tester,
  ) async {
    final bridge = _bridge()..projectRenameError = StateError('private');
    await _pumpList(tester, bridge);
    await _openKanto(tester);

    await tester.enterText(find.byType(TextField).first, 'Other');
    await tester.pump(const Duration(milliseconds: 700));
    await tester.pumpAndSettle();
    expect(find.text("Couldn't rename the project."), findsOneWidget);
    expect(
      tester.widget<TextField>(find.byType(TextField).first).controller!.text,
      'Kanto',
    );
    expect(find.textContaining('private'), findsNothing);
  });

  testWidgets('Remove project asks, forgets it and goes back to the list', (
    tester,
  ) async {
    final bridge = _bridge();
    await _pumpList(tester, bridge);
    await _openKanto(tester);

    await tester.tap(find.byTooltip('More'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Remove project'));
    await tester.pumpAndSettle();
    expect(find.text('Remove Kanto?'), findsOneWidget);
    expect(
      find.text('Its chats and files stay. It leaves this list.'),
      findsOneWidget,
    );
    await tester.tap(find.text('Remove'));
    await tester.pumpAndSettle();

    expect(bridge.forgottenProjects, [7]);
    expect(find.byType(ProjectDetailPage), findsNothing);
    expect(find.text('Kanto'), findsNothing);
    expect(find.text('Notes'), findsOneWidget);
  });

  testWidgets('a busy chat holds the project', (tester) async {
    await _pumpList(tester, _bridge(chats: [_chat(1, running: true)]));
    // A running chat's mark keeps spinning, so the page never settles.
    await tester.tap(find.text('Kanto'));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 600));

    expect(find.byTooltip('More'), findsNothing);
    expect(find.text('Running'), findsOneWidget);
    await _scrollTo(
      tester,
      find.text("This chat is busy, so the project can't be removed right now."),
    );
  });

  testWidgets('a project a bot made says so in the list and on its page', (
    tester,
  ) async {
    final bridge = _bridge()
      ..bots = [_gardener]
      ..projectChoices = const [_madeKanto, _notes];
    await _pumpList(tester, bridge);

    expect(find.text('Made by Gardener · ~/projects/kanto'), findsOneWidget);
    expect(find.text('~/notes'), findsOneWidget);

    await _openKanto(tester);
    expect(find.text('Made by Gardener'), findsOneWidget);
    expect(find.text('Project'), findsNothing);
  });

  testWidgets('the folder moves after a pause against the shown path', (
    tester,
  ) async {
    final bridge = _bridge();
    await _pumpList(tester, bridge);
    await _openKanto(tester);

    final path = find.widgetWithText(TextField, '~/projects/kanto');
    await tester.enterText(path, '~/code/kanto');
    await tester.pump(const Duration(milliseconds: 700));
    await tester.pumpAndSettle();
    expect(bridge.projectMoves, [
      (projectId: 7, expectedPath: '~/projects/kanto', path: '~/code/kanto'),
    ]);
    expect(find.text("Couldn't change the folder."), findsNothing);
  });

  testWidgets('a failed move puts the folder back with one toast', (
    tester,
  ) async {
    final bridge = _bridge()..projectMoveError = StateError('private');
    await _pumpList(tester, bridge);
    await _openKanto(tester);

    final path = find.widgetWithText(TextField, '~/projects/kanto');
    await tester.enterText(path, '~/elsewhere');
    await tester.pump(const Duration(milliseconds: 700));
    await tester.pumpAndSettle();
    expect(find.text("Couldn't change the folder."), findsOneWidget);
    expect(find.widgetWithText(TextField, '~/projects/kanto'), findsOneWidget);
    expect(find.textContaining('private'), findsNothing);
  });

  testWidgets('you give it one of your secrets and take it back', (
    tester,
  ) async {
    final bridge = _bridge()
      ..secretsValue = [
        _yourSecret('gh', 'GITHUB_TOKEN'),
        _yourSecret('oa', 'OPENAI_KEY'),
      ];
    await _pumpList(tester, bridge);
    await _openKanto(tester);

    await _scrollTo(tester, find.text('Add secret'));
    await tester.tap(find.text('Add secret'));
    await tester.pumpAndSettle();
    expect(find.text('OPENAI_KEY'), findsOneWidget);
    await tester.tap(find.text('GITHUB_TOKEN'));
    await tester.pumpAndSettle();
    expect(bridge.secretGrantChanges, [('gh', 'dir-7', true)]);
    await _scrollTo(tester, find.textContaining('· Yours'));
    expect(find.text('GITHUB_TOKEN'), findsOneWidget);

    // A secret already here is not offered again.
    await _scrollTo(tester, find.text('Add secret'));
    await tester.tap(find.text('Add secret'));
    await tester.pumpAndSettle();
    expect(find.text('GITHUB_TOKEN'), findsOneWidget);
    expect(find.text('OPENAI_KEY'), findsNWidgets(1));
    await tester.tapAt(const Offset(195, 20));
    await tester.pumpAndSettle();

    await _scrollTo(tester, find.text('Can use'));
    await tester.tap(find.text('Can use'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Remove from Kanto'));
    await tester.pumpAndSettle();
    expect(bridge.secretGrantChanges.last, ('gh', 'dir-7', false));
    expect(find.text('GITHUB_TOKEN'), findsNothing);
  });

  testWidgets('a failed grant is one toast', (tester) async {
    final bridge = _bridge()
      ..secretsValue = [_yourSecret('gh', 'GITHUB_TOKEN')]
      ..secretGrantError = StateError('private');
    await _pumpList(tester, bridge);
    await _openKanto(tester);

    await _scrollTo(tester, find.text('Add secret'));
    await tester.tap(find.text('Add secret'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('GITHUB_TOKEN'));
    await tester.pumpAndSettle();
    expect(find.text("Couldn't add the secret."), findsOneWidget);
    expect(find.textContaining('private'), findsNothing);
  });

  testWidgets('Hooks and Skills show how many the project has', (
    tester,
  ) async {
    final bridge = _bridge()
      ..projectToolCountsValue = const api.ProjectToolCountsView(
        hooks: 2,
        skills: 3,
        skillsTruncated: true,
      );
    await _pumpList(tester, bridge);
    await _openKanto(tester);

    await _scrollTo(tester, find.text('2 hooks'));
    expect(find.text('3+ skills'), findsOneWidget);
  });

  testWidgets('the project adds its own secret and opens schedules', (
    tester,
  ) async {
    final bridge = _bridge();
    await _pumpList(tester, bridge);
    await _openKanto(tester);

    await _scrollTo(tester, find.text('Add secret'));
    await tester.tap(find.text('Add secret'));
    await tester.pumpAndSettle();
    expect(find.text('Every secret of yours is already here'), findsNothing);
    await tester.tap(find.text('New secret…'));
    await tester.pumpAndSettle();
    expect(find.text('New secret'), findsOneWidget);
    expect(find.text('Only Kanto can use it'), findsOneWidget);
    expect(find.text('Belongs to'), findsNothing);
    await tester.tapAt(const Offset(195, 20));
    await tester.pumpAndSettle();
    expect(find.text('New secret'), findsNothing);

    await _scrollTo(tester, find.text('Schedules'));
    await tester.tap(find.text('Schedules'));
    await tester.pumpAndSettle();
    expect(_schedules, 1);
  });

  testWidgets('settings lists Projects under Machine when the app can open '
      'chats', (tester) async {
    final bridge = FakeBridge();
    await tester.pumpWidget(
      MaterialApp(
        home: SettingsScreen(
          bridge: bridge,
          machineId: 'm',
          onOpenChat: (_) {},
          onOpenSchedules: () {},
        ),
      ),
    );
    await tester.enterText(find.byType(TextField), 'worktree');
    await tester.pumpAndSettle();
    await tester.tap(find.text('Projects'));
    await tester.pumpAndSettle();
    expect(find.byType(ProjectsPage), findsOneWidget);
  });

  testWidgets('Bots lists own rows, then bots through all other projects', (
    tester,
  ) async {
    final bridge = _bridge()
      ..bots = [
        _projectBot('scout', 'Scout', rows: const [_row]),
        _projectBot('juno', 'Juno', anyProject: true),
        _projectBot('nova', 'Nova'),
      ];
    await _pumpList(tester, bridge);
    await _openKanto(tester);
    await _scrollTo(tester, find.text('Add bot'));
    expect(find.text('Scout'), findsOneWidget);
    expect(find.text('Works in its own copy'), findsOneWidget);
    expect(find.text('Juno'), findsOneWidget);
    expect(find.text('Through Any project'), findsOneWidget);
    expect(find.text('Nova'), findsNothing);

    await tester.tap(find.text('Add bot'));
    await tester.pumpAndSettle();
    expect(find.text('Scout'), findsOneWidget);
    await tester.tap(find.text('Nova').last);
    await tester.pumpAndSettle();
    expect(bridge.savedBots.single.id, 'nova');
    expect(bridge.savedBots.single.projects.rows, const [_row]);
  });

  testWidgets('removing a bot takes away its explicit project grant', (
    tester,
  ) async {
    final bridge = _bridge()
      ..bots = [_projectBot('scout', 'Scout', rows: const [_row])];
    await _pumpList(tester, bridge);
    await _openKanto(tester);
    await _scrollTo(tester, find.text('Can use'));
    await tester.tap(find.text('Can use'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Remove from Kanto'));
    await tester.pumpAndSettle();
    expect(bridge.savedBots.last.projects.rows, isEmpty);
    expect(find.text('No bots yet'), findsOneWidget);
  });

  testWidgets('a bot changed elsewhere gets the row on its latest settings', (
    tester,
  ) async {
    final bridge = _bridge()
      ..bots = [_projectBot('scout', 'Scout')]
      ..botSaveConflicts = 1;
    await _pumpList(tester, bridge);
    await _openKanto(tester);
    bridge.bots = [_projectBot('scout', 'Scout', tag: 'Research')];
    await _scrollTo(tester, find.text('Add bot'));
    await tester.tap(find.text('Add bot'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Scout').last);
    await tester.pumpAndSettle();
    expect(bridge.savedBots.single.tag, 'Research');
    expect(bridge.savedBots.single.projects.rows, const [_row]);
  });
}

const _row = api.BotGrant(
  projectId: 'dir-7',
);

api.BotInfo _projectBot(
  String id,
  String name, {
  List<api.BotGrant> rows = const [],
  bool anyProject = false,
  String tag = '',
}) => api.BotInfo(
  id: id,
  name: name,
  icon: '',
  avatarSeed: id,
  instructions: '',
  agentId: 'main',
  provider: '',
  model: '',
  effort: 'medium',
  tag: tag,
  browser: false,
  engine: const api.BotEngine.host(),
  askFirst: const [],
  secrets: const [],
  projects: api.BotProjects(
    rows: rows,
    anyProject: anyProject,
  ),
  revision: 1,
);
