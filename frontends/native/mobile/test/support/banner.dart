import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/phone_banner.dart';

/// The phone banner card.
final banner = find.byKey(phoneBannerKey);

/// The phone banner showing [message].
Finder bannerWith(String message) =>
    find.descendant(of: banner, matching: find.text(message));

/// Swipes the banner away, without moving the clock past other timers.
Future<void> dismissBanner(WidgetTester tester) async {
  if (banner.evaluate().isEmpty) return;
  await tester.fling(banner, const Offset(0, -120), 1000);
  await tester.pumpAndSettle();
}

/// Lets the banner leave by itself: its time, then its out motion.
Future<void> waitOutBanner(WidgetTester tester) async {
  await tester.pump(phoneBannerDuration);
  await tester.pumpAndSettle();
}
