import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/chat/pending_sends.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/theme.dart';
import 'package:kanto/src/workspace/browser.dart';
import 'package:kanto/src/workspace/tool_style.dart';
import 'package:kanto/src/workspace/workspace_panel.dart';

import 'support/banner.dart';
import 'support/browser_fixture.dart';

Future<BrowserBridge> browser(
  WidgetTester tester, {
  bool page = true,
  int? liveTexture,
  bool liveOpen = false,
}) async {
  tester.view.physicalSize = const Size(390, 844);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  const audio = MethodChannel('bot.kanto.flutter/browser_audio');
  tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
    audio,
    (_) async => null,
  );
  addTearDown(
    () => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
      audio,
      null,
    ),
  );
  final bridge = BrowserBridge()
    ..liveTexture = liveTexture
    ..liveOpen = liveOpen;
  await tester.pumpWidget(
    MaterialApp(
      theme: kantoTheme(Brightness.dark),
      home: WorkspacePanel(
        bridge: bridge,
        machineId: 'a',
        chatId: 1,
        pendingSends: PendingSends(),
      ),
    ),
  );
  await tester.pumpAndSettle();
  await tester.tap(find.text('Browser'));
  await tester.pumpAndSettle();
  if (!page) {
    bridge.view = api.PhoneBrowserView(
      session: BigInt.one,
      revision: BigInt.one,
      viewportWidth: 1,
      viewportHeight: 1,
      url: 'about:blank',
      title: '',
      tabs: const [],
      lease: Uint8List(0),
      running: false,
      agentGrant: 'none',
      heldElsewhere: false,
    );
  }
  bridge.show();
  await tester.pumpAndSettle();
  addTearDown(() async {
    await tester.pumpWidget(const SizedBox());
    await bridge.close();
  });
  return bridge;
}

Finder get address => find.widgetWithText(TextField, 'Search or enter address');
Finder get pageText => find.widgetWithText(TextField, 'Text for the page');

Future<void> pageKeyboard(WidgetTester tester) async {
  await tester.tap(find.byTooltip('More'));
  await tester.pumpAndSettle();
  await tester.tap(find.text('Page keyboard'));
  await tester.pumpAndSettle();
}

void main() {
  test('Explicit addresses are never sent to search', () {
    expect(
      browserAddress('HTTPS://example.org/private?token=secret#part'),
      'https://example.org/private?token=secret#part',
    );
    expect(browserAddress('ftp://example.org/private'), isNull);
    expect(browserAddress('https:///private'), isNull);
    expect(browserAddress('mailto:user@example.org'), isNull);
    expect(
      browserAddress('site:example.org setup'),
      'https://www.google.com/search?q=site%3Aexample.org%20setup',
    );
    expect(
      browserAddress('what does :// mean'),
      'https://www.google.com/search?q=what%20does%20%3A%2F%2F%20mean',
    );
  });

  testWidgets('A blank tab is empty, ready to type, with no status', (
    tester,
  ) async {
    await browser(tester, page: false);
    for (final label in ['Google', 'Wikipedia', 'GitHub', 'YouTube']) {
      expect(find.text(label), findsNothing);
    }
    expect(tester.widget<TextField>(address).focusNode?.hasFocus, isTrue);
    expect(find.byTooltip('Reload'), findsNothing);
    expect(find.text('Connecting…'), findsNothing);
    expect(find.text('Online'), findsNothing);
    expect(find.text('You control this browser.'), findsNothing);
    expect(find.text('Browser'), findsNothing);
    expect(find.text('Keyboard'), findsNothing);
  });

  testWidgets(
    'The address pill spans the row and keeps Reload and Clear inside',
    (tester) async {
      final bridge = await browser(tester);
      // At rest the address reads short.
      expect(find.text('example.com'), findsOneWidget);
      await tester.tap(find.byTooltip('Reload'));
      await tester.pumpAndSettle();
      expect(bridge.inputs.last, (
        'default',
        api.PhoneBrowserAction.reload,
        '',
      ));
      expect(find.byTooltip('Reload'), findsOneWidget);
      expect(find.byTooltip('Browser settings'), findsNothing);
      expect(find.byTooltip('Page keyboard'), findsNothing);
      // Editing shows the whole address and swaps Reload for Clear.
      await tester.tap(address);
      await tester.pumpAndSettle();
      expect(find.text('https://example.com'), findsOneWidget);
      expect(find.byTooltip('Reload'), findsNothing);
      await tester.tap(find.byTooltip('Clear'));
      await tester.pumpAndSettle();
      expect(find.text('https://example.com'), findsNothing);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets('Back and Forward follow only the active remote tab', (
    tester,
  ) async {
    final bridge = await browser(tester);
    Future<void> show({int tab = 1, bool? back, bool? forward}) async {
      bridge.view = historyView(tab: tab, back: back, forward: forward);
      bridge.show();
      await tester.pumpAndSettle();
    }

    VoidCallback? button(String label) => tester
        .widget<ToolPress>(
          find.byWidgetPredicate((w) => w is ToolPress && w.label == label),
        )
        .onTap;

    await show();
    expect(button('Back'), isNull);
    expect(button('Forward'), isNull);
    await show(back: true, forward: false);
    expect(button('Back'), isNotNull);
    expect(button('Forward'), isNull);
    final back = Completer<api.PhoneBrowserView>();
    bridge.pendingInput = back;
    await tester.tap(find.byTooltip('Back'));
    // The workspace toolbar receives the browser state on the next frame.
    await tester.pump();
    await tester.pump();
    expect(button('Back'), isNull);
    expect(button('Forward'), isNull);
    expect(bridge.inputs.last, ('default', api.PhoneBrowserAction.back, '1:1'));
    back.complete(historyView(back: false, forward: true));
    await tester.pumpAndSettle();
    expect(button('Back'), isNull);
    expect(button('Forward'), isNotNull);

    final forward = Completer<api.PhoneBrowserView>();
    bridge.pendingInput = forward;
    await tester.tap(find.byTooltip('Forward'));
    // The workspace toolbar receives the browser state on the next frame.
    await tester.pump();
    await tester.pump();
    expect(button('Forward'), isNull);
    expect(bridge.inputs.last, (
      'default',
      api.PhoneBrowserAction.forward,
      '1:1',
    ));
    forward.complete(historyView(back: true, forward: false));
    await tester.pumpAndSettle();
    expect(button('Back'), isNotNull);
    expect(button('Forward'), isNull);

    bridge.pendingInput = null;
    bridge.refuseActions = true;
    await tester.tap(find.byTooltip('Back'));
    await tester.pumpAndSettle();
    expect(find.text("Couldn't go back."), findsOneWidget);
    expect(button('Back'), isNotNull);
    await show(tab: 2, back: false, forward: true);
    await tester.tap(find.byTooltip('Forward'));
    await tester.pumpAndSettle();
    expect(find.text("Couldn't go forward."), findsOneWidget);
    expect(button('Forward'), isNotNull);
    await show(tab: 2);
    expect(button('Back'), isNull);
    expect(button('Forward'), isNull);
  });

  testWidgets('Blank tab lists recent pages and opens the chosen address', (
    tester,
  ) async {
    final bridge = await browser(tester);
    bridge.view = api.PhoneBrowserView(
      session: BigInt.one,
      revision: BigInt.one,
      viewportWidth: 1,
      viewportHeight: 1,
      url: 'https://example.org/guide',
      title: 'Guide',
      tabs: const [],
      lease: Uint8List(16),
      running: true,
    );
    bridge.show();
    await tester.pumpAndSettle();
    bridge.view = api.PhoneBrowserView(
      session: BigInt.one,
      revision: BigInt.one,
      viewportWidth: 1,
      viewportHeight: 1,
      url: 'about:blank',
      title: '',
      tabs: const [],
      lease: Uint8List(16),
      running: true,
    );
    bridge.show();
    await tester.pumpAndSettle();
    expect(find.text('Recent'), findsOneWidget);
    expect(
      tester.getTopLeft(find.text('example.org')).dy,
      lessThan(tester.getTopLeft(find.text('example.com').last).dy),
    );
    await tester.tap(find.text('example.org'));
    await tester.pumpAndSettle();
    expect(bridge.inputs.last, (
      'default',
      api.PhoneBrowserAction.navigate,
      'https://example.org',
    ));
  });

  testWidgets('Address uses Google search and opens local and remote hosts', (
    tester,
  ) async {
    final bridge = await browser(tester);
    for (final entry in [
      ('hello world', 'https://www.google.com/search?q=hello%20world'),
      ('localhost:8080/path', 'http://localhost:8080/path'),
      ('example.com', 'https://example.com'),
      ('https://example.org/a', 'https://example.org/a'),
    ]) {
      await tester.enterText(address, entry.$1);
      await tester.testTextInput.receiveAction(TextInputAction.go);
      await tester.pumpAndSettle();
      expect(bridge.inputs.last, (
        'default',
        api.PhoneBrowserAction.navigate,
        entry.$2,
      ));
    }
  });

  testWidgets(
    'More changes the real grant and profile, then dismisses outside',
    (tester) async {
      final bridge = await browser(tester);
      await tester.tap(find.byTooltip('More'));
      await tester.pumpAndSettle();
      expect(find.text('Profile'), findsOneWidget);
      expect(find.text('Agent access'), findsOneWidget);
      for (final entry in [
        ('Watch', 'read_only'),
        ('Use', 'full'),
        ('Off', 'none'),
      ]) {
        await tester.tap(find.text(entry.$1));
        await tester.pumpAndSettle();
        expect(bridge.grants.last, ('default', entry.$2));
        expect(
          find.bySemanticsLabel('Agent access: ${entry.$1}'),
          findsOneWidget,
        );
      }
      await tester.tap(find.bySemanticsLabel('Profile'));
      await tester.pumpAndSettle();
      expect(find.text('Sandbox'), findsOneWidget);
      await tester.tap(find.text('Personal').last);
      await tester.pumpAndSettle();
      expect(bridge.controls, contains(('default', false)));
      expect(bridge.updates.keys, contains('personal'));
      bridge.show('personal');
      await tester.pumpAndSettle();
      await tester.tapAt(const Offset(20, 300));
      await tester.pumpAndSettle();
      expect(find.text('Agent access'), findsNothing);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'Page keyboard types text, preserves refused drafts and sends every key',
    (tester) async {
      final bridge = await browser(tester);
      await pageKeyboard(tester);
      expect(pageText, findsOneWidget);
      await tester.enterText(pageText, 'draft');
      bridge.refuseText = true;
      await tester.pump();
      await tester.tap(find.text('Send to page'));
      await tester.pump();
      expect(bridge.inputs.single.$3, 'draft');
      expect(tester.widget<TextField>(pageText).controller!.text, 'draft');
      expect(find.text("Couldn't type that."), findsOneWidget);
      expect(find.textContaining('Text refused.'), findsNothing);
      bridge.refuseText = false;
      await tester.tap(find.text('Send to page'));
      await tester.pumpAndSettle();
      expect(bridge.inputs.last, (
        'default',
        api.PhoneBrowserAction.type,
        'draft',
      ));
      expect(tester.widget<TextField>(pageText).controller!.text, isEmpty);
      for (final entry in [
        ('Esc', 'Escape'),
        ('Tab', 'Tab'),
        ('Enter', 'Enter'),
        ('Backspace', 'Backspace'),
        ('←', 'ArrowLeft'),
        ('↑', 'ArrowUp'),
        ('↓', 'ArrowDown'),
        ('→', 'ArrowRight'),
      ]) {
        await tester.tap(find.text(entry.$1));
        await tester.pumpAndSettle();
        expect(bridge.inputs.last, (
          'default',
          api.PhoneBrowserAction.press,
          entry.$2,
        ));
      }
      for (final entry in [
        ('Scroll up', api.PhoneBrowserAction.scrollUp),
        ('Scroll down', api.PhoneBrowserAction.scrollDown),
      ]) {
        await tester.tap(find.text(entry.$1));
        await tester.pumpAndSettle();
        expect(bridge.inputs.last, ('default', entry.$2, '1:1'));
      }
      await pageKeyboard(tester);
      expect(pageText, findsNothing);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets('Typing acknowledgement never clears newer text', (tester) async {
    final bridge = await browser(tester);
    await pageKeyboard(tester);
    await tester.enterText(pageText, 'sent');
    bridge.pendingInput = Completer<api.PhoneBrowserView>();
    await tester.tap(find.text('Send to page'));
    await tester.pump();
    await tester.enterText(pageText, 'new draft');
    bridge.pendingInput!.complete(bridge.view);
    await tester.pumpAndSettle();
    expect(tester.widget<TextField>(pageText).controller!.text, 'new draft');
  });

  testWidgets('Agent Use is observed until explicit Take control', (
    tester,
  ) async {
    final bridge = await browser(tester);
    bridge.view = api.PhoneBrowserView(
      session: BigInt.one,
      revision: BigInt.one,
      viewportWidth: 1,
      viewportHeight: 1,
      url: 'https://example.com',
      title: '',
      tabs: const [],
      lease: Uint8List(0),
      running: true,
      agentGrant: 'full',
      heldElsewhere: false,
    );
    bridge.show();
    await tester.pumpAndSettle();
    expect(
      find.text(
        'The agent can use this browser. Open Browser to take control.',
      ),
      findsNothing,
    );
    expect(bridge.controls, isEmpty);
    await tester.tap(find.byTooltip('More'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Take control'));
    await tester.pumpAndSettle();
    expect(bridge.controls, [('default', true)]);
  });

  testWidgets('A bad browser frame leaves the last good picture in place', (
    tester,
  ) async {
    final bridge = await browser(tester);
    final updates = bridge.updates['default']!;
    expect(find.text('Loading…'), findsNothing);
    final state = tester.state<PhoneBrowserState>(find.byType(PhoneBrowser));
    Future<void> decode(String data) async {
      await tester.runAsync(() async {
        final before = state.frameDecode;
        updates.add(
          api.PhoneBrowserUpdate.frame(
            tab: 1,
            data: data,
            width: 1,
            height: 1,
            replayed: false,
          ),
        );
        await tester.pump();
        final decoded = state.frameDecode;
        expect(decoded, isNotNull);
        expect(decoded, isNot(same(before)));
        var done = false;
        unawaited(
          decoded!.then<void>((_) {
            done = true;
          }),
        );
        final deadline = Stopwatch()..start();
        while (!done) {
          if (deadline.elapsed >= const Duration(seconds: 5)) {
            throw TimeoutException('Waiting for browser frame decode');
          }
          // Let both the native codec and the widget test zone make progress.
          await Future<void>.delayed(const Duration(milliseconds: 1));
          await tester.pump();
        }
      });
      await tester.pump();
    }

    await decode(
      '/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAMCAgICAgMCAgIDAwMDBAYEBAQEBAgGBgUGCQgKCgkICQkKDA8MCgsOCwkJDRENDg8QEBEQCgwSExIQEw8QEBD/2wBDAQMDAwQDBAgEBAgQCwkLEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBD/wAARCAABAAEDAREAAhEBAxEB/8QAFAABAAAAAAAAAAAAAAAAAAAACP/EABQQAQAAAAAAAAAAAAAAAAAAAAD/xAAVAQEBAAAAAAAAAAAAAAAAAAAHCf/EABQRAQAAAAAAAAAAAAAAAAAAAAD/2gAMAwEAAhEDEQA/ADoDFU3/2Q==',
    );
    final picture = find.byType(RawImage);
    final last = tester.widget<RawImage>(picture).image;
    expect(last, isNotNull);
    // Valid base64, but its bytes are not an image the engine can decode.
    await decode('AAAAAA==');
    expect(tester.widget<RawImage>(picture).image, same(last));
    expect(find.textContaining('browser picture'), findsNothing);
  });

  testWidgets('A live picture shows on its texture, cut to the page', (
    tester,
  ) async {
    final bridge = await browser(tester, liveTexture: 7, liveOpen: true);
    bridge.updates['default']!.add(
      const api.PhoneBrowserUpdate.live(
        width: 390,
        height: 900,
        above: 50,
        below: 50,
        decoder: 'test',
        hardware: true,
      ),
    );
    // One pump delivers the update, the next draws it.
    await tester.pump();
    await tester.pump();
    final texture = find.byType(Texture);
    expect(texture, findsOneWidget);
    expect(tester.widget<Texture>(texture).textureId, 7);
    expect(find.byType(RawImage), findsNothing);
    // The picture holds the page's 800 rows; the 50 above it sit off the top.
    final picture = tester.getRect(
      find.ancestor(of: texture, matching: find.byType(Stack)).first,
    );
    final drawn = tester.getRect(texture);
    final scale = picture.height / 800;
    expect(drawn.top, moreOrLessEquals(picture.top - 50 * scale));
    expect(drawn.height, moreOrLessEquals(900 * scale));
    expect(picture.width / picture.height, moreOrLessEquals(390 / 800));
  });

  testWidgets('Taps, drags and keys go on the live channel while it is open', (
    tester,
  ) async {
    final bridge = await browser(tester, liveTexture: 7, liveOpen: true);
    bridge.updates['default']!.add(
      const api.PhoneBrowserUpdate.live(
        width: 390,
        height: 800,
        above: 0,
        below: 0,
        decoder: 'test',
        hardware: false,
      ),
    );
    await tester.pump();
    await tester.pump();
    final live = bridge.lives.last;
    await tester.tap(find.byType(Texture));
    await tester.pump();
    expect(live.taps, hasLength(1));
    await tester.drag(find.byType(Texture), const Offset(0, -120));
    await tester.pumpAndSettle();
    expect(live.pans, isNotEmpty);
    expect(live.pans.map((pan) => pan.dy).reduce((a, b) => a + b), lessThan(0));
    await tester.sendKeyEvent(LogicalKeyboardKey.keyA);
    await tester.pump();
    expect(live.keys, [
      (usage: PhysicalKeyboardKey.keyA.usbHidUsage, down: true),
      (usage: PhysicalKeyboardKey.keyA.usbHidUsage, down: false),
    ]);
    expect(bridge.inputs, isEmpty);
  });

  testWidgets('Page keyboard text goes on the live channel while it is open', (
    tester,
  ) async {
    final bridge = await browser(tester, liveTexture: 7, liveOpen: true);
    bridge.updates['default']!.add(
      const api.PhoneBrowserUpdate.live(
        width: 390,
        height: 800,
        above: 0,
        below: 0,
        decoder: 'test',
        hardware: false,
      ),
    );
    await tester.pump();
    await tester.pump();
    final live = bridge.lives.last;
    await pageKeyboard(tester);
    await tester.enterText(pageText, 'é ñ ж 日本 ü');
    await tester.pump();
    await tester.tap(find.text('Send to page'));
    await tester.pumpAndSettle();
    expect(live.texts, ['é ñ ж 日本 ü']);
    expect(bridge.inputs, isEmpty);
    expect(tester.widget<TextField>(pageText).controller!.text, isEmpty);
  });

  testWidgets('With the live channel closed, input goes over HTTP', (
    tester,
  ) async {
    final bridge = await browser(tester, liveTexture: 7);
    bridge.updates['default']!.add(
      const api.PhoneBrowserUpdate.live(
        width: 390,
        height: 800,
        above: 0,
        below: 0,
        decoder: 'test',
        hardware: false,
      ),
    );
    await tester.pump();
    await tester.pump();
    await tester.tap(find.byType(Texture));
    await tester.pumpAndSettle();
    expect(bridge.inputs.map((input) => input.$2), [
      api.PhoneBrowserAction.click,
    ]);
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pumpAndSettle();
    expect(bridge.inputs.last.$2, api.PhoneBrowserAction.press);
    expect(bridge.inputs.last.$3, 'Enter');
    expect(bridge.lives.last.taps, isEmpty);
  });

  testWidgets('Watch and audio recover quietly without repeating input', (
    tester,
  ) async {
    final bridge = await browser(tester);
    final audio = <String>[];
    tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
      const MethodChannel('bot.kanto.flutter/browser_audio'),
      (call) async {
        audio.add(call.method);
        if (call.method == 'push' && !audio.contains('stop')) {
          throw PlatformException(code: 'RAW AUDIO');
        }
        return null;
      },
    );
    final updates = bridge.updates['default']!;
    const packet = api.PhoneBrowserUpdate.audio(
      data: 'AAAAAA==',
      sampleRate: 48000,
      channels: 2,
    );
    await tester.tap(find.byTooltip('Reload'));
    await tester.pumpAndSettle();
    updates.add(packet);
    await tester.pumpAndSettle();
    expect(audio, ['start', 'push', 'stop']);
    updates.addError(StateError('RAW WATCH'));
    await tester.pumpAndSettle();
    expect(find.text('example.com'), findsOneWidget);
    expect(find.textContaining('RAW'), findsNothing);
    expect(find.text('Connection ended.'), findsNothing);
    expect(find.text('Connecting…'), findsNothing);
    await tester.pump(const Duration(seconds: 1));
    expect(bridge.watches, 2);
    await tester.tap(find.byTooltip('Reload'), warnIfMissed: false);
    await tester.enterText(address, 'another.example');
    await tester.testTextInput.receiveAction(TextInputAction.go);
    await tester.pumpAndSettle();
    expect(bridge.inputs, hasLength(1));
    expect(bridge.controls, isEmpty);
    bridge.show();
    updates.add(packet);
    await tester.pumpAndSettle();
    expect(audio, ['start', 'push', 'stop', 'stop', 'start', 'push']);
    expect(bridge.inputs, hasLength(1));
  });

  testWidgets('Only explicit rejected browser actions show safe toasts', (
    tester,
  ) async {
    final bridge = await browser(tester);
    bridge.refuseActions = true;
    final audio = <String>[];
    tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
      const MethodChannel('bot.kanto.flutter/browser_audio'),
      (call) async {
        audio.add(call.method);
        if (call.method == 'start') throw PlatformException(code: 'RAW AUDIO');
        return null;
      },
    );
    await tester.enterText(address, 'another.example');
    await tester.testTextInput.receiveAction(TextInputAction.go);
    await tester.pumpAndSettle();
    expect(bridge.inputs.single.$3, 'https://another.example');
    expect(tester.widget<TextField>(address).controller!.text, 'example.com');
    expect(audio, isEmpty);
    final openNotice = find.text("Couldn't open the page.");
    expect(openNotice, findsOneWidget);
    expect(find.textContaining("Couldn't play audio"), findsNothing);
    await dismissBanner(tester);
    await tester.tap(find.byTooltip('Reload'));
    await tester.pumpAndSettle();
    expect(bridge.inputs.last.$2, api.PhoneBrowserAction.reload);
    expect(openNotice, findsOneWidget);
    await dismissBanner(tester);
    await tester.enterText(address, 'new draft');
    await tester.pump();
    expect(openNotice, findsNothing);

    bridge.view = api.PhoneBrowserView(
      session: BigInt.one,
      revision: BigInt.one,
      viewportWidth: 1,
      viewportHeight: 1,
      url: 'https://example.com',
      title: '',
      tabs: const [],
      lease: Uint8List(0),
      running: true,
      agentGrant: 'none',
    );
    bridge.show();
    await tester.pumpAndSettle();
    bridge.show();
    await tester.pumpAndSettle();
    expect(bridge.controls, [('default', true), ('default', true)]);
    expect(find.text("Couldn't take control."), findsNothing);

    await tester.tap(find.byTooltip('More'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Watch'));
    await tester.pumpAndSettle();
    expect(bridge.grants, [('default', 'read_only')]);
    expect(find.text("Couldn't change access."), findsOneWidget);
    await tester.tap(find.text('Take control'));
    await tester.pumpAndSettle();
    expect(bridge.controls, List.filled(3, ('default', true)));
    expect(find.text("Couldn't change access."), findsNothing);
    expect(find.text("Couldn't take control."), findsOneWidget);
    expect(find.textContaining('RAW'), findsNothing);
  });

  testWidgets('Hand back gives a taken-over page back to its bot', (
    tester,
  ) async {
    final bridge = await browser(tester);
    final lease = bridge.view.lease;
    api.PhoneBrowserView busy(
      bool agentBusy,
      int revision, {
      bool held = true,
      api.PhoneBrowserWaiting? waiting,
    }) => api.PhoneBrowserView(
      session: BigInt.one,
      revision: BigInt.from(revision),
      viewportWidth: 1,
      viewportHeight: 1,
      url: bridge.view.url,
      title: bridge.view.title,
      tabs: bridge.view.tabs,
      lease: held ? lease : Uint8List(0),
      agentGrant: 'none',
      running: true,
      heldElsewhere: false,
      agentBusy: agentBusy,
      waitingForYou: waiting,
    );
    bridge.view = busy(true, 2);
    bridge.show();
    await tester.pump();
    await tester.pump();
    expect(find.text('An agent is using it'), findsOneWidget);
    bridge.bots = [
      const api.BotInfo(
        id: 'scout',
        name: 'Scout',
        icon: '',
        avatarSeed: 'scout',
        instructions: '',
        agentId: 'sisyphus',
        provider: 'openai',
        model: 'gpt-5',
        effort: 'high',
        tag: '',
        browser: true,
        engine: api.BotEngine.host(),
        askFirst: [],
        secrets: [],
        projects: api.BotProjects(rows: [], anyProject: false),
        revision: 1,
      ),
    ];
    bridge.view = busy(
      false,
      3,
      waiting: const api.PhoneBrowserWaiting(chatId: 1, botId: 'scout'),
    );
    bridge.show();
    await tester.pumpAndSettle();
    expect(find.text('An agent is using it'), findsNothing);
    expect(find.text('Scout is waiting for you'), findsOneWidget);
    bridge.controls.clear();
    bridge.view = busy(false, 4, held: false);
    await tester.tap(find.text('Hand back'));
    await tester.pumpAndSettle();
    expect(bridge.controls, [('default', false)]);
    expect(find.text('Hand back'), findsNothing);
    expect(find.text('Handed example.com back to Scout.'), findsOneWidget);
    // The page stays with the bot: a new view does not take it back.
    bridge.view = busy(false, 5, held: false);
    bridge.show();
    await tester.pumpAndSettle();
    expect(bridge.controls, [('default', false)]);
    await tester.pump(const Duration(seconds: 4));
  });

  testWidgets("a failed hand back says so and keeps the bar", (tester) async {
    final bridge = await browser(tester);
    bridge.view = historyView(
      tab: 2,
      waiting: const api.PhoneBrowserWaiting(chatId: 1),
    );
    bridge.show();
    await tester.pumpAndSettle();
    expect(find.text('Your agent is waiting for you'), findsOneWidget);
    bridge.refuseRelease = true;
    await tester.tap(find.text('Hand back'));
    await tester.pumpAndSettle();
    expect(find.text("Couldn't hand back the browser."), findsOneWidget);
    expect(find.text('Hand back'), findsOneWidget);
    await tester.pump(const Duration(seconds: 4));
  });
}
