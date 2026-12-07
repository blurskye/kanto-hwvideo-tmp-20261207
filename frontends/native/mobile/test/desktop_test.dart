import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/workspace/desktop.dart';

import 'support/phone_tools_fixture.dart';

Future<ToolsBridge> _desktop(
  WidgetTester tester, {
  api.PhoneDesktopView? view,
}) async {
  final bridge = ToolsBridge();
  if (view != null) bridge.desktop = view;
  await surface(
    tester,
    Scaffold(
      body: PhoneDesktop(bridge: bridge, machineId: 'a', chatId: 1),
    ),
  );
  return bridge;
}

/// What the phone sent, without the picture reads in between.
List<api.PhoneDesktopAction> _sent(ToolsBridge bridge) => [
  for (final action in bridge.desktopActions)
    if (action is! api.PhoneDesktopAction_Frame) action,
];

const _running = api.PhoneDesktopView(
  state: 'running',
  sessionId: 'desktop-1',
  humanHolding: false,
  agentBusy: false,
);

void main() {
  testWidgets('a stopped desktop starts, then shows its pictures', (
    tester,
  ) async {
    final bridge = await _desktop(tester);
    expect(bridge.desktopActions, [const api.PhoneDesktopAction.view()]);
    await tester.tap(find.text('Start desktop'));
    await tester.pumpAndSettle();
    expect(_sent(bridge).last, const api.PhoneDesktopAction.start());
    expect(find.text('Take control'), findsOneWidget);
    await tester.pump(PhoneDesktopState.frameGap);
    expect(
      bridge.desktopActions.last,
      const api.PhoneDesktopAction.frame(sessionId: 'desktop-1'),
    );
    await tester.pumpWidget(const SizedBox());
  });

  testWidgets('Take control, keys, typing and Give back', (tester) async {
    final bridge = await _desktop(tester, view: _running);
    await tester.tap(find.text('Take control'));
    await tester.pumpAndSettle();
    expect(
      _sent(bridge).last,
      const api.PhoneDesktopAction.take(sessionId: 'desktop-1'),
    );
    expect(find.text('You have control'), findsOneWidget);
    await tester.tap(find.text('Esc'));
    await tester.pumpAndSettle();
    expect(
      _sent(bridge).last,
      const api.PhoneDesktopAction.press(
        sessionId: 'desktop-1',
        lease: 'lease-1',
        key: api.PhoneDesktopKey.escape,
      ),
    );
    bridge.desktopActions.clear();
    await tester.enterText(find.byType(TextField), 'user\nhunter2');
    await tester.tap(find.byTooltip('Send'));
    await tester.pumpAndSettle();
    expect(_sent(bridge), [
      const api.PhoneDesktopAction.type(
        sessionId: 'desktop-1',
        lease: 'lease-1',
        text: 'user',
      ),
      const api.PhoneDesktopAction.press(
        sessionId: 'desktop-1',
        lease: 'lease-1',
        key: api.PhoneDesktopKey.enter,
      ),
      const api.PhoneDesktopAction.type(
        sessionId: 'desktop-1',
        lease: 'lease-1',
        text: 'hunter2',
      ),
    ]);
    expect(
      tester.widget<TextField>(find.byType(TextField)).controller!.text,
      isEmpty,
    );
    await tester.tap(find.text('Give back'));
    await tester.pumpAndSettle();
    expect(
      _sent(bridge).last,
      const api.PhoneDesktopAction.release(
        sessionId: 'desktop-1',
        lease: 'lease-1',
      ),
    );
    expect(find.text('Gave the desktop back to the agent.'), findsOneWidget);
    expect(find.text('Take control'), findsOneWidget);
    expect(find.byType(TextField), findsNothing);
    await tester.pump(const Duration(seconds: 4));
    await tester.pumpWidget(const SizedBox());
  });

  testWidgets('leaving the desktop gives it back', (tester) async {
    final bridge = await _desktop(tester, view: _running);
    await tester.tap(find.text('Take control'));
    await tester.pumpAndSettle();
    await tester.pumpWidget(const SizedBox());
    expect(
      _sent(bridge).last,
      const api.PhoneDesktopAction.release(
        sessionId: 'desktop-1',
        lease: 'lease-1',
      ),
    );
  });

  testWidgets('a refused take says so in one line', (tester) async {
    final bridge = await _desktop(tester, view: _running);
    bridge.refuseDesktop.add('take');
    await tester.tap(find.text('Take control'));
    await tester.pumpAndSettle();
    expect(find.text("Couldn't take control."), findsOneWidget);
    expect(find.textContaining('private detail'), findsNothing);
    expect(find.text('Take control'), findsOneWidget);
    await tester.pump(const Duration(seconds: 4));
    await tester.pumpWidget(const SizedBox());
  });

  testWidgets('an agent at work, or another holder, shows in the bar', (
    tester,
  ) async {
    await _desktop(
      tester,
      view: const api.PhoneDesktopView(
        state: 'running',
        sessionId: 'desktop-1',
        humanHolding: true,
        agentBusy: false,
      ),
    );
    expect(find.text('Someone else has control'), findsOneWidget);
    final take = find.widgetWithText(FilledButton, 'Take control');
    expect(tester.widget<FilledButton>(take).onPressed, isNull);
    await tester.pumpWidget(const SizedBox());
  });

  testWidgets("a desktop that can't run says why and offers no Start", (
    tester,
  ) async {
    await _desktop(
      tester,
      view: const api.PhoneDesktopView(
        state: 'unavailable',
        humanHolding: false,
        agentBusy: false,
        warning: 'Install Podman to use desktops.',
      ),
    );
    expect(find.text('Install Podman to use desktops.'), findsOneWidget);
    expect(find.text('Start desktop'), findsNothing);
  });
}
