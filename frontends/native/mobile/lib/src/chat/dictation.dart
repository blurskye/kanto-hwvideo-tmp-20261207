import 'dart:async';
import 'dart:math';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../bridge.dart';
import '../color_tokens.dart';
import '../icons.dart';
import '../phone_banner.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import '../workspace/tool_style.dart';
import '../workspace/audio_routes.dart';
import '../settings/phone_preferences.dart';

/// A recording belongs to this chat and never sends the composer.
class DictationButton extends StatefulWidget {
  const DictationButton({
    super.key,
    required this.bridge,
    required this.machineId,
    required this.chatId,
    required this.text,
    required this.onChanged,
  });
  final KantoBridge bridge;
  final String machineId;
  final int chatId;
  final TextEditingController text;
  final ValueChanged<String> onChanged;

  @override
  State<DictationButton> createState() => _DictationButtonState();
}

class _DictationButtonState extends State<DictationButton>
    with WidgetsBindingObserver {
  static const _channel = MethodChannel('bot.kanto.flutter/dictation');
  static _DictationButtonState? _owner;
  StreamSubscription<api.MachineUpdate>? _settingsWatch;
  bool _currentRoute = true;
  late Future<api.MediaPreferences> _settings;
  bool _recording = false;
  bool _nativeCapture = false;
  bool _busy = false;
  Timer? _limit;
  Uint8List? _bytes;
  String? _attachment;
  String? _operationId;
  TextEditingValue? _edit;
  int _changes = 0;
  int _startedAt = 0;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    widget.text.addListener(_changed);
    _watchSettings();
  }

  Future<api.MediaPreferences> _loadSettings() =>
      widget.bridge.loadMediaPreferences(widget.machineId, includeChoices: false);

  bool _canDictate(api.MediaPreferences settings) =>
      settings.allowMicrophone &&
      settings.allowProviderUpload &&
      settings.selections[2].isNotEmpty;

  void _refreshSettings() {
    final read = _loadSettings();
    _settings = read;
    unawaited(
      read.then<void>(
        (settings) {
          if (mounted &&
              identical(_settings, read) &&
              _owner == this &&
              !_canDictate(settings)) {
            setState(_cancelRecording);
          }
        },
        onError: (Object _) {},
      ),
    );
  }

  void _watchSettings() {
    unawaited(_settingsWatch?.cancel());
    _refreshSettings();
    _settingsWatch = widget.bridge.watchMachine(widget.machineId).listen(
      (update) {
        if (update case api.MachineUpdate_DataChanged(:final machineId, :final domain)
            when machineId == widget.machineId &&
                (domain == api.PhoneChangeDomain.configuration ||
                    domain == api.PhoneChangeDomain.all)) {
          setState(_refreshSettings);
        }
      },
      onError: (Object _) {},
    );
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _currentRoute = ModalRoute.isCurrentOf(context) ?? true;
    if (!_currentRoute) _cancelRecording();
  }

  @override
  void didUpdateWidget(covariant DictationButton oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.machineId != widget.machineId ||
        oldWidget.bridge != widget.bridge) {
      _cancelRecording();
      _watchSettings();
    }
    if (oldWidget.text != widget.text) {
      oldWidget.text.removeListener(_changed);
      widget.text.addListener(_changed);
    }
  }

  void _changed() {
    _changes++;
  }

  void _feedback(String message) {
    if (mounted && (ModalRoute.of(context)?.isCurrent ?? true)) {
      showPhoneBanner(context, message);
    }
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state != AppLifecycleState.resumed && _recording) {
      setState(_cancelRecording);
    }
    if (state == AppLifecycleState.resumed) {
      setState(_refreshSettings);
    }
  }

  void _cancelRecording() {
    if (_owner != this) return;
    _limit?.cancel();
    _recording = false;
    _owner = null;
    if (_nativeCapture) {
      _nativeCapture = false;
      unawaited(_channel.invokeMethod<void>('cancel').catchError((Object _) {}));
    }
  }

  @override
  void dispose() {
    unawaited(_settingsWatch?.cancel());
    _cancelRecording();
    widget.text.removeListener(_changed);
    WidgetsBinding.instance.removeObserver(this);
    super.dispose();
  }

  Future<void> _tap() async {
    if (_busy || !_currentRoute) return;
    setState(() => _busy = true);
    try {
      if (_recording) {
        _limit?.cancel();
        final bytes = await _channel.invokeMethod<Uint8List>('stop');
        if (_owner != this) return;
        _owner = null;
        _nativeCapture = false;
        _recording = false;
        _bytes = bytes;
      } else if (_bytes == null) {
        if (_owner != null) return;
        _owner = this;
        final settings = await _loadSettings();
        if (_owner != this) return;
        if (!mounted) return;
        if (!_canDictate(settings)) {
          _cancelRecording();
          _feedback('Set up dictation in Media & voice.');
          return;
        }
        _edit = widget.text.value;
        _startedAt = _changes;
        _nativeCapture = true;
        await const PhoneAudioRoutes(AudioDirection.input).acquire(
          PhonePreferencesScope.read(context)?.value?.audioInput,
          captureLimitSeconds: settings.captureLimitSeconds,
        );
        if (_owner != this) return;
        _recording = true;
        _limit = Timer(Duration(seconds: settings.captureLimitSeconds), _tap);
        return;
      }
      final bytes = _bytes;
      if (bytes == null || bytes.isEmpty) {
        _bytes = null;
        _feedback('Record something first.');
        return;
      }
      final resume = _operationId != null && _attachment != null;
      final random = Random.secure();
      final operationId = _operationId ??= List.generate(
        16,
        (_) => random.nextInt(256).toRadixString(16).padLeft(2, '0'),
      ).join();
      final bridge = widget.bridge;
      final machineId = widget.machineId;
      final chatId = widget.chatId;
      final attachment = _attachment ??= await bridge.uploadRecording(
        machineId,
        chatId,
        operationId,
        bytes,
      );
      final transcript = await bridge.transcribeRecording(
        machineId,
        chatId,
        operationId,
        attachment,
        resume,
      );
      _bytes = null;
      _attachment = null;
      _operationId = null;
      if (!mounted) return;
      final value = widget.text.value;
      if (_changes == _startedAt &&
          value == _edit &&
          (!value.composing.isValid || value.composing.isCollapsed)) {
        final selection = value.selection.isValid
            ? value.selection
            : TextSelection.collapsed(offset: value.text.length);
        final text = value.text.replaceRange(
          selection.start,
          selection.end,
          transcript,
        );
        widget.text.value = TextEditingValue(
          text: text,
          selection: TextSelection.collapsed(
            offset: selection.start + transcript.length,
          ),
        );
        widget.onChanged(text);
      } else {
        final copyAllowed =
            PhonePreferencesScope.read(context)?.value?.clipboardCopy ?? true;
        await showPhoneDialog<void>(
          context: context,
          builder: (dialog) => ToolDialog(
            title: const Text('Transcript'),
            content: SelectableText(transcript),
            actions: [
              if (copyAllowed)
                ToolButton(
                  onPressed: () =>
                      Clipboard.setData(ClipboardData(text: transcript)),
                  child: const Text('Copy'),
                ),
              ToolButton(
                onPressed: () => Navigator.pop(dialog),
                child: const Text('Close'),
              ),
            ],
          ),
        );
      }
    } catch (error) {
      if (error is TranscriptionNotStarted) _operationId = null;
      _recording = false;
      _limit?.cancel();
      _feedback("Couldn't transcribe.");
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  @override
  Widget build(BuildContext context) => FutureBuilder<api.MediaPreferences>(
    future: _settings,
    builder: (context, snapshot) {
      final settings = snapshot.data;
      // A failed refresh must not take away Stop. A confirmed revocation
      // cancels the owned recording when the settings reply arrives.
      if (_bytes == null && !_recording && (settings == null || !_canDictate(settings))) {
        return const SizedBox.shrink();
      }
      final colors = KantoColors.of(context);
      final mic = Tooltip(
        message: _busy
            ? 'Transcribing…'
            : _recording
            ? 'Stop recording'
            : _bytes != null
            ? 'Retry transcription'
            : 'Dictate',
        child: ToolButton(
          onPressed: _busy ? null : _tap,
          style: TextButton.styleFrom(
            foregroundColor: _recording ? colors.danger : colors.textSecondary,
            padding: EdgeInsets.zero,
          ),
          child: _recording
              ? const WebIcon.stop(size: 16)
              : const WebIcon.mic(size: 16),
        ),
      );
      if (_bytes == null || _busy) return mic;
      return Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          mic,
          Tooltip(
            message: 'Discard recording',
            child: ToolButton(
              onPressed: () => setState(() {
                _bytes = null;
                _attachment = null;
                _operationId = null;
              }),
              child: const Icon(Icons.close, size: 16),
            ),
          ),
        ],
      );
    },
  );
}
