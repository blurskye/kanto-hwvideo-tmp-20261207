import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/settings/connectors_page.dart';

import 'support/banner.dart';
import 'support/fake_bridge.dart';

Future<void> pump(WidgetTester tester, Widget page) async {
  await tester.pumpWidget(MaterialApp(home: page));
  await tester.pumpAndSettle();
}

class _ConnectorReadBridge extends FakeBridge {
  int reads = 0;
  int setupReads = 0;

  @override
  Future<List<api.ConnectorRow>> connectorsList(String machineId) async {
    if (++reads == 2) throw StateError('private connection lookup');
    return super.connectorsList(machineId);
  }

  @override
  Future<List<api.BotInfo>> listBots(String machineId) async {
    setupReads++;
    throw StateError('private setup lookup');
  }
}

void main() {
  testWidgets('a failed refresh keeps connection names and quietly retries', (
    tester,
  ) async {
    final bridge = _ConnectorReadBridge()
      ..connectorsValue = [
        api.ConnectorRow(
          id: 'ops',
          label: 'Ops bot',
          service: 'Discord',
          status: 'Reconnect required',
          explanation: 'Discord needs the bot to be added to the server again.',
        ),
      ];
    await pump(tester, ConnectorsPage(bridge: bridge, machineId: 'desk'));

    await tester.scrollUntilVisible(find.text('Ops bot'), 250);
    expect(find.text('Connected'), findsOneWidget);
    expect(find.text('Ops bot'), findsOneWidget);
    final refresh = tester.widget<RefreshIndicator>(
      find.byType(RefreshIndicator),
    );
    await refresh.onRefresh();
    await tester.pump();
    expect(bridge.reads, 2);
    expect(find.text('Ops bot'), findsOneWidget);
    expect(find.textContaining('private connection lookup'), findsNothing);
    expect(find.text('Discord · Reconnect required'), findsOneWidget);
    expect(
      find.text('Discord needs the bot to be added to the server again.'),
      findsNothing,
    );
    await tester.pump(const Duration(seconds: 1));
    await tester.pump();
    expect(bridge.reads, 3);
    expect(find.text('Ops bot'), findsOneWidget);
    expect(find.byType(Switch), findsNothing);
  });

  testWidgets('a rejected setup open shows one safe toast', (tester) async {
    final bridge = _ConnectorReadBridge();
    await pump(tester, ConnectorsPage(bridge: bridge, machineId: 'desk'));
    await tester.tap(find.text('Telegram'));
    await tester.pump();
    expect(banner, findsNothing);
    await tester.pump(const Duration(seconds: 1));
    await tester.pump(const Duration(seconds: 2));
    await tester.pump();
    expect(bridge.setupReads, 3);
    expect(banner, findsOneWidget);
    expect(
      find.text("Couldn't open the connection."),
      findsOneWidget,
    );
    expect(find.textContaining('private setup lookup'), findsNothing);
    expect(bridge.savedConnectors, isEmpty);
  });

  testWidgets('an empty connector list offers the supported services', (
    tester,
  ) async {
    await pump(tester, ConnectorsPage(bridge: FakeBridge(), machineId: 'desk'));

    expect(find.text('Add a connection'), findsOneWidget);
    expect(find.text('Telegram'), findsOneWidget);
    expect(find.text('Discord'), findsOneWidget);
    expect(find.text('Slack'), findsOneWidget);
  });
}
