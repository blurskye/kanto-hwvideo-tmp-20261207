import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/phone_motion.dart';
import 'package:kanto/src/chat/message_views.dart';
import 'package:kanto/src/theme.dart';

void main() {
  for (final reduced in [false, true]) {
    testWidgets(
      'thinking shimmer and pixels follow web timing, reduced=$reduced',
      (tester) async {
        await tester.pumpWidget(
          MaterialApp(
            theme: kantoTheme(Brightness.dark),
            home: MediaQuery(
              data: MediaQueryData(disableAnimations: reduced),
              child: const Scaffold(
                body: ThinkingBlock(
                  text: 'Received reasoning',
                  streaming: true,
                ),
              ),
            ),
          ),
        );
        final shimmer = find.ancestor(
          of: find.text('Thinking'),
          matching: find.byType(ShaderMask),
        );
        expect(shimmer, reduced ? findsNothing : findsOneWidget);
        final animation =
            tester
                    .widget<AnimatedBuilder>(
                      find
                          .ancestor(
                            of: find.text('Thinking'),
                            matching: find.byType(AnimatedBuilder),
                          )
                          .first,
                    )
                    .animation
                as AnimationController;
        final pixels = find.descendant(
          of: find.byType(Wrap),
          matching: find.byType(Opacity),
        );
        double pixel(int index) =>
            tester.widget<Opacity>(pixels.at(index)).opacity;
        expect(animation.duration, const Duration(milliseconds: 1400));
        expect(animation.isAnimating, !reduced);
        expect(pixels, findsNWidgets(9));
        expect(pixel(1), .14);
        await tester.pump(const Duration(milliseconds: 195));
        expect(pixel(0), closeTo(reduced ? .14 : 1, .005));
        await tester.pump(const Duration(milliseconds: 70));
        expect(pixel(1), closeTo(reduced ? .14 : 1, .005));
        await tester.pump(const Duration(milliseconds: 435));
        expect(animation.value, reduced ? 0 : .5);
        await tester.pump(const Duration(milliseconds: 700));
        expect(animation.value, 0);
        await tester.pumpWidget(const SizedBox.shrink());
        expect(tester.takeException(), isNull);
      },
    );
  }

  for (final reduced in [false, true]) {
    testWidgets(
      'dialog retains its exit and restores focus, reduced=$reduced',
      (tester) async {
        final focus = FocusNode();
        addTearDown(focus.dispose);
        await tester.pumpWidget(
          MaterialApp(
            theme: kantoTheme(Brightness.dark),
            home: MediaQuery(
              data: MediaQueryData(disableAnimations: reduced),
              child: Builder(
                builder: (context) => Scaffold(
                  body: TextButton(
                    focusNode: focus,
                    onPressed: () => showPhoneDialog<void>(
                      context: context,
                      builder: (context) => AlertDialog(
                        title: const Text('Unrestricted'),
                        actions: [
                          TextButton(
                            onPressed: () => Navigator.pop(context),
                            child: const Text('Cancel'),
                          ),
                        ],
                      ),
                    ),
                    child: const Text('Open'),
                  ),
                ),
              ),
            ),
          ),
        );
        focus.requestFocus();
        await tester.pump();
        await tester.tap(find.text('Open'));
        await tester.pump();
        final dialog = tester.element(find.byType(AlertDialog));
        final route = ModalRoute.of(dialog)!;
        expect(
          route.transitionDuration,
          Duration(milliseconds: reduced ? 0 : 220),
        );
        expect(
          route.reverseTransitionDuration,
          Duration(milliseconds: reduced ? 0 : 150),
        );
        await tester.pumpAndSettle();
        await tester.tap(find.text('Cancel'));
        await tester.pump();
        if (!reduced) {
          await tester.pump(const Duration(milliseconds: 75));
          expect(find.text('Unrestricted'), findsOneWidget);
        }
        await tester.pumpAndSettle();
        expect(find.text('Unrestricted'), findsNothing);
        expect(focus.hasFocus, isTrue);
      },
    );
  }

  for (final reduced in [false, true]) {
    testWidgets(
      'picker uses the web slide curve and retains its exit, reduced=$reduced',
      (tester) async {
        tester.view.physicalSize = const Size(390, 844);
        tester.view.devicePixelRatio = 1;
        addTearDown(tester.view.resetPhysicalSize);
        addTearDown(tester.view.resetDevicePixelRatio);
        await tester.pumpWidget(
          MaterialApp(
            home: MediaQuery(
              data: MediaQueryData(
                size: const Size(390, 844),
                disableAnimations: reduced,
              ),
              child: Builder(
                builder: (context) => Scaffold(
                  body: TextButton(
                    onPressed: () => showPhoneSheet<void>(
                      context: context,
                      builder: (context) => SizedBox(
                        key: const ValueKey('picker'),
                        width: 390,
                        height: 240,
                        child: TextButton(
                          onPressed: () => Navigator.pop(context),
                          child: const Text('Close picker'),
                        ),
                      ),
                    ),
                    child: const Text('Open picker'),
                  ),
                ),
              ),
            ),
          ),
        );
        await tester.tap(find.text('Open picker'));
        await tester.pump();
        if (!reduced) {
          await tester.pump(const Duration(milliseconds: 140));
          expect(
            tester.getTopLeft(find.byKey(const ValueKey('picker'))).dy,
            closeTo(844 - 240 * phoneSheetEase.transform(.5), 1),
          );
        }
        await tester.pumpAndSettle();
        expect(tester.getTopLeft(find.byKey(const ValueKey('picker'))).dy, 604);
        await tester.tap(find.text('Close picker'));
        await tester.pump();
        if (!reduced) {
          await tester.pump(const Duration(milliseconds: 100));
          expect(find.byKey(const ValueKey('picker')), findsOneWidget);
          expect(
            tester.getTopLeft(find.byKey(const ValueKey('picker'))).dy,
            closeTo(604 + 240 * phoneSheetEase.transform(.5), 1),
          );
        }
        await tester.pumpAndSettle();
        expect(find.byKey(const ValueKey('picker')), findsNothing);
      },
    );
  }

  testWidgets('disclosure closes, reverses, and keeps the full text', (
    tester,
  ) async {
    var open = true;
    late StateSetter update;
    await tester.pumpWidget(
      MaterialApp(
        home: StatefulBuilder(
          builder: (context, setState) {
            update = setState;
            return Scaffold(
              body: PhoneCollapse(
                open: open,
                child: const Text('Full reasoning, not a clipped preview.'),
              ),
            );
          },
        ),
      ),
    );
    final initial = tester.getSize(find.byType(PhoneCollapse)).height;
    update(() => open = false);
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 90));
    expect(
      tester.getSize(find.byType(PhoneCollapse)).height,
      lessThan(initial),
    );
    expect(find.text('Full reasoning, not a clipped preview.'), findsOneWidget);
    update(() => open = true);
    await tester.pumpAndSettle();
    expect(tester.getSize(find.byType(PhoneCollapse)).height, initial);
    update(() => open = false);
    await tester.pumpAndSettle();
    expect(find.text('Full reasoning, not a clipped preview.'), findsNothing);
    expect(
      find.text('Full reasoning, not a clipped preview.', skipOffstage: false),
      findsNothing,
    );
  });
}
