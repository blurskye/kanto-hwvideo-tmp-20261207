import 'dart:async';

import 'package:flutter/material.dart';

import '../bridge.dart';
import '../phone_banner.dart';
import '../rust/api.dart' as api;

typedef PreferenceEdit =
    api.DevicePreferences? Function(api.DevicePreferences);

/// This phone's own settings. The app root loads them once; pages and chat views
/// read them from [PhonePreferencesScope], and a change rebuilds them.
class PhonePreferences extends ChangeNotifier {
  PhonePreferences(this._bridge);

  final KantoBridge _bridge;
  api.DevicePreferences? _value;
  api.DevicePreferences? _savedValue;
  Future<void> _save = Future.value();
  final _pending = <PreferenceEdit>[];
  Timer? _retry;
  int _read = 0;
  int _edit = 0;
  bool _disposed = false;
  bool _invalid = false;
  bool _resetting = false;

  bool get invalid => _invalid;
  bool get resetting => _resetting;

  api.DevicePreferences? get value => _value;

  bool get loaded => _savedValue != null;

  Future<void> load({bool waitForRetry = false}) {
    _retry?.cancel();
    return _load(++_read, 1, waitForRetry: waitForRetry);
  }

  Future<void> _load(int read, int delay, {bool waitForRetry = false}) async {
    final edit = _edit;
    await _save;
    bool current() => !_disposed && read == _read && edit == _edit;
    if (!current()) return;
    try {
      final saved = await _bridge.devicePreferences();
      if (!current()) return;
      _invalid = false;
      _savedValue = _value = saved;
      notifyListeners();
    } on InvalidPhonePreferences {
      if (!current()) return;
      _invalid = true;
      notifyListeners();
    } catch (_) {
      if (!current()) return;
      final pause = Duration(seconds: delay);
      final nextDelay = delay < 16 ? delay * 2 : delay;
      if (waitForRetry) {
        // Give startup routing one more chance to read the saved destination.
        await Future<void>.delayed(pause);
        if (current()) await _load(read, nextDelay);
      } else {
        _retry = Timer(pause, () => _load(read, nextDelay));
      }
    }
  }

  Future<bool> reset() async {
    if (_disposed || !_invalid || _resetting) return false;
    _resetting = true;
    _retry?.cancel();
    _read++;
    notifyListeners();
    final reset = _save.then((_) async {
      if (_disposed) return false;
      final defaults = await _bridge.devicePreferences(reset: true);
      if (_disposed) return false;
      _savedValue = defaults;
      _invalid = false;
      _publish();
      return true;
    });
    _save = reset.then<void>((_) {}, onError: (Object _) {});
    try {
      return await reset;
    } catch (_) {
      return false;
    } finally {
      _resetting = false;
      if (!_disposed) notifyListeners();
    }
  }

  void rememberChat(String machineId, int chatId) {
    final current = value;
    if (current == null || chatId <= 0) return;
    final chats = current.lastChats ?? const <api.RememberedChat>[];
    if (chats.any(
      (chat) => chat.machineId == machineId && chat.chatId == chatId,
    )) {
      return;
    }
    unawaited(
      update((saved) => saved.copyWith(
        lastChats: [
          for (final chat in saved.lastChats ?? const <api.RememberedChat>[])
            if (chat.machineId != machineId) chat,
          api.RememberedChat(machineId: machineId, chatId: chatId),
        ],
      )),
    );
  }

  List<api.PhoneModelSelection> get modelFavorites =>
      _savedValue?.modelFavorites ?? const [];

  /// Returns false if the change cannot be saved. The picker only sees saved choices.
  Future<bool> toggleModelFavorite(api.PhoneModelSelection choice) {
    final saved = _save.then((_) async {
      if (_disposed) return false;
      _edit++;
      final current = _savedValue;
      if (current == null) return false;
      final favorites = [...modelFavorites];
      if (!favorites.remove(choice)) {
        if (favorites.length >= 128) return false;
        favorites.add(choice);
      }
      final next = List<api.PhoneModelSelection>.unmodifiable(favorites);
      final updated = current.copyWith(modelFavorites: next);
      try {
        await _bridge.saveDevicePreferences(updated);
      } catch (_) {
        return false;
      }
      _savedValue = updated;
      _publish();
      return true;
    });
    _save = saved.then((_) {});
    return saved;
  }

  void _publish() {
    if (_disposed) return;
    _value = _pending.fold<api.DevicePreferences>(
      _savedValue!,
      (saved, edit) => edit(saved) ?? saved,
    );
    notifyListeners();
  }

  /// Applies each edit to the last saved value, not to another pending edit.
  /// A null result rejects the edit without writing it.
  Future<bool> update(
    PreferenceEdit edit, {
    ValueChanged<api.DevicePreferences>? onRejected,
  }) {
    if (_disposed || _savedValue == null) return Future.value(false);
    _edit++;
    _pending.add(edit);
    final saved = _save.then((_) async {
      try {
        final current = _savedValue!;
        final updated = edit(current);
        if (updated == null) {
          onRejected?.call(current);
          return false;
        }
        await _bridge.saveDevicePreferences(updated);
        _savedValue = updated;
        return true;
      } catch (_) {
        return false;
      } finally {
        _pending.removeAt(0);
        _publish();
      }
    });
    _save = saved.then((_) {});
    _publish();
    return saved;
  }

  @override
  void dispose() {
    _disposed = true;
    _retry?.cancel();
    super.dispose();
  }
}

/// Keeps feedback with the page action that started it, not with listeners.
/// Each result shows in the phone banner.
class PhoneSettingsFeedback {
  int _action = 0;

  /// Forgets the action in flight, so its late result shows nothing.
  void clear() => _action++;

  void Function(String?) begin(BuildContext context) {
    clear();
    hidePhoneBanner(context);
    final action = _action;
    return (message) {
      if (message == null || action != _action || !context.mounted) return;
      showPhoneBanner(context, message);
    };
  }

  Future<void> save(
    BuildContext context,
    PhonePreferences preferences,
    PreferenceEdit edit,
  ) async {
    final finish = begin(context);
    finish(await preferences.update(edit) ? null : saveFailure);
  }

  static const saveFailure = "Couldn't save.";
}

/// Provides [PhonePreferences] to the app, and rebuilds dependants when it changes.
class PhonePreferencesScope extends InheritedNotifier<PhonePreferences> {
  const PhonePreferencesScope({
    super.key,
    required PhonePreferences preferences,
    required super.child,
  }) : super(notifier: preferences);

  /// The phone's settings, or null where none are provided, as in a test of one
  /// chat view. Views fall back to the defaults then.
  static PhonePreferences? maybeOf(BuildContext context) => context
      .dependOnInheritedWidgetOfExactType<PhonePreferencesScope>()
      ?.notifier;

  static PhonePreferences? read(BuildContext context) =>
      context.getInheritedWidgetOfExactType<PhonePreferencesScope>()?.notifier;

  static PhonePreferences of(BuildContext context) => maybeOf(context)!;
}

extension DevicePreferencesCopy on api.DevicePreferences {
  api.DevicePreferences copyWith({
    bool? showStats,
    bool? showContextInjection,
    api.PhoneTheme? theme,
    int? scale,
    int? codeSize,
    api.PhoneCodeFont? codeFont,
    bool? codeWrap,
    api.PhoneMotion? motion,
    api.PhoneToolCallView? toolCalls,
    api.PhoneThinkingView? thinking,
    bool? expandReasoning,
    bool? confirmDelete,
    api.PhoneChatWidth? chatWidth,
    api.PhoneCodemodeCallView? codemodeCalls,
    api.PhoneSendShortcut? sendShortcut,
    bool? clipboardCopy,
    bool? pasteFiles,
    int? themeLight,
    int? themeDark,
    int? diffColors,
    bool? compact,
    String? background,
    bool clearBackground = false,
    int? backgroundOpacity,
    String? backgroundEffect,
    String? audioInput,
    String? audioOutput,
    bool clearAudioInput = false,
    bool clearAudioOutput = false,
    api.PhoneNotifications? notifications,
    api.PhoneStartupDestination? startupDestination,
    List<api.RememberedChat>? lastChats,
    List<api.PhoneModelSelection>? modelFavorites,
  }) => api.DevicePreferences(
    showStats: showStats ?? this.showStats,
    showContextInjection: showContextInjection ?? this.showContextInjection,
    theme: theme ?? this.theme,
    scale: scale ?? this.scale,
    codeSize: codeSize ?? this.codeSize,
    codeFont: codeFont ?? this.codeFont,
    codeWrap: codeWrap ?? this.codeWrap,
    motion: motion ?? this.motion,
    toolCalls: toolCalls ?? this.toolCalls,
    thinking: thinking ?? this.thinking,
    expandReasoning: expandReasoning ?? this.expandReasoning,
    confirmDelete: confirmDelete ?? this.confirmDelete,
    chatWidth: chatWidth ?? this.chatWidth,
    codemodeCalls: codemodeCalls ?? this.codemodeCalls,
    sendShortcut: sendShortcut ?? this.sendShortcut,
    clipboardCopy: clipboardCopy ?? this.clipboardCopy,
    pasteFiles: pasteFiles ?? this.pasteFiles,
    themeLight: themeLight ?? this.themeLight,
    themeDark: themeDark ?? this.themeDark,
    diffColors: diffColors ?? this.diffColors,
    compact: compact ?? this.compact,
    background: clearBackground ? null : background ?? this.background,
    backgroundOpacity: backgroundOpacity ?? this.backgroundOpacity,
    backgroundEffect: backgroundEffect ?? this.backgroundEffect,
    audioInput: clearAudioInput ? null : audioInput ?? this.audioInput,
    audioOutput: clearAudioOutput ? null : audioOutput ?? this.audioOutput,
    notifications: notifications ?? this.notifications,
    startupDestination: startupDestination ?? this.startupDestination,
    lastChats: lastChats ?? this.lastChats,
    modelFavorites: modelFavorites ?? this.modelFavorites,
  );
}
