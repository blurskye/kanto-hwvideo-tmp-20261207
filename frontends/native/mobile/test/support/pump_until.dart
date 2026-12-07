import 'package:flutter_test/flutter_test.dart';

/// Pump until the widget exposes completion of real engine or file I/O.
Future<void> pumpUntil(
  WidgetTester tester,
  bool Function() ready, {
  Duration step = Duration.zero,
}) async {
  while (!ready()) {
    // Give the real event loop a turn to deliver I/O callbacks. The test
    // timeout, not a fixed decoding or file latency, bounds this wait.
    await tester.runAsync(() => Future<void>(() {}));
    await tester.pump(step);
  }
}
