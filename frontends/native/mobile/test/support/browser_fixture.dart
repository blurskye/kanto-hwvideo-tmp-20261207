import 'dart:async';

import 'package:flutter/services.dart';
import 'package:kanto/src/bridge.dart';
import 'package:kanto/src/rust/api.dart' as api;

import 'fake_bridge.dart';
class BrowserBridge extends FakeBridge {
  final updates = <String, StreamController<api.PhoneBrowserUpdate>>{};
  final inputs = <(String, api.PhoneBrowserAction, String)>[];
  final controls = <(String, bool)>[];
  final grants = <(String, String)>[];
  int watches = 0;
  bool refuseText = false;
  bool refuseActions = false;
  bool refuseRelease = false;
  Completer<api.PhoneBrowserView>? pendingInput;
  api.PhoneBrowserView view = api.PhoneBrowserView(
    session: BigInt.one,
    revision: BigInt.one,
    viewportWidth: 1,
    viewportHeight: 1,
    url: 'https://example.com',
    title: 'Example',
    tabs: const [
      api.PhoneBrowserTab(
        id: 1,
        url: 'https://example.com',
        title: 'Example',
        active: true,
      ),
    ],
    lease: Uint8List(16),
    agentGrant: 'none',
    running: true,
    heldElsewhere: false,
  );

  @override
  Stream<api.PhoneBrowserUpdate> phoneWatchBrowser(
    String machineId, {
    String profile = 'default',
    PhoneLive? live,
  }) {
    watches++;
    return updates
        .putIfAbsent(
          profile,
          () => StreamController<api.PhoneBrowserUpdate>.broadcast(),
        )
        .stream;
  }

  @override
  Future<api.PhoneBrowserView> phoneBrowserControl(
    String machineId,
    bool take,
    List<int> lease, {
    String profile = 'default',
  }) async {
    controls.add((profile, take));
    if (refuseActions && take) throw StateError('RAW BROWSER ACTION');
    if (refuseRelease && !take) throw StateError('RAW BROWSER RELEASE');
    return view;
  }

  @override
  Future<api.PhoneBrowserView> phoneBrowserInput(
    String machineId,
    List<int> lease,
    api.PhoneBrowserAction action, {
    String profile = 'default',
    String text = '',
    double x = 0,
    double y = 0,
  }) async {
    inputs.add((profile, action, text));
    if (action == api.PhoneBrowserAction.type && refuseText) {
      throw StateError('Text refused.');
    }
    if (refuseActions) throw StateError('RAW BROWSER ACTION');
    if (pendingInput != null) return pendingInput!.future;
    return view;
  }

  @override
  Future<String> phoneBrowserGrant(
    String machineId,
    String profile,
    String grant,
  ) async {
    grants.add((profile, grant));
    if (refuseActions) throw StateError('RAW BROWSER ACTION');
    view = api.PhoneBrowserView(
      session: view.session,
      revision: view.revision + BigInt.one,
      viewportWidth: view.viewportWidth,
      viewportHeight: view.viewportHeight,
      url: view.url,
      title: view.title,
      tabs: view.tabs,
      lease: view.lease,
      agentGrant: grant,
      running: view.running,
      heldElsewhere: view.heldElsewhere,
    );
    show(profile);
    return grant;
  }

  void show([String profile = 'default']) =>
      updates[profile]!.add(api.PhoneBrowserUpdate.view(view: view));

  Future<void> close() async {
    for (final stream in updates.values) {
      await stream.close();
    }
  }
}

// Both tabs intentionally report the same URL: only the active engine flags
// can tell whether a history action is available.
api.PhoneBrowserView historyView({
  int tab = 1,
  bool? back,
  bool? forward,
  api.PhoneBrowserWaiting? waiting,
}) =>
    api.PhoneBrowserView(
      session: BigInt.one,
      revision: BigInt.one,
      viewportWidth: 1,
      viewportHeight: 1,
      url: 'https://example.com',
      title: 'Example',
      lease: Uint8List(16),
      running: true,
      waitingForYou: waiting,
      tabs: [
        for (final id in [1, 2])
          api.PhoneBrowserTab(
            id: id, url: 'https://example.com', title: 'Example', active: id == tab,
            canGoBack: id == tab ? back : true,
            canGoForward: id == tab ? forward : true,
          ),
      ],
    );
