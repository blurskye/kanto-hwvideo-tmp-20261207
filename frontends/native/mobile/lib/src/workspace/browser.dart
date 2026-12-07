import 'dart:async';
import 'dart:convert';
import 'dart:ui' as ui;

import 'package:flutter/foundation.dart';
import 'package:flutter/gestures.dart' show kMinFlingVelocity;
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../bridge.dart';
import '../color_tokens.dart';
import '../grabber_sheet.dart';
import '../mock_icons.dart';
import '../phone_banner.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import '../settings/phone_preferences.dart';
import 'audio_routes.dart';
import 'browser_profiles.dart';
import 'browser_recents.dart';
import 'tool_style.dart';

/// Resolves an address field submission, or returns null for an invalid address.
String? browserAddress(String value) {
  final hasSpace = value.contains(RegExp(r'\s'));
  final scheme = RegExp(r'^[a-zA-Z][a-zA-Z0-9+.-]*:').firstMatch(value);
  final explicitAddress =
      scheme != null && (!hasSpace || value.startsWith('//', scheme.end));
  if (explicitAddress) {
    final uri = Uri.tryParse(value);
    final parsedScheme = uri?.scheme.toLowerCase();
    if (uri != null && (parsedScheme == 'http' || parsedScheme == 'https')) {
      return uri.host.isEmpty ? null : uri.toString();
    }
  }

  // A bare host with a numeric port can also parse as an opaque URI.
  final authority = value.split(RegExp(r'[/\?#]')).first;
  final parts = authority.split(':');
  final host = parts.first;
  final local =
      host.toLowerCase() == 'localhost' ||
      RegExp(r'^\d+\.\d+\.\d+\.\d+$').hasMatch(host);
  final isHost =
      !hasSpace &&
      (parts.length == 1 ||
          (parts.length == 2 && RegExp(r'^\d+$').hasMatch(parts.last))) &&
      (local ||
          (host.contains('.') && RegExp(r'^[a-zA-Z0-9.-]+$').hasMatch(host)));
  if (isHost) {
    final address = Uri.tryParse('${local ? 'http' : 'https'}://$value');
    return address?.toString();
  }

  if (explicitAddress) return null;
  return 'https://www.google.com/search?q=${Uri.encodeComponent(value)}';
}

class PhoneBrowser extends StatefulWidget {
  const PhoneBrowser({
    super.key,
    required this.bridge,
    required this.machineId,
    this.visible = true,
    this.onChanged,
  });
  final KantoBridge bridge;
  final String machineId;
  final bool visible;

  /// The page, its tabs or what it can take changed: the tools frame's bar
  /// and sheets redraw.
  final VoidCallback? onChanged;

  @override
  State<PhoneBrowser> createState() => PhoneBrowserState();
}

class PhoneBrowserState extends State<PhoneBrowser>
    with WidgetsBindingObserver, TickerProviderStateMixin {
  static const _audio = MethodChannel('bot.kanto.flutter/browser_audio');
  final _address = TextEditingController();
  final _addressFocus = FocusNode();
  final _pageText = TextEditingController();
  final _pageFocus = FocusNode();
  bool _wantsAudio = false;
  bool _unmuted = false;
  bool _audioBusy = false;
  bool _appActive = true;
  bool _controls = false;
  bool _busy = false;
  bool _changingTab = false;
  bool _hasStatus = false;
  String _profile = '';
  BrowserProfiles? _profiles;
  late BrowserRecents _recents;
  String? _addressDraft;
  bool _connectionEnded = false;
  StreamSubscription<api.PhoneBrowserUpdate>? _watch;
  Timer? _watchRetry;
  int _watchDelay = 1;
  int _watchId = 0;
  int _browserId = 0;
  int _audioId = 0;
  Timer? _audioBackoff;
  int _audioDelay = 1;
  api.PhoneBrowserView? _view;

  /// The agent that asked you to take over this page (a CAPTCHA, a sign-in),
  /// while it waits for you to hand it back. `who` is its bot's name, if a
  /// bot asked and the name has been read.
  ({String key, String? botId, String? who})? _takeover;

  /// The ask last handed back: a view that still carries it doesn't bring
  /// the bar back.
  String? _settledAsk;

  /// Bot names by id, read once when a bot first asks.
  final Map<String, String?> _botNames = {};

  /// After Hand back the page stays with the agent until you act on it.
  bool _handedBack = false;
  ui.Image? _frame;
  bool _decoding = false;
  Future<void>? _frameDecode;

  @visibleForTesting
  Future<void>? get frameDecode => _frameDecode;
  ({Object target, String data, int width, int height, bool replayed})?
  _pendingFrame;
  // A decode can finish after the tab, address, viewport or watch changes.
  Object _pictureTarget = Object();
  Object? _frameTarget;
  double _width = 1;
  double _height = 1;

  /// The live picture: decoded on the phone's video hardware onto [_texture].
  PhoneLive? _video;
  int? _texture;

  /// The live picture on the texture, while it is the one shown: its size and
  /// the rows above and below the page it holds.
  ({int width, int height, int above, int below})? _videoShown;
  String? _videoDecoder;

  /// Pans of the drag going on now went on the live channel.
  bool _panLive = false;
  AnimationController? _fling;

  List<api.PhoneBrowserTab> get tabs => _view?.tabs ?? const [];
  String? get url => _view?.url;
  String? get title => _view?.title;

  api.PhoneBrowserTab? get _activeTab =>
      tabs.where((tab) => tab.active && tab.id > 0).firstOrNull;

  // Require a confirmed history entry on the active remote tab.
  bool get canGoBack => _canTraverse(_activeTab, forward: false);
  bool get canGoForward => _canTraverse(_activeTab, forward: true);

  bool _canTraverse(api.PhoneBrowserTab? tab, {required bool forward}) =>
      _canAct &&
      tab != null &&
      (forward ? tab.canGoForward : tab.canGoBack) == true;

  Future<void> back() => _traverse(forward: false);
  Future<void> forward() => _traverse(forward: true);

  Future<void> _traverse({required bool forward}) async {
    final tab = _activeTab;
    if (!_canTraverse(tab, forward: forward)) return;
    await _act(
      forward ? api.PhoneBrowserAction.forward : api.PhoneBrowserAction.back,
      text: '${_view!.session}:${tab!.id}',
    );
  }

  Future<void> newTab() => _act(api.PhoneBrowserAction.newTab);
  Future<void> selectTab(int id) =>
      _act(api.PhoneBrowserAction.selectTab, text: '$id');
  Future<void> closeTab(int id) =>
      _act(api.PhoneBrowserAction.closeTab, text: '$id');
  bool get _live => widget.visible && _hasStatus;
  bool get _canAct => _live && !_busy && _view?.lease.isNotEmpty == true;
  bool get _canPoint => _canAct && identical(_frameTarget, _pictureTarget);
  bool get _running => _view?.running ?? (_view != null && !_home);
  bool get _home =>
      _view == null || _view!.url.isEmpty || _view!.url == 'about:blank';

  bool _notifying = false;

  /// The blank tab whose address field already took focus.
  int? _focusedBlank;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    HardwareKeyboard.instance.addHandler(_hardwareKey);
    _addressFocus.addListener(_addressFocusChanged);
    _followRecents();
    _startVideo();
    _connect();
  }

  /// Makes this screen's live picture and its texture.
  void _startVideo() {
    final video = widget.bridge.newPhoneLive();
    _video = video;
    _texture = null;
    _videoShown = null;
    video.visible(widget.visible);
    unawaited(
      video.attachTexture().then((texture) {
        if (mounted && identical(video, _video) && texture != null) {
          setState(() => _texture = texture);
        }
      }),
    );
  }

  void _stopVideo() {
    _logVideo();
    _video?.dispose();
    _video = null;
    _texture = null;
    _videoShown = null;
    _videoDecoder = null;
  }

  /// Notes in the log how the live picture decoded.
  void _logVideo() {
    final stats = _video?.stats();
    if (stats == null || stats.decoder.isEmpty) return;
    debugPrint(
      'browser: live video ${stats.decoder} '
      '(${stats.hardware ? 'hardware' : 'software'}) '
      'received=${stats.received} decoded=${stats.decoded} '
      'shown=${stats.shown} skipped=${stats.skipped} '
      'key_requests=${stats.keyRequests} fallbacks=${stats.fallbacks}',
    );
  }

  void _notifyWorkspace() {
    // After the frame: this may run while the tools frame itself builds.
    if (widget.onChanged == null || _notifying) return;
    _notifying = true;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      _notifying = false;
      if (mounted) widget.onChanged?.call();
    });
  }

  void _followRecents() {
    _recents = BrowserRecents.of(widget.bridge, widget.machineId, _profile);
    _recents.addListener(_recentsChanged);
  }

  void _recentsChanged() {
    if (mounted) setState(() {});
  }

  /// At rest the field shows the short address; typing starts from the whole
  /// one, selected.
  void _addressFocusChanged() {
    final url = _home ? '' : _view!.url;
    if (_addressFocus.hasFocus) {
      final edit = _addressDraft ?? url;
      _address.value = TextEditingValue(
        text: edit,
        selection: TextSelection(baseOffset: 0, extentOffset: edit.length),
      );
    } else {
      _address.text = shownUrl(url);
    }
    setState(() {});
  }

  /// A new tab opens with its address field ready to type.
  void _focusBlank() {
    if (!widget.visible || !_home || _view == null) return;
    final id = tabs.where((tab) => tab.active).firstOrNull?.id ?? 0;
    if (_focusedBlank == id) return;
    _focusedBlank = id;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted && widget.visible && _home) _addressFocus.requestFocus();
    });
  }

  @override
  void didUpdateWidget(PhoneBrowser oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.machineId != widget.machineId ||
        oldWidget.bridge != widget.bridge) {
      _release(oldWidget.bridge, oldWidget.machineId, _profile, _view);
      _profile = '';
      _profiles = null;
      if (oldWidget.bridge != widget.bridge) {
        _stopVideo();
        _startVideo();
      }
      _resetBrowser();
    }
    if (widget.visible != oldWidget.visible) {
      _video?.visible(widget.visible);
      _notifyWorkspace();
    }
    if (!widget.visible && oldWidget.visible) {
      _stopAudio(forget: true);
      _takeover = null;
      if (!_changingTab) {
        _release(widget.bridge, widget.machineId, _profile, _view);
      }
    } else if (widget.visible && !oldWidget.visible) {
      _focusBlank();
      if (_view case final view?) _noteWaiting(view);
      _maybeAutoTake();
    }
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    _appActive = state == AppLifecycleState.resumed;
    if (!_appActive) _stopAudio(forget: true);
  }

  void _stopAudio({bool forget = false}) {
    _audioId++;
    _unmuted = false;
    _audioBusy = false;
    _audioBackoff?.cancel();
    _audioBackoff = null;
    if (forget) {
      _wantsAudio = false;
      _audioDelay = 1;
    }
    unawaited(_audio.invokeMethod<void>('stop').catchError((Object _) {}));
  }

  void _audioInterrupted() {
    _stopAudio();
    _audioBackoff = Timer(Duration(seconds: _audioDelay), () {
      _audioBackoff = null;
    });
    if (_audioDelay < 16) _audioDelay *= 2;
  }

  // The next audio packet can start the player again; never resend a packet.
  Future<void> _playAudio(String data, int sampleRate, int channels) async {
    if (defaultTargetPlatform != TargetPlatform.android ||
        !_wantsAudio ||
        !widget.visible ||
        !_appActive ||
        !_hasStatus ||
        _audioBusy ||
        _audioBackoff != null) {
      return;
    }
    final id = _audioId;
    _audioBusy = true;
    try {
      if (sampleRate != 48000 || channels != 2) return;
      final pcm = base64Decode(data);
      if (pcm.isEmpty || pcm.length > 192000 || pcm.length % 4 != 0) return;
      if (!_unmuted) {
        await const PhoneAudioRoutes(
          AudioDirection.output,
        ).acquire(PhonePreferencesScope.read(context)?.value?.audioOutput);
        if (id != _audioId) return;
        _unmuted = true;
      }
      await _audio.invokeMethod<void>('push', pcm);
      if (id == _audioId) _audioDelay = 1;
    } catch (_) {
      if (id == _audioId) _audioInterrupted();
    } finally {
      if (id == _audioId) _audioBusy = false;
    }
  }

  Future<void> _flushAudio() async {
    if (!_unmuted) return;
    final id = _audioId;
    try {
      await _audio.invokeMethod<void>('flush');
    } catch (_) {
      if (id == _audioId) _audioInterrupted();
    }
  }

  void _invalidatePicture({bool clear = false}) {
    _pictureTarget = Object();
    _pendingFrame = null;
    // The next live picture enables pointing again, even if it looks the same.
    _video?.reportNext();
    if (clear) {
      _frame?.dispose();
      _frame = null;
      _videoShown = null;
    }
  }

  void _showView(api.PhoneBrowserView view, {bool streamed = false}) {
    final previous = _view;
    final sameSession = previous?.session == view.session;
    if ((!streamed && (!sameSession || !_hasStatus)) ||
        (sameSession && view.revision < previous!.revision)) {
      return;
    }
    final oldTab = _activeTab?.id;
    _view = view;
    final changedTab = !sameSession || oldTab != _activeTab?.id;
    final moved = view.url != previous?.url;
    if (changedTab ||
        moved ||
        view.viewportWidth != previous?.viewportWidth ||
        view.viewportHeight != previous?.viewportHeight) {
      _invalidatePicture(clear: changedTab);
    }
    if (changedTab) {
      _addressDraft = null;
      _focusedBlank = null;
    }
    if (moved) _recents.visit(view.url, notify: false);
    if (!_addressFocus.hasFocus) {
      _address.text = _home ? '' : shownUrl(view.url);
    } else if (changedTab) {
      _addressFocusChanged();
    }
    if (_home) {
      _focusBlank();
    } else {
      _focusedBlank = null;
    }
    if (!widget.visible &&
        !_changingTab &&
        !listEquals(previous?.lease, view.lease)) {
      _release(widget.bridge, widget.machineId, _profile, view);
    }
    if (changedTab ||
        moved ||
        previous?.title != view.title ||
        previous?.running != view.running ||
        previous?.agentGrant != view.agentGrant ||
        previous?.heldElsewhere != view.heldElsewhere ||
        !listEquals(previous?.tabs, view.tabs) ||
        !listEquals(previous?.lease, view.lease)) {
      _notifyWorkspace();
    }
    _noteWaiting(view);
  }

  /// Who waits for you on this page, from the live view. It stays while you
  /// hold the page, so the bar still says who you hand it back to.
  void _noteWaiting(api.PhoneBrowserView view) {
    final asking = view.waitingForYou;
    if (!widget.visible) {
      _takeover = null;
      return;
    }
    if (asking == null) {
      _settledAsk = null;
      if (view.lease.isEmpty && !_busy) _takeover = null;
      return;
    }
    final key = '${asking.chatId}:${asking.botId ?? ''}';
    if (key == _takeover?.key || key == _settledAsk) return;
    final botId = asking.botId;
    _takeover = (key: key, botId: botId, who: _botNames[botId]);
    _handedBack = false;
    if (botId != null && !_botNames.containsKey(botId)) {
      unawaited(_nameAsker(botId));
    }
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _maybeAutoTake();
    });
  }

  /// Reads the asking bot's name for the bar; quiet when it can't.
  Future<void> _nameAsker(String botId) async {
    final bridge = widget.bridge;
    final machine = widget.machineId;
    _botNames[botId] = null;
    try {
      final bots = await bridge.listBots(machine);
      if (!mounted || bridge != widget.bridge || machine != widget.machineId) {
        return;
      }
      final name = bots.where((bot) => bot.id == botId).firstOrNull?.name;
      setState(() {
        _botNames[botId] = name;
        if (_takeover case final takeover? when takeover.botId == botId) {
          _takeover = (key: takeover.key, botId: botId, who: name);
        }
      });
    } catch (_) {
      // Quiet: the bar says "Your agent" instead.
      _botNames.remove(botId);
    }
  }

  /// Gives the page back to the agent that asked you to take over.
  Future<void> _handBack() async {
    final takeover = _takeover;
    final view = _view;
    if (takeover == null || view == null || _busy || !_live) return;
    final browser = _browserId;
    final watch = _watchId;
    final machine = widget.machineId;
    final profile = _profile;
    final bridge = widget.bridge;
    _setBusy(true);
    try {
      var lease = view.lease;
      if (lease.isEmpty) {
        // Only the person holding the page can hand it back.
        final taken = await bridge.phoneBrowserControl(
          machine,
          true,
          const [],
          profile: profile,
        );
        lease = taken.lease;
        if (lease.isEmpty) throw StateError('No lease');
      }
      final released = await bridge.phoneBrowserControl(
        machine,
        false,
        lease,
        profile: profile,
      );
      if (!_sameBrowser(browser) || watch != _watchId) return;
      setState(() {
        _handedBack = true;
        _settledAsk = takeover.key;
        _takeover = null;
        _showView(released);
      });
      final host = Uri.tryParse(view.url)?.host ?? '';
      final site = host.startsWith('www.') ? host.substring(4) : host;
      final who = takeover.who ?? 'your agent';
      _showNotice(
        site.isEmpty
            ? 'Handed the page back to $who.'
            : 'Handed $site back to $who.',
      );
    } catch (_) {
      if (_sameBrowser(browser)) {
        _showNotice("Couldn't hand back the browser.");
      }
    } finally {
      if (_sameBrowser(browser)) _setBusy(false);
    }
  }

  void _retryWatch() {
    _watchRetry = Timer(
      Duration(seconds: _watchDelay),
      () => _connect(refreshProfiles: true),
    );
    if (_watchDelay < 16) _watchDelay *= 2;
  }

  Future<void> _readProfiles(int watch, String machine) async {
    try {
      final roster = BrowserProfiles.decode(
        await widget.bridge.phoneBrowserProfiles(machine),
      );
      if (!mounted || watch != _watchId) return;
      setState(() {
        _profiles = roster;
        if (_profile != 'sandbox' &&
            !roster.profiles.any((profile) => profile.id == _profile)) {
          _release(widget.bridge, machine, _profile, _view);
          _profile = roster.defaultProfile;
          _resetBrowser();
        } else {
          _startWatch(watch, machine, _profile);
        }
      });
      _notifyWorkspace();
    } catch (_) {
      if (!mounted || watch != _watchId) return;
      setState(() => _connectionEnded = true);
      _notifyWorkspace();
      _retryWatch();
    }
  }

  void _connect({bool refreshProfiles = false}) {
    final watch = ++_watchId;
    _watchRetry?.cancel();
    unawaited(_watch?.cancel());
    _watch = null;
    _hasStatus = false;
    _invalidatePicture();
    final machine = widget.machineId;
    if (refreshProfiles || _profile.isEmpty) {
      unawaited(_readProfiles(watch, machine));
    } else {
      _startWatch(watch, machine, _profile);
    }
  }

  void _startWatch(int watch, String machine, String profile) {
    void ended() {
      if (!mounted || watch != _watchId) return;
      ++_watchId;
      unawaited(_watch?.cancel());
      _watch = null;
      _invalidatePicture();
      _stopAudio();
      setState(() {
        _hasStatus = false;
        _connectionEnded = true;
      });
      _notifyWorkspace();
      _retryWatch();
    }

    try {
      _watch = widget.bridge
          .phoneWatchBrowser(machine, profile: profile, live: _video)
          .listen(
            (update) {
              if (!mounted || watch != _watchId) return;
              switch (update) {
                case api.PhoneBrowserUpdate_View(:final view):
                  if (!_hasStatus) _notifyWorkspace();
                  setState(() {
                    _hasStatus = true;
                    _connectionEnded = false;
                    _showView(view, streamed: true);
                  });
                  _maybeAutoTake();
                case api.PhoneBrowserUpdate_Frame(
                  :final tab,
                  :final data,
                  :final width,
                  :final height,
                  :final replayed,
                ):
                  if (!_hasStatus || tab != _activeTab?.id) return;
                  final view = _view!;
                  if (!replayed &&
                      (width != view.viewportWidth ||
                          height != view.viewportHeight)) {
                    return;
                  }
                  _pendingFrame = (
                    target: _pictureTarget,
                    data: data,
                    width: width,
                    height: height,
                    replayed: replayed,
                  );
                  unawaited(_frameDecode = _decodeFrames());
                case api.PhoneBrowserUpdate_Live(
                  :final width,
                  :final height,
                  :final above,
                  :final below,
                  :final decoder,
                  :final hardware,
                ):
                  if (!_hasStatus || _texture == null) return;
                  if (decoder != _videoDecoder) {
                    _videoDecoder = decoder;
                    debugPrint(
                      'browser: live video decoder '
                      '${decoder.isEmpty ? 'starting' : decoder} '
                      '(${hardware ? 'hardware' : 'software'})',
                    );
                  }
                  final view = _view!;
                  _watchDelay = 1;
                  setState(() {
                    _videoShown = (
                      width: width,
                      height: height,
                      above: above,
                      below: below,
                    );
                    _frameTarget = _pictureTarget;
                    _width = view.viewportWidth.toDouble();
                    _height = view.viewportHeight.toDouble();
                  });
                case api.PhoneBrowserUpdate_Audio(
                  :final data,
                  :final sampleRate,
                  :final channels,
                ):
                  unawaited(_playAudio(data, sampleRate, channels));
                case api.PhoneBrowserUpdate_Gap():
                  setState(_invalidatePicture);
                  unawaited(_flushAudio());
                case api.PhoneBrowserUpdate_Error():
                  ended();
              }
            },
            onError: (Object _) => ended(),
            onDone: ended,
          );
    } catch (_) {
      ended();
    }
  }

  // Keep at most the newest waiting frame while one is being decoded.
  Future<void> _decodeFrames() async {
    // Keep in step with the runtime's supported browser viewport.
    const maxWidth = 2560;
    const maxHeight = 1600;
    if (_decoding) return;
    _decoding = true;
    while (true) {
      final frame = _pendingFrame;
      if (frame == null) break;
      _pendingFrame = null;
      // The runtime advertises the viewport in CSS pixels, not bitmap pixels.
      if (frame.width <= 0 ||
          frame.width > maxWidth ||
          frame.height <= 0 ||
          frame.height > maxHeight) {
        continue;
      }
      try {
        final image = await decodeToolJpeg(frame.data);
        if (image == null) continue;
        if (!mounted || !identical(frame.target, _pictureTarget)) {
          image.dispose();
          continue;
        }
        _watchDelay = 1;
        setState(() {
          _frame?.dispose();
          _frame = image;
          // The stream sends JPEG pictures only while no live ones arrive.
          _videoShown = null;
          _frameTarget = frame.replayed ? null : frame.target;
          _width = frame.width.toDouble();
          _height = frame.height.toDouble();
        });
      } catch (_) {
        // A bad frame does not replace the last good one.
      }
    }
    _decoding = false;
  }

  void _release(
    KantoBridge bridge,
    String machine,
    String profile,
    api.PhoneBrowserView? view,
  ) {
    if (view == null || view.lease.isEmpty) return;
    unawaited(
      bridge
          .phoneBrowserControl(machine, false, view.lease, profile: profile)
          .catchError((Object _) => view),
    );
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    HardwareKeyboard.instance.removeHandler(_hardwareKey);
    _fling?.dispose();
    _stopVideo();
    _recents.removeListener(_recentsChanged);
    _stopAudio(forget: true);
    _release(widget.bridge, widget.machineId, _profile, _view);
    _watchId++;
    _watchRetry?.cancel();
    unawaited(_watch?.cancel());
    _pendingFrame = null;
    _frame?.dispose();
    _address.dispose();
    _addressFocus.removeListener(_addressFocusChanged);
    _addressFocus.dispose();
    _pageText.dispose();
    _pageFocus.dispose();
    super.dispose();
  }

  void _showNotice(String message) {
    if (widget.visible && _appActive) {
      showPhoneBanner(context, message);
    }
  }

  bool _sameBrowser(int id) => mounted && _browserId == id;

  void _setBusy(bool busy) {
    setState(() => _busy = busy);
    _notifyWorkspace();
  }

  void _maybeAutoTake() {
    if (_live &&
        !_busy &&
        _view?.running == true &&
        _view?.lease.isEmpty == true &&
        _view?.heldElsewhere != true &&
        _view?.agentBusy != true &&
        !_handedBack &&
        _view?.agentGrant != 'full') {
      unawaited(_takeControl(explicit: false));
    }
  }

  String? get _inputTarget {
    final tab = _activeTab;
    return tab == null ? null : '${_view!.session}:${tab.id}';
  }

  Future<void> _scroll(bool up) async {
    final target = _inputTarget;
    if (target == null || !_canAct) return;
    await _act(
      up ? api.PhoneBrowserAction.scrollUp : api.PhoneBrowserAction.scrollDown,
      text: target,
    );
  }

  Future<bool> _act(
    api.PhoneBrowserAction action, {
    String text = '',
    double x = 0,
    double y = 0,
  }) async {
    // The Tools sheet can issue tab commands before Browser is shown.
    final tabCommand =
        action == api.PhoneBrowserAction.newTab ||
        action == api.PhoneBrowserAction.selectTab ||
        action == api.PhoneBrowserAction.closeTab;
    if (_busy || (!widget.visible && !tabCommand)) return false;
    if (!_hasStatus || _profile.isEmpty) {
      _showNotice("Couldn't open the browser.");
      return false;
    }
    final browser = _browserId;
    final watch = _watchId;
    final machine = widget.machineId;
    final profile = _profile;
    final bridge = widget.bridge;
    _handedBack = false;
    _changingTab = tabCommand;
    _setBusy(true);
    _wantsAudio = _appActive;
    List<int>? usedLease;
    try {
      if (_view?.lease.isEmpty == true) {
        if (action != api.PhoneBrowserAction.navigate && !tabCommand) {
          return false;
        }
        final taken = await bridge.phoneBrowserControl(
          machine,
          true,
          const [],
          profile: profile,
        );
        if (!_sameBrowser(browser) ||
            (!widget.visible && !tabCommand) ||
            watch != _watchId) {
          _release(bridge, machine, profile, taken);
          return false;
        }
        setState(() => _showView(taken));
      }
      final lease = _view?.lease;
      if (lease == null || lease.isEmpty) return false;
      usedLease = lease;
      final result = await bridge.phoneBrowserInput(
        machine,
        lease,
        action,
        profile: profile,
        text: text,
        x: x,
        y: y,
      );
      if (!_sameBrowser(browser)) return false;
      if (watch == _watchId) setState(() => _showView(result));
      return true;
    } catch (_) {
      if (_sameBrowser(browser) && watch == _watchId) {
        final message = switch (action) {
          api.PhoneBrowserAction.navigate ||
          api.PhoneBrowserAction.reload => "Couldn't open the page.",
          api.PhoneBrowserAction.back => "Couldn't go back.",
          api.PhoneBrowserAction.forward => "Couldn't go forward.",
          api.PhoneBrowserAction.newTab => "Couldn't open a new tab.",
          api.PhoneBrowserAction.selectTab => "Couldn't switch tabs.",
          api.PhoneBrowserAction.closeTab => "Couldn't close the tab.",
          api.PhoneBrowserAction.type => "Couldn't type that.",
          api.PhoneBrowserAction.press ||
          api.PhoneBrowserAction.click => "Couldn't tap that.",
          api.PhoneBrowserAction.scrollUp ||
          api.PhoneBrowserAction.scrollDown => null,
        };
        if (message != null) _showNotice(message);
      }
      return false;
    } finally {
      final releaseHidden =
          tabCommand && _sameBrowser(browser) && !widget.visible;
      if (releaseHidden && usedLease != null) {
        try {
          final released = await bridge.phoneBrowserControl(
            machine,
            false,
            usedLease,
            profile: profile,
          );
          if (_sameBrowser(browser) && watch == _watchId) {
            setState(() => _showView(released));
          }
        } catch (_) {
          // Releasing control for a hidden tool is best effort.
        }
      }
      if (_sameBrowser(browser)) {
        _changingTab = false;
        _setBusy(false);
        if (releaseHidden) _maybeAutoTake();
      }
    }
  }

  Future<void> _navigate(String input) async {
    final value = input.trim();
    if (value.isEmpty || _busy) return;
    final url = browserAddress(value);
    if (url == null) {
      _showNotice("Couldn't open that address.");
      return;
    }
    final browser = _browserId;
    _addressDraft = input;
    FocusScope.of(context).unfocus();
    if (await _act(api.PhoneBrowserAction.navigate, text: url) &&
        _sameBrowser(browser) &&
        _addressDraft == input) {
      _addressDraft = null;
      if (!_addressFocus.hasFocus) {
        _address.text = _home ? '' : shownUrl(_view!.url);
      }
    }
  }

  Future<void> _sendText() async {
    final text = _pageText.text;
    final browser = _browserId;
    if (text.isEmpty) return;
    // On the live channel first; what did not go there is typed over HTTP.
    final lease = _view?.lease;
    final rest = lease == null || lease.isEmpty
        ? text
        : _video?.text(lease, text) ?? text;
    final sent =
        rest.isEmpty || await _act(api.PhoneBrowserAction.type, text: rest);
    if (!_sameBrowser(browser) || _pageText.text != text) return;
    if (sent) {
      _pageText.clear();
    } else if (rest != text) {
      // Keep only the part the page did not get.
      _pageText.text = rest;
    } else {
      return;
    }
    setState(() {});
  }

  void _resetBrowser() {
    _recents.removeListener(_recentsChanged);
    _followRecents();
    _browserId++;
    _changingTab = false;
    _busy = false;
    _stopAudio(forget: true);
    _view = null;
    _takeover = null;
    _settledAsk = null;
    _botNames.clear();
    _handedBack = false;
    _invalidatePicture(clear: true);
    _addressDraft = null;
    _address.clear();
    _pageText.clear();
    _controls = false;
    _focusedBlank = null;
    _connectionEnded = false;
    _watchDelay = 1;
    _connect();
    _notifyWorkspace();
  }

  void _selectProfile(String profile) {
    if (_busy || profile == _profile) return;
    _release(widget.bridge, widget.machineId, _profile, _view);
    setState(() {
      _profile = profile;
      _resetBrowser();
    });
  }

  Future<void> _setGrant(String grant) async {
    if (_busy || !_live || _profile.isEmpty) return;
    final browser = _browserId;
    final machine = widget.machineId;
    final profile = _profile;
    _setBusy(true);
    try {
      await widget.bridge.phoneBrowserGrant(machine, profile, grant);
    } catch (_) {
      if (_sameBrowser(browser) && _view?.agentGrant != grant) {
        _showNotice("Couldn't change access.");
      }
    } finally {
      if (_sameBrowser(browser)) _setBusy(false);
    }
  }

  Future<void> _takeControl({required bool explicit}) async {
    if (_busy || !_live || _profile.isEmpty) return;
    final browser = _browserId;
    final watch = _watchId;
    final machine = widget.machineId;
    final profile = _profile;
    final bridge = widget.bridge;
    if (explicit) {
      _handedBack = false;
    }
    _setBusy(true);
    try {
      final view = await bridge.phoneBrowserControl(
        machine,
        true,
        const [],
        profile: profile,
      );
      if (!_sameBrowser(browser) || !widget.visible || watch != _watchId) {
        _release(bridge, machine, profile, view);
        return;
      }
      setState(() => _showView(view));
    } catch (_) {
      if (explicit && _sameBrowser(browser)) {
        _showNotice("Couldn't take control.");
      }
    } finally {
      if (_sameBrowser(browser)) _setBusy(false);
    }
  }

  Widget _button(
    String label,
    VoidCallback? onPressed, {
    bool selected = false,
    bool outlined = false,
  }) {
    final colors = KantoColors.of(context);
    return TextButton(
      style: TextButton.styleFrom(
        foregroundColor: colors.textSecondary,
        backgroundColor: selected
            ? colors.selected
            : outlined
            ? colors.raised
            : null,
        minimumSize: const Size(44, 30),
        padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4),
        tapTargetSize: MaterialTapTargetSize.shrinkWrap,
        shape: RoundedRectangleBorder(
          borderRadius: BorderRadius.circular(4),
          side: outlined ? BorderSide(color: colors.border) : BorderSide.none,
        ),
        textStyle: const TextStyle(
          fontFamily: 'Phone Sans',
          fontSize: 13,
          letterSpacing: 0,
        ),
      ),
      onPressed: onPressed,
      child: Text(label),
    );
  }

  /// Browser-owned controls hosted by the tools frame's bottom More sheet.
  List<Widget> moreActions(Widget Function(String, VoidCallback?) action) {
    final colors = KantoColors.of(context);
    return [
      if (_live && _running && _view?.lease.isEmpty == true)
        action(
          'Take control',
          _busy ? null : () => _takeControl(explicit: true),
        ),
      if (_connectionEnded || _view?.running == false)
        action(
          _connectionEnded ? 'Reconnect' : 'Refresh',
          _busy
              ? null
              : () {
                  _watchDelay = 1;
                  setState(() => _connect(refreshProfiles: true));
                  _notifyWorkspace();
                },
        ),
      DefaultTextStyle(
        style: TextStyle(
          fontFamily: Theme.of(context).textTheme.bodyMedium?.fontFamily,
          color: colors.textSecondary,
          fontSize: 12,
          letterSpacing: 0,
        ),
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 10.8, vertical: 10),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              _profileRow(colors),
              const SizedBox(height: 10),
              Row(
                mainAxisAlignment: MainAxisAlignment.spaceBetween,
                children: [
                  const Expanded(child: Text('Agent access')),
                  Container(
                    decoration: BoxDecoration(
                      border: Border.all(color: colors.border),
                      borderRadius: BorderRadius.circular(6),
                    ),
                    clipBehavior: Clip.antiAlias,
                    child: Row(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        for (final entry in [
                          ('Off', 'none'),
                          ('Watch', 'read_only'),
                          ('Use', 'full'),
                        ])
                          Semantics(
                            label: 'Agent access: ${entry.$1}',
                            selected: _view?.agentGrant == entry.$2,
                            child: Container(
                              decoration: BoxDecoration(
                                border: entry.$1 == 'Off'
                                    ? null
                                    : Border(
                                        left: BorderSide(color: colors.border),
                                      ),
                              ),
                              child: TextButton(
                                onPressed: _busy || !_live
                                    ? null
                                    : () => _setGrant(entry.$2),
                                style: TextButton.styleFrom(
                                  minimumSize: const Size(0, 30),
                                  padding: const EdgeInsets.symmetric(
                                    horizontal: 10,
                                    vertical: 4,
                                  ),
                                  tapTargetSize:
                                      MaterialTapTargetSize.shrinkWrap,
                                  shape: const RoundedRectangleBorder(),
                                  foregroundColor: colors.textSecondary,
                                  backgroundColor: _view?.agentGrant == entry.$2
                                      ? colors.selected
                                      : null,
                                  textStyle: const TextStyle(
                                    fontFamily: 'Phone Sans',
                                    fontSize: 12,
                                    letterSpacing: 0,
                                  ),
                                ),
                                child: Text(entry.$1),
                              ),
                            ),
                          ),
                      ],
                    ),
                  ),
                ],
              ),
            ],
          ),
        ),
      ),
    ];
  }

  /// The profile as a value row (`Profile  Work ›`) that opens a sheet of
  /// the saved profiles and Sandbox.
  Widget _profileRow(KantoColors colors) {
    final choices = [
      for (final (:id, name: label)
          in _profiles?.profiles ?? <SavedBrowserProfile>[])
        PhoneChoice(id, label),
      if (_profiles != null) const PhoneChoice('sandbox', 'Sandbox'),
    ];
    final current = choices
        .where((choice) => choice.value == _profile)
        .firstOrNull;
    final enabled = !_busy && choices.isNotEmpty;
    return Semantics(
      button: true,
      enabled: enabled,
      label: 'Profile',
      value: current?.label,
      excludeSemantics: true,
      child: InkWell(
        onTap: enabled
            ? () async {
                final picked = await showPhoneChoiceSheet<String>(
                  context,
                  title: 'Profile',
                  choices: choices,
                  selected: _profile,
                );
                if (picked != null && mounted && picked != _profile) {
                  _selectProfile(picked);
                }
              }
            : null,
        borderRadius: BorderRadius.circular(7.2),
        splashFactory: NoSplash.splashFactory,
        highlightColor: colors.hover,
        child: ConstrainedBox(
          constraints: const BoxConstraints(minHeight: 44),
          child: Row(
            children: [
              const Expanded(child: Text('Profile')),
              Text(
                current?.label ?? 'Browser profile',
                style: TextStyle(
                  color: current == null
                      ? colors.textMuted
                      : colors.textSecondary,
                ),
              ),
              const SizedBox(width: 5.4),
              MockIcon('chevron', size: 12.6, color: colors.textMuted),
            ],
          ),
        ),
      ),
    );
  }

  bool get hasPageKeyboard => _running;

  void togglePageKeyboard() {
    setState(() => _controls = !_controls);
    if (_controls) {
      _pageFocus.requestFocus();
    } else {
      _pageFocus.unfocus();
    }
  }

  Widget _pageInput() {
    final colors = KantoColors.of(context);
    return Column(
      mainAxisSize: MainAxisSize.min,
      children: [
        Container(
          color: colors.content,
          padding: const EdgeInsets.fromLTRB(12, 4, 12, 8),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              _button(
                'Send to page',
                _canAct && _pageText.text.isNotEmpty ? _sendText : null,
                outlined: true,
              ),
              const SizedBox(height: 4),
              SizedBox(
                height: 44,
                child: TextField(
                  controller: _pageText,
                  focusNode: _pageFocus,
                  autocorrect: false,
                  enableSuggestions: false,
                  textCapitalization: TextCapitalization.none,
                  onChanged: (_) {
                    setState(() {});
                  },
                  onSubmitted: (_) => _sendText(),
                  style: const TextStyle(fontSize: 14, letterSpacing: 0),
                  decoration: InputDecoration(
                    hintText: 'Text for the page',
                    filled: true,
                    fillColor: colors.workspaceCanvas,
                    contentPadding: const EdgeInsets.symmetric(horizontal: 12),
                    enabledBorder: OutlineInputBorder(
                      borderRadius: BorderRadius.circular(24),
                      borderSide: BorderSide(color: colors.border),
                    ),
                    focusedBorder: OutlineInputBorder(
                      borderRadius: BorderRadius.circular(24),
                      borderSide: BorderSide(color: colors.textPrimary),
                    ),
                  ),
                ),
              ),
            ],
          ),
        ),
        Container(
          width: double.infinity,
          padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 6),
          decoration: BoxDecoration(
            border: Border(top: BorderSide(color: colors.border)),
          ),
          child: Semantics(
            label: 'Page keys',
            child: Wrap(
              spacing: 4,
              runSpacing: 4,
              children: [
                for (final entry in [
                  ('Esc', 'Escape'),
                  ('Tab', 'Tab'),
                  ('Enter', 'Enter'),
                  ('Backspace', 'Backspace'),
                  ('←', 'ArrowLeft'),
                  ('↑', 'ArrowUp'),
                  ('↓', 'ArrowDown'),
                  ('→', 'ArrowRight'),
                ])
                  Semantics(
                    label: entry.$2,
                    child: _button(
                      entry.$1,
                      _canAct
                          ? () => _act(
                              api.PhoneBrowserAction.press,
                              text: entry.$2,
                            )
                          : null,
                    ),
                  ),
                _button(
                  'Scroll up',
                  _canAct && _inputTarget != null ? () => _scroll(true) : null,
                ),
                _button(
                  'Scroll down',
                  _canAct && _inputTarget != null ? () => _scroll(false) : null,
                ),
              ],
            ),
          ),
        ),
      ],
    );
  }

  /// The phone's one address pill: the site and its address at rest; tap it
  /// to type. Reload sits at its end; More holds the other controls.
  Widget _top() {
    final colors = KantoColors.of(context);
    final editing = _addressFocus.hasFocus;
    final page = !_home;
    return Stack(
      children: [
        ToolTop(
          child: Row(
            children: [
              Expanded(
                child: GestureDetector(
                  onTap: _addressFocus.requestFocus,
                  child: Container(
                    height: toolTouch,
                    padding: const EdgeInsets.only(left: 12.6, right: 3.6),
                    decoration: BoxDecoration(
                      color: editing
                          ? Color.lerp(colors.raised, colors.textPrimary, .08)
                          : colors.raised,
                      borderRadius: BorderRadius.circular(12.6),
                    ),
                    child: Row(
                      children: [
                        ToolIcon(
                          editing || !page ? ToolGlyph.search : ToolGlyph.globe,
                          size: 14.4,
                          stroke: 1.8,
                          color: colors.textSecondary,
                        ),
                        const SizedBox(width: 9),
                        Expanded(
                          child: TextField(
                            controller: _address,
                            focusNode: _addressFocus,
                            onSubmitted: _navigate,
                            onChanged: (value) {
                              _addressDraft = value;
                              setState(() {});
                            },
                            textInputAction: TextInputAction.go,
                            keyboardType: TextInputType.url,
                            autocorrect: false,
                            enableSuggestions: false,
                            style: toolText(colors.textPrimary),
                            decoration: InputDecoration(
                              isCollapsed: true,
                              filled: false,
                              border: InputBorder.none,
                              enabledBorder: InputBorder.none,
                              focusedBorder: InputBorder.none,
                              hintText: 'Search or enter address',
                              hintStyle: toolText(colors.textMuted),
                            ),
                          ),
                        ),
                        if (editing && _address.text.isNotEmpty)
                          TextFieldTapRegion(
                            child: ToolPress(
                              label: 'Clear',
                              radius: 9,
                              onTap: () {
                                setState(() {
                                  _addressDraft = '';
                                  _address.clear();
                                });
                              },
                              child: ToolIcon(
                                ToolGlyph.x,
                                stroke: 1.8,
                                color: colors.textSecondary,
                              ),
                            ),
                          )
                        else if (!editing && page)
                          ToolPress(
                            label: 'Reload',
                            radius: 9,
                            onTap: _canAct
                                ? () => _act(api.PhoneBrowserAction.reload)
                                : null,
                            child: ToolIcon(
                              ToolGlyph.reload,
                              size: 15.3,
                              stroke: 1.8,
                              color: colors.textSecondary.withValues(
                                alpha: _canAct ? 1 : .45,
                              ),
                            ),
                          ),
                      ],
                    ),
                  ),
                ),
              ),
            ],
          ),
        ),
        // The thin progress line at the foot of the top bar, only while the
        // page is busy.
        if (_busy)
          Positioned(
            left: 0,
            right: 0,
            bottom: 0,
            child: Opacity(
              opacity: phoneReducedMotion(context) ? .5 : 1,
              child: LinearProgressIndicator(
                minHeight: 2,
                value: phoneReducedMotion(context) ? 1 : null,
                color: colors.textPrimary,
                backgroundColor: Colors.transparent,
              ),
            ),
          ),
      ],
    );
  }

  /// The agent that asked you to take over waits here until you hand back.
  Widget _takeoverBar(KantoColors colors, String? who) => Container(
    constraints: const BoxConstraints(minHeight: 44),
    padding: const EdgeInsets.fromLTRB(14.4, 6, 10.8, 6),
    decoration: BoxDecoration(
      border: Border(bottom: BorderSide(color: colors.border)),
    ),
    child: Semantics(
      container: true,
      liveRegion: true,
      child: Row(
        children: [
          Expanded(
            child: Text(
              '${who ?? 'Your agent'} is waiting for you',
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: toolText(colors.textSecondary, size: 12),
            ),
          ),
          const SizedBox(width: 10),
          FilledButton(
            onPressed: _busy || !_live ? null : _handBack,
            style: FilledButton.styleFrom(minimumSize: const Size(0, 44)),
            child: const Text('Hand back'),
          ),
        ],
      ),
    ),
  );

  /// One quiet line while an agent's command runs in this browser.
  Widget _busyLine(KantoColors colors) => Padding(
    padding: const EdgeInsets.fromLTRB(14.4, 6, 14.4, 6),
    child: Semantics(
      container: true,
      liveRegion: true,
      child: Row(
        children: [
          ToolBusyDot(color: colors.link),
          const SizedBox(width: 6),
          Expanded(
            child: Text(
              'An agent is using it',
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: toolText(colors.textSecondary, size: 11),
            ),
          ),
        ],
      ),
    ),
  );

  Widget _recentPages(KantoColors colors) {
    final urls = _recents.urls;
    if (urls.isEmpty) return const SizedBox.expand();
    return ListView(
      padding: const EdgeInsets.fromLTRB(14.4, 18, 14.4, 12),
      children: [
        Semantics(
          header: true,
          child: Padding(
            padding: const EdgeInsets.only(bottom: 6),
            child: Text('Recent', style: toolText(colors.textMuted, size: 12)),
          ),
        ),
        for (final url in urls)
          TextFieldTapRegion(
            child: TextButton(
              onPressed: _busy ? null : () => _navigate(url),
              style: TextButton.styleFrom(
                minimumSize: const Size(0, 54),
                padding: const EdgeInsets.symmetric(
                  horizontal: 7.2,
                  vertical: 6,
                ),
                alignment: Alignment.centerLeft,
              ),
              child: Row(
                children: [
                  Container(
                    width: 32,
                    height: 32,
                    alignment: Alignment.center,
                    decoration: BoxDecoration(
                      color: colors.raised,
                      borderRadius: BorderRadius.circular(9),
                    ),
                    child: ToolIcon(
                      ToolGlyph.globe,
                      color: colors.textSecondary,
                    ),
                  ),
                  const SizedBox(width: 12.6),
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(
                          Uri.parse(url).host,
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: toolText(
                            colors.textPrimary,
                            weight: FontWeight.w600,
                          ),
                        ),
                        if (shownUrl(url) != Uri.parse(url).host)
                          Text(
                            shownUrl(url),
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: toolText(colors.textMuted, size: 11.7),
                          ),
                      ],
                    ),
                  ),
                ],
              ),
            ),
          ),
      ],
    );
  }

  /// The live picture, while it is the one shown and has a texture.
  ({int width, int height, int above, int below})? get _shownVideo =>
      _texture == null ? null : _videoShown;

  /// The texture, cut to the page: the rows painted above and below it never
  /// show.
  Widget _videoPicture(
    ({int width, int height, int above, int below}) video,
    Size size,
  ) {
    final scale = size.height / (video.height - video.above - video.below);
    return Stack(
      children: [
        Positioned(
          left: 0,
          top: -video.above * scale,
          width: size.width,
          height: video.height * scale,
          child: Texture(textureId: _texture!),
        ),
      ],
    );
  }

  /// Moves the page under a finger at [at] by [delta] on the picture shown at
  /// [size], on the live channel. False when it did not go there.
  bool _panPage(Offset at, Size size, Offset delta) {
    final view = _view;
    final video = _video;
    if (view == null || video == null || view.lease.isEmpty) return false;
    return video.pan(
      view.lease,
      at.dx,
      at.dy,
      size.width,
      size.height,
      delta.dx,
      delta.dy,
      view.viewportWidth.toDouble(),
    );
  }

  /// After a live drag the page glides on as an Android list does.
  void _flingPage(Offset at, Size size, double velocity) {
    _fling?.dispose();
    _fling = null;
    if (velocity.abs() < kMinFlingVelocity) return;
    final fling = AnimationController.unbounded(vsync: this);
    var last = 0.0;
    fling.addListener(() {
      final moved = fling.value - last;
      last = fling.value;
      if (!_canPoint || !_panPage(at, size, Offset(0, moved))) fling.stop();
    });
    _fling = fling;
    unawaited(
      fling.animateWith(
        ClampingScrollSimulation(position: 0, velocity: velocity),
      ),
    );
  }

  void _stopFling() => _fling?.stop();

  /// Whether hardware keys go to the page now: it is on screen and ready, and
  /// no text field has them.
  bool _keysToPage() {
    if (!mounted || !widget.visible || !_canPoint || _home) return false;
    if (ModalRoute.of(context)?.isCurrent == false) return false;
    final focused = FocusManager.instance.primaryFocus?.context;
    return focused == null ||
        (focused.widget is! EditableText &&
            focused.findAncestorStateOfType<EditableTextState>() == null);
  }

  /// A hardware keyboard key: on the live channel, else typed or pressed over
  /// HTTP. A key that went down on the channel goes up there, wherever the
  /// focus is by then.
  bool _hardwareKey(KeyEvent event) {
    final video = _video;
    final lease = _view?.lease;
    if (video == null || lease == null || lease.isEmpty) return false;
    final up = event is KeyUpEvent;
    if (!up && !_keysToPage()) return false;
    final keyboard = HardwareKeyboard.instance;
    final shortcut = keyboard.isControlPressed || keyboard.isMetaPressed;
    final usage = event.physicalKey.usbHidUsage;
    if (video.key(
      lease,
      usage: usage,
      character: up ? null : event.character,
      down: !up,
      shift: keyboard.isShiftPressed,
      shortcut: shortcut,
    )) {
      return true;
    }
    return !up && _keyOverHttp(event, usage, shortcut);
  }

  /// Paste types the clipboard; other text is typed and named keys pressed.
  bool _keyOverHttp(KeyEvent event, int usage, bool shortcut) {
    if (shortcut && event.logicalKey == LogicalKeyboardKey.keyV) {
      if (event is KeyDownEvent) unawaited(_pasteToPage());
      return true;
    }
    final text = event.character;
    if (!shortcut &&
        text != null &&
        text.isNotEmpty &&
        !text.runes.any((rune) => rune < 0x20 || rune == 0x7f)) {
      unawaited(_act(api.PhoneBrowserAction.type, text: text));
      return true;
    }
    final name = _video?.keyName(usage);
    const modifiers = {'Shift', 'Control', 'Alt', 'Meta', 'CapsLock'};
    if (shortcut || name == null || modifiers.contains(name)) return false;
    unawaited(_act(api.PhoneBrowserAction.press, text: name));
    return true;
  }

  Future<void> _pasteToPage() async {
    final text = (await Clipboard.getData(Clipboard.kTextPlain))?.text;
    if (!mounted || text == null || text.isEmpty) return;
    await _act(api.PhoneBrowserAction.type, text: text);
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return CallbackShortcuts(
      bindings: {
        const SingleActivator(LogicalKeyboardKey.escape): () {
          if (_addressFocus.hasFocus) _addressFocus.unfocus();
        },
      },
      child: Column(
        children: [
          _top(),
          if (_takeover case final takeover? when !_home)
            _takeoverBar(colors, takeover.who)
          else if (_view?.agentBusy == true && !_home)
            _busyLine(colors),
          Expanded(
            child: ColoredBox(
              color: colors.workspaceCanvas,
              child: _home
                  ? _recentPages(colors)
                  : _frame == null && _shownVideo == null
                  ? const SizedBox.expand()
                  : LayoutBuilder(
                      builder: (context, constraints) {
                        final image = _frame;
                        final video = _shownVideo;
                        final Size source;
                        if (video != null) {
                          source = Size(
                            video.width.toDouble(),
                            (video.height - video.above - video.below)
                                .toDouble(),
                          );
                        } else if (image != null) {
                          source = Size(
                            image.width.toDouble(),
                            image.height.toDouble(),
                          );
                        } else {
                          return const SizedBox.expand();
                        }
                        final size = applyBoxFit(
                          BoxFit.contain,
                          source,
                          constraints.biggest,
                        ).destination;
                        final bounds = Offset.zero & size;
                        final picture = _pictureTarget;
                        final target = _inputTarget;
                        final width = _width;
                        final height = _height;
                        final ready = _canPoint && target != null;
                        bool current() =>
                            _canPoint && identical(picture, _pictureTarget);
                        return Align(
                          alignment: Alignment.topCenter,
                          child: SizedBox.fromSize(
                            size: size,
                            child: GestureDetector(
                              onTapDown: !ready ? null : (_) => _stopFling(),
                              onTapUp: !ready
                                  ? null
                                  : (tap) {
                                      if (!current() ||
                                          !bounds.contains(tap.localPosition)) {
                                        return;
                                      }
                                      final point = tap.localPosition;
                                      if (_video?.tap(
                                            _view!.lease,
                                            point.dx,
                                            point.dy,
                                            size.width,
                                            size.height,
                                          ) ==
                                          true) {
                                        return;
                                      }
                                      unawaited(
                                        _act(
                                          api.PhoneBrowserAction.click,
                                          text: target,
                                          x: point.dx / size.width * width,
                                          y: point.dy / size.height * height,
                                        ),
                                      );
                                    },
                              onVerticalDragStart: !ready
                                  ? null
                                  : (_) {
                                      _stopFling();
                                      _panLive = false;
                                    },
                              onVerticalDragUpdate: !ready
                                  ? null
                                  : (drag) {
                                      if (!current()) return;
                                      if (_panPage(
                                        drag.localPosition,
                                        size,
                                        drag.delta,
                                      )) {
                                        _panLive = true;
                                      }
                                    },
                              onVerticalDragEnd: !ready
                                  ? null
                                  : (drag) {
                                      if (!current()) return;
                                      final velocity =
                                          drag.primaryVelocity ?? 0;
                                      if (_panLive) {
                                        _flingPage(
                                          drag.localPosition,
                                          size,
                                          velocity,
                                        );
                                        return;
                                      }
                                      unawaited(
                                        _act(
                                          velocity > 0
                                              ? api.PhoneBrowserAction.scrollUp
                                              : api
                                                    .PhoneBrowserAction
                                                    .scrollDown,
                                          text: target,
                                        ),
                                      );
                                    },
                              child: video != null
                                  ? _videoPicture(video, size)
                                  : RawImage(image: image, fit: BoxFit.contain),
                            ),
                          ),
                        );
                      },
                    ),
            ),
          ),
          if (_running && _controls) _pageInput(),
        ],
      ),
    );
  }
}

/// A base64 JPEG from the browser or a desktop as a picture, at most 1440
/// pixels on its long edge; null when it isn't a JPEG of a sane size.
Future<ui.Image?> decodeToolJpeg(String data) async {
  const sourceEdge = 4096;
  const sourcePixels = 4096 * 2560;
  const targetEdge = 1440;
  final bytes = base64Decode(data);
  // Inspect the dimensions before decoding pixels.
  if (bytes.length < 3 ||
      bytes[0] != 0xff ||
      bytes[1] != 0xd8 ||
      bytes[2] != 0xff) {
    return null;
  }
  final buffer = await ui.ImmutableBuffer.fromUint8List(bytes);
  try {
    final descriptor = await ui.ImageDescriptor.encoded(buffer);
    try {
      final width = descriptor.width;
      final height = descriptor.height;
      if (width <= 0 ||
          height <= 0 ||
          width > sourceEdge ||
          height > sourceEdge ||
          width * height > sourcePixels) {
        return null;
      }
      final edge = width > height ? width : height;
      final codec = await descriptor.instantiateCodec(
        targetWidth: edge > targetEdge
            ? (width * targetEdge / edge).ceil()
            : width,
        targetHeight: edge > targetEdge
            ? (height * targetEdge / edge).ceil()
            : height,
      );
      try {
        return (await codec.getNextFrame()).image;
      } finally {
        codec.dispose();
      }
    } finally {
      descriptor.dispose();
    }
  } finally {
    buffer.dispose();
  }
}
