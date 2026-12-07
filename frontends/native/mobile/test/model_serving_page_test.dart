import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/settings/model_serving_page.dart';

import 'support/fake_bridge.dart';

api.ModelChoice _model(String id, String label) => api.ModelChoice(
  protocol: api.PhoneModelProtocol.openAiResponses,
  supportsForcedToolChoice: false,
  speedVariants: const [],
  id: id,
  label: label,
  efforts: const [],
  notice: null,
);

final _accounts = [
  api.ProviderModels(
    providerId: 'openai',
    accountId: 'work',
    accountLabel: 'Work',
    ready: true,
    catalogRevision: 2,
    models: [_model('mini', 'Mini')],
  ),
  api.ProviderModels(
    providerId: 'openai',
    accountId: 'home',
    accountLabel: 'Home',
    ready: true,
    catalogRevision: 2,
    models: [_model('mini', 'Mini')],
  ),
];

final _pools = [
  api.PoolRow(
    id: 'research',
    label: 'Research',
    routing: 'In order',
    paused: false,
    retired: false,
    members: 2,
    revision: 4,
    aliases: const [api.PoolAliasRow(id: 'fast', label: 'Fast')],
  ),
  api.PoolRow(
    id: 'old',
    label: 'Old',
    routing: 'In order',
    paused: true,
    retired: false,
    members: 1,
    revision: 1,
    aliases: const [api.PoolAliasRow(id: 'slow', label: 'Slow')],
  ),
];

int _now() => DateTime.now().millisecondsSinceEpoch ~/ 1000;

api.ServingView _view({
  bool enabled = true,
  bool lan = false,
  List<api.ServedModelRow> models = const [],
  List<api.ServingKeyRow> keys = const [],
}) => api.ServingView(
  settings: api.ServingSettings(
    revision: 3,
    enabled: enabled,
    lan: lan,
    port: 8721,
    models: models,
  ),
  keys: keys,
);

FakeBridge _bridge() => FakeBridge(
  machines: const [
    api.MachineSummary(id: 'm', label: 'Desk Box', isDefault: true),
  ],
);

Future<void> _pump(WidgetTester tester, FakeBridge bridge) async {
  tester.view.physicalSize = const Size(390, 1400);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  await tester.pumpWidget(
    MaterialApp(home: ModelServingPage(bridge: bridge, machineId: 'm')),
  );
  await tester.pumpAndSettle();
}

Finder _switchOf(String label) => find.descendant(
  of: find.byWidgetPredicate(
    (widget) => widget is Semantics && widget.properties.label == label,
  ),
  matching: find.byType(Switch),
);

void main() {
  test('names, addresses and expiry read like the mock', () {
    expect(publicModelName('GPT-6.1 Sol'), 'gpt-6.1-sol');
    expect(publicModelName('Research / Fast'), 'research-fast');
    final settings = _view().settings;
    expect(servingUrl(settings, 'Desk Box'), 'http://127.0.0.1:8721/v1');
    expect(
      servingUrl(
        api.ServingSettings(
          revision: 1,
          enabled: true,
          lan: true,
          port: 9000,
          models: const [],
        ),
        'Desk Box',
      ),
      'http://desk-box.local:9000/v1',
    );
    api.ServingKeyRow key(int? expiresAt) => api.ServingKeyRow(
      id: 'k',
      label: 'K',
      preview: 'p',
      expiresAt: expiresAt,
      models: const [],
      createdAt: 0,
    );
    expect(expiryText(key(null), 100), '');
    expect(expiryText(key(100), 100), 'Expired');
    expect(expiryText(key(100 + 3600), 100), 'expires today');
    expect(expiryText(key(100 + 86400 + 60), 100), 'expires in 1 day');
    expect(expiryText(key(100 + 18 * 86400 + 60), 100), 'expires in 18 days');
    expect(keyUsable(key(100), 100), isFalse);
    expect(keyUsable(key(null), 100), isTrue);
  });

  testWidgets('turning serving on saves at once and shows the address', (
    tester,
  ) async {
    final bridge = _bridge()..servingValue = _view(enabled: false);
    await _pump(tester, bridge);
    expect(find.text('Serve models from the machine'), findsOneWidget);
    expect(find.text('Served models'), findsNothing);
    expect(find.text('No keys yet'), findsOneWidget);

    await tester.tap(_switchOf('Serve models from the machine'));
    await tester.pumpAndSettle();
    expect(bridge.servingSaves.single.enabled, isTrue);
    expect(bridge.servingSaves.single.revision, 3);
    expect(find.text('http://127.0.0.1:8721/v1'), findsOneWidget);
    expect(find.text('Only Desk Box'), findsOneWidget);
    expect(find.text('Port'), findsOneWidget);
  });

  testWidgets('a failed save puts the switch back and says so', (
    tester,
  ) async {
    final bridge = _bridge()
      ..servingValue = _view(enabled: false)
      ..servingSaveFails = true;
    await _pump(tester, bridge);
    await tester.tap(_switchOf('Serve models from the machine'));
    await tester.pumpAndSettle();
    expect(find.text("Couldn't save model serving."), findsOneWidget);
    expect(
      tester.widget<Switch>(_switchOf('Serve models from the machine')).value,
      isFalse,
    );
  });

  testWidgets('served models list accounts and live pools, names stay apart', (
    tester,
  ) async {
    final bridge = _bridge()
      ..servingValue = _view()
      ..modelChoices = _accounts
      ..poolsValue = _pools;
    await _pump(tester, bridge);
    expect(find.text('Served models'), findsOneWidget);
    expect(find.text('0 of 3'), findsOneWidget);
    expect(find.text('Old'), findsNothing);

    await tester.tap(_switchOf('Serve Mini').first);
    await tester.pumpAndSettle();
    expect(bridge.servingSaves.last.models.single.name, 'mini');
    expect(
      bridge.servingSaves.last.models.single.selection,
      const api.PhoneModelSelection.direct(
        providerId: 'openai',
        accountId: 'work',
        modelId: 'mini',
        protocol: api.PhoneModelProtocol.openAiResponses,
      ),
    );

    await tester.tap(_switchOf('Serve Mini').last);
    await tester.pumpAndSettle();
    expect(
      [for (final model in bridge.servingSaves.last.models) model.name],
      ['mini', 'mini-home'],
    );

    await tester.tap(_switchOf('Serve Research'));
    await tester.pumpAndSettle();
    final pool = bridge.servingSaves.last.models.last;
    expect(pool.name, 'fast');
    expect(
      pool.selection,
      const api.PhoneModelSelection.poolAlias(
        poolId: 'research',
        aliasId: 'fast',
        revision: 4,
      ),
    );
    expect(find.text('3 of 3'), findsOneWidget);

    await tester.tap(_switchOf('Serve Mini').first);
    await tester.pumpAndSettle();
    expect(
      [for (final model in bridge.servingSaves.last.models) model.name],
      ['mini-home', 'fast'],
    );
  });

  testWidgets('allowing other devices makes a key first, then shows it once', (
    tester,
  ) async {
    final bridge = _bridge()..servingValue = _view();
    await _pump(tester, bridge);

    await tester.tap(_switchOf('Allow other devices on the network'));
    await tester.pumpAndSettle();
    expect(find.text('New API key'), findsOneWidget);
    expect(
      find.text('Other devices need an API key. Make one to allow them.'),
      findsOneWidget,
    );
    expect(bridge.servingSaves, isEmpty);
    final create = find.widgetWithText(FilledButton, 'Create key');
    expect(tester.widget<FilledButton>(create).onPressed, isNull);

    await tester.enterText(find.byType(TextField).last, 'Laptop');
    await tester.tap(find.text('Never'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('30 days').last);
    await tester.pumpAndSettle();
    await tester.tap(create);
    await tester.pumpAndSettle();

    final made = bridge.servingKeysMade.single;
    expect(made.label, 'Laptop');
    expect(made.models, isEmpty);
    expect((made.expiresAt! - _now() - 30 * 86400).abs() < 60, isTrue);
    expect(bridge.servingSaves.single.lan, isTrue);
    expect(find.text('Copy your key'), findsOneWidget);
    expect(find.text("You won't see it again"), findsOneWidget);
    expect(find.text('kanto_secretbeef'), findsOneWidget);

    await tester.tap(find.text('Done'));
    await tester.pumpAndSettle();
    expect(find.text('kanto_secretbeef'), findsNothing);
    expect(find.text('Requests need an API key'), findsOneWidget);
    expect(find.text('Laptop'), findsOneWidget);
  });

  testWidgets('a key row opens its details and revokes from there', (
    tester,
  ) async {
    final now = _now();
    final bridge = _bridge()
      ..servingValue = _view(
        lan: true,
        keys: [
          api.ServingKeyRow(
            id: 'k1',
            label: 'CI',
            preview: 'kanto_…a1b2',
            expiresAt: now + 18 * 86400 + 3600,
            models: const ['fast'],
            createdAt: now - 86400,
            lastUsed: now - 4 * 60,
          ),
        ],
      );
    await _pump(tester, bridge);
    expect(
      find.text('kanto_…a1b2 · used 4m ago · 1 model · expires in 18 days'),
      findsOneWidget,
    );
    expect(find.text('Other devices need an API key'), findsNothing);

    await tester.tap(find.text('CI'));
    await tester.pumpAndSettle();
    expect(find.text('4m ago'), findsOneWidget);
    expect(find.text('fast'), findsOneWidget);
    expect(find.text('In 18 days'), findsOneWidget);
    expect(
      find.text('Anything using this key loses access right away.'),
      findsOneWidget,
    );
    await tester.tap(find.text('Revoke key'));
    await tester.pumpAndSettle();
    expect(bridge.servingRevokes, ['k1']);
    expect(find.text('No keys yet'), findsOneWidget);
    expect(find.text('Other devices need an API key'), findsOneWidget);
  });

  testWidgets('the port keeps its range and saves when done', (tester) async {
    final bridge = _bridge()..servingValue = _view();
    await _pump(tester, bridge);
    final port = find.byKey(const ValueKey('serving-port'));
    expect(tester.widget<TextField>(port).controller!.text, '8721');

    await tester.enterText(port, '80');
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pumpAndSettle();
    expect(bridge.servingSaves, isEmpty);
    expect(tester.widget<TextField>(port).controller!.text, '8721');

    await tester.enterText(port, '9000');
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pumpAndSettle();
    expect(bridge.servingSaves.single.port, 9000);
  });

  testWidgets('how to connect shows the URL, an example and another Kanto', (
    tester,
  ) async {
    final bridge = _bridge()
      ..servingValue = _view(
        models: const [
          api.ServedModelRow(
            name: 'fast',
            selection: api.PhoneModelSelection.poolAlias(
              poolId: 'research',
              aliasId: 'fast',
              revision: 4,
            ),
          ),
        ],
      );
    await _pump(tester, bridge);
    await tester.tap(find.text('How to connect'));
    await tester.pumpAndSettle();
    expect(find.text('Base URL'), findsOneWidget);
    expect(find.text('http://127.0.0.1:8721/v1'), findsWidgets);
    expect(
      find.textContaining('"model": "fast"', findRichText: true),
      findsOneWidget,
    );
    expect(
      find.text(
        'From another Kanto: Providers › Add connection › Custom Provider, '
        'with this URL and an API key.',
      ),
      findsOneWidget,
    );
  });
}
