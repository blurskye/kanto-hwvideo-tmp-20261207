import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/phone_banner.dart';
import 'package:kanto/src/theme.dart';

import 'support/banner.dart';

/// A page with a corner target and a centered button, both outside the
/// banner card, that write down what reached them.
Future<List<String>> _pumpPage(WidgetTester tester) async {
  final taps = <String>[];
  await tester.pumpWidget(
    MaterialApp(
      theme: kantoTheme(Brightness.light),
      home: Scaffold(
        body: Stack(
          children: [
            Positioned(
              left: 0,
              top: 0,
              width: 120,
              height: 120,
              child: GestureDetector(
                behavior: HitTestBehavior.opaque,
                onTap: () => taps.add('corner'),
              ),
            ),
            Center(
              child: TextButton(
                onPressed: () => taps.add('page'),
                child: const Text('Page'),
              ),
            ),
          ],
        ),
      ),
    ),
  );
  return taps;
}

Future<void> _show(WidgetTester tester, String message) async {
  showPhoneBanner(tester.element(find.text('Page')), message);
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 240));
}

void main() {
  testWidgets('shows the message in one card as a live region', (
    tester,
  ) async {
    await _pumpPage(tester);
    expect(banner, findsNothing);

    await _show(tester, "Couldn't save.");
    expect(banner, findsOneWidget);
    expect(bannerWith("Couldn't save."), findsOneWidget);
    expect(
      find.descendant(
        of: banner,
        matching: find.byWidgetPredicate(
          (widget) =>
              widget is Semantics && widget.properties.liveRegion == true,
        ),
      ),
      findsOneWidget,
    );
    await waitOutBanner(tester);
  });

  testWidgets('leaves by itself after four seconds', (tester) async {
    await _pumpPage(tester);
    await _show(tester, "Couldn't save.");

    await tester.pump(const Duration(seconds: 3));
    expect(bannerWith("Couldn't save."), findsOneWidget);
    await tester.pump(const Duration(seconds: 1));
    await tester.pumpAndSettle();
    expect(banner, findsNothing);
  });

  testWidgets('a finger on it holds it', (tester) async {
    await _pumpPage(tester);
    await _show(tester, "Couldn't save.");

    final finger = await tester.startGesture(tester.getCenter(banner));
    await tester.pump(const Duration(seconds: 6));
    expect(bannerWith("Couldn't save."), findsOneWidget);
    await finger.up();
    await tester.pump();
    expect(bannerWith("Couldn't save."), findsOneWidget);
    await waitOutBanner(tester);
    expect(banner, findsNothing);
  });

  testWidgets('a swipe up dismisses it', (tester) async {
    await _pumpPage(tester);
    await _show(tester, "Couldn't save.");

    await tester.fling(banner, const Offset(0, -120), 1000);
    await tester.pumpAndSettle();
    expect(banner, findsNothing);
  });

  testWidgets('a sideways swipe dismisses it', (tester) async {
    await _pumpPage(tester);
    await _show(tester, "Couldn't save.");

    await tester.fling(banner, const Offset(300, 0), 1000);
    await tester.pumpAndSettle();
    expect(banner, findsNothing);
  });

  testWidgets('a short slow drag springs back', (tester) async {
    await _pumpPage(tester);
    await _show(tester, "Couldn't save.");
    final top = tester.getTopLeft(banner);

    await tester.timedDrag(
      banner,
      const Offset(0, -8),
      const Duration(milliseconds: 600),
    );
    await tester.pumpAndSettle();
    expect(bannerWith("Couldn't save."), findsOneWidget);
    expect(tester.getTopLeft(banner), top);
    await waitOutBanner(tester);
    expect(banner, findsNothing);
  });

  testWidgets('a second message replaces the first and restarts the time', (
    tester,
  ) async {
    await _pumpPage(tester);
    await _show(tester, "Couldn't save.");
    await tester.pump(const Duration(seconds: 3));

    await _show(tester, "Couldn't delete the chat.");
    expect(banner, findsOneWidget);
    expect(find.text("Couldn't save."), findsNothing);
    expect(bannerWith("Couldn't delete the chat."), findsOneWidget);

    await tester.pump(const Duration(seconds: 3));
    expect(bannerWith("Couldn't delete the chat."), findsOneWidget);
    await tester.pump(const Duration(seconds: 1));
    await tester.pumpAndSettle();
    expect(banner, findsNothing);
  });

  testWidgets('taps outside the card reach the page', (tester) async {
    final taps = await _pumpPage(tester);
    await _show(tester, "Couldn't save.");

    await tester.tapAt(const Offset(20, 20));
    await tester.tap(find.text('Page'));
    await tester.pump();
    expect(taps, ['corner', 'page']);
    expect(bannerWith("Couldn't save."), findsOneWidget);
    await waitOutBanner(tester);
  });
}
