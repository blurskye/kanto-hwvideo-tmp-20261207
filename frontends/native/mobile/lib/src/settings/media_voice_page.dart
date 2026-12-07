import 'package:flutter/material.dart';

import '../bridge.dart';
import '../mock_icons.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import 'focus_settings_dialog.dart' show focusSettingsBackground;
import 'phone_preferences.dart';
import 'phone_settings_detail.dart';
import 'phone_settings_dropdown.dart';
import 'provider_accounts_page.dart';
import 'settings_widgets.dart';

/// Media & voice, after the mock's MediaPanel on a phone: one row per media
/// job, privacy, and the microphone. Edits save with Save.
class MediaVoicePage extends StatefulWidget {
  const MediaVoicePage({
    super.key,
    required this.bridge,
    required this.machineId,
  });
  final KantoBridge bridge;
  final String? machineId;

  @override
  State<MediaVoicePage> createState() => _MediaVoicePageState();
}

class _MediaVoicePageState extends State<MediaVoicePage> {
  late String? _machineId = widget.machineId;
  api.MediaPreferences? _saved;
  final _selections = <String>[];
  bool _upload = false, _microphone = false, _autoplay = false, _saving = false;
  bool _timestamps = false;
  final _limit = TextEditingController();
  final _preferences = SettingsRead<api.MediaPreferences>();
  final _feedback = PhoneSettingsFeedback();
  Object? _read;
  bool _awaitingRevision = false;
  String? _limitError;

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void didUpdateWidget(MediaVoicePage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.bridge != widget.bridge ||
        oldWidget.machineId != widget.machineId) {
      _select(widget.machineId);
    }
  }

  @override
  void dispose() {
    _preferences.cancel();
    _feedback.clear();
    _limit.dispose();
    super.dispose();
  }

  void _select(String? id) {
    _read = null;
    _preferences.cancel(clear: true);
    _feedback.clear();
    setState(() {
      _machineId = id;
      _saved = null;
      _saving = false;
      _awaitingRevision = false;
      _limitError = null;
    });
    _load();
  }

  Future<void> _load() async {
    final id = _machineId;
    if (id == null || _saving) return;
    final bridge = widget.bridge;
    final read = _read = Object();
    await _preferences.load(() async {
      final value = await bridge.loadMediaPreferences(id);
      if (value.partial && mounted && read == _read) {
        // Keep choices from the last good read while missing choices recover.
        final choices = {
          for (final choice in _saved?.choices ?? <api.MediaModelChoice>[])
            (choice.kind, choice.value): choice,
          for (final choice in value.choices)
            (choice.kind, choice.value): choice,
        };
        _accept(
          api.MediaPreferences(
            revision: value.revision,
            selections: value.selections,
            choices: choices.values.toList(),
            transcription: value.transcription,
            partial: true,
            allowProviderUpload: value.allowProviderUpload,
            allowMicrophone: value.allowMicrophone,
            autoplaySpeech: value.autoplaySpeech,
            captureLimitSeconds: value.captureLimitSeconds,
          ),
        );
        throw StateError('Incomplete media choices');
      }
      return value;
    }, () => _accept(_preferences.value!));
  }

  void _accept(api.MediaPreferences value) {
    final previous = _saved;
    setState(() {
      if (previous == null) {
        _restore(value);
      } else {
        for (var i = 0; i < _selections.length; i++) {
          if (_selections[i] == previous.selections[i]) {
            _selections[i] = value.selections[i];
          }
        }
        if (_upload == previous.allowProviderUpload) {
          _upload = value.allowProviderUpload;
        }
        if (_microphone == previous.allowMicrophone) {
          _microphone = value.allowMicrophone;
        }
        if (_autoplay == previous.autoplaySpeech) {
          _autoplay = value.autoplaySpeech;
        }
        if (_timestamps == (previous.transcription?.timestamps ?? false)) {
          _timestamps = value.transcription?.timestamps ?? false;
        }
        if (_limit.text == '${previous.captureLimitSeconds}') {
          final next = '${value.captureLimitSeconds}';
          if (_limit.text != next) _limit.text = next;
        }
      }
      _saved = value;
      _awaitingRevision = false;
    });
  }

  void _restore(api.MediaPreferences value) {
    _selections
      ..clear()
      ..addAll(value.selections);
    _upload = value.allowProviderUpload;
    _microphone = value.allowMicrophone;
    _autoplay = value.autoplaySpeech;
    _timestamps = value.transcription?.timestamps ?? false;
    _limit.text = '${value.captureLimitSeconds}';
  }

  void _edit(VoidCallback change) {
    _feedback.clear();
    setState(change);
  }

  void _discard() {
    _edit(() {
      _limitError = null;
      _restore(_saved!);
    });
    _load();
  }

  bool get _dirty {
    final saved = _saved;
    return saved != null &&
        (List.generate(
              5,
              (i) => _selections[i] != saved.selections[i],
            ).any((v) => v) ||
            _upload != saved.allowProviderUpload ||
            _microphone != saved.allowMicrophone ||
            _autoplay != saved.autoplaySpeech ||
            _timestamps != (saved.transcription?.timestamps ?? false) ||
            _limit.text != '${saved.captureLimitSeconds}');
  }

  Future<void> _save() async {
    final finish = _feedback.begin(context);
    final saved = _saved!;
    final limit = int.tryParse(_limit.text);
    if (limit == null || limit < 1 || limit > 300) {
      setState(
        () =>
            _limitError = 'Use 1 to 300 seconds.',
      );
      return;
    }
    final id = _machineId!;
    final bridge = widget.bridge;
    final write = _read = Object();
    _preferences.cancel();
    final request = api.MediaPreferences(
      revision: saved.revision,
      selections: List.of(_selections),
      choices: saved.choices,
      partial: saved.partial,
      transcription: api.MediaTranscriptionOptions(
        language: saved.transcription?.language,
        timestamps: _timestamps,
      ),
      allowProviderUpload: _upload,
      allowMicrophone: _microphone,
      autoplaySpeech: _autoplay,
      captureLimitSeconds: limit,
    );
    setState(() {
      _saving = true;
      _limitError = null;
    });
    try {
      await bridge.saveMediaPreferences(id, request);
    } catch (error) {
      if (!mounted || _read != write) return;
      setState(() {
        _saving = false;
        _awaitingRevision = error == 'media_settings_conflict';
      });
      finish(switch (error) {
        'media_timestamps_unsupported' =>
          'Turn off timestamps or choose Whisper.',
        'media_settings_conflict' =>
          'These settings changed. Review your edits before saving.',
        _ => "Couldn't save the media settings.",
      });
      _load();
      return;
    }
    if (!mounted || _read != write) return;
    setState(() {
      _saved = request;
      _restore(request);
      _saving = false;
      _awaitingRevision = true;
    });
    _load();
  }

  Future<void> _connect() async {
    _feedback.clear();
    await Navigator.of(context).push(
      phonePanelRoute(
        context,
        builder: (_) => ProviderAccountsPage(
          bridge: widget.bridge,
          machineId: _machineId,
        ),
      ),
    );
    if (mounted) _load();
  }

  /// One media job, as the mock's row: its switch, and the model it uses
  /// under its name. The row picks the model; the switch turns it on with the
  /// first model that can do the job, or off.
  Widget _job(api.MediaPreferences saved, int i, String label, String icon) {
    final current = _selections[i];
    final choices = {
      for (final c in saved.choices.where((c) => c.kind == i)) c.value: c,
    }.values.toList();
    final known = choices.where((c) => c.value == current).firstOrNull;
    final first = choices.where((c) => c.available).firstOrNull;
    return PhoneSettingsDropdown<String>(
      key: ValueKey('$i-$current'),
      row: true,
      title: label,
      icon: icon,
      searchable: true,
      subtitle: current.isEmpty
          ? (first == null ? 'No account can do this yet' : null)
          : known?.label ?? 'Saved model',
      initialValue: current,
      trailing: PhoneSettingsSwitch(
        value: current.isNotEmpty,
        onChanged: _saving || (current.isEmpty && first == null)
            ? null
            : (on) => _edit(() => _selections[i] = on ? first!.value : ''),
      ),
      items: [
        const DropdownMenuItem(value: '', child: Text('Off')),
        if (current.isNotEmpty && known == null)
          DropdownMenuItem(
            value: current,
            enabled: false,
            child: const Text('Saved model'),
          ),
        for (final choice in choices)
          DropdownMenuItem(
            value: choice.value,
            enabled: choice.available,
            child: Text(choice.label, overflow: TextOverflow.ellipsis),
          ),
      ],
      onChanged: _saving ? null : (v) => _edit(() => _selections[i] = v!),
    );
  }

  @override
  Widget build(BuildContext context) {
    final saved = _saved;
    final missing = saved == null
        ? 0
        : List.generate(
            5,
            (i) => !saved.choices.any((c) => c.kind == i && c.available),
          ).where((v) => v).length;
    final speechOff = _selections.length > 3 && _selections[3].isEmpty;
    return PhoneSettingsDetail(
      referenceStyle: true,
      title: 'Media & voice',
      surfaceColor: focusSettingsBackground(context),
      onRefresh: _load,
      machinePicker: PhoneSettingsMachinePicker(
        referenceStyle: true,
        bridge: widget.bridge,
        value: _machineId,
        onChanged: _dirty || _saving ? null : _select,
      ),
      children: [
        if (_machineId == null) const SettingsNote('No machine is chosen.'),
        if (saved != null) ...[
          PhoneSettingsSection(
            referenceStyle: true,
            title: 'Models',
            action: missing == 0
                ? null
                : PhoneRowButton(
                    label: 'Connect a provider',
                    onPressed: _connect,
                  ),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                if (missing > 0)
                  SettingsNote(
                    '${missing == 5 ? 'None of your accounts can make images, video or speech yet.' : 'Some jobs have no account that can do them yet.'}'
                    ' Connect an OpenAI API account, or add a pool for the job.',
                  ),
                PhoneSettingsCard(
                  iconRows: true,
                  children: [
                    for (final (i, label, icon) in const [
                      (0, 'Image generation', 'image'),
                      (1, 'Video generation', 'play'),
                      (2, 'Transcription', 'text'),
                      (3, 'Speech', 'voice'),
                      (4, 'Realtime voice', 'mic'),
                    ]) ...[
                      _job(saved, i, label, icon),
                      if (i == 2 && (_selections[i].isNotEmpty || _timestamps))
                        SettingsSwitchRow(
                          title: 'Include timestamps',
                          icon: 'calendar',
                          value: _timestamps,
                          onChanged: _saving
                              ? null
                              : (v) => _edit(() => _timestamps = v),
                        ),
                    ],
                  ],
                ),
              ],
            ),
          ),
          PhoneSettingsSection(
            referenceStyle: true,
            title: 'Privacy',
            child: PhoneSettingsCard(
              iconRows: true,
              children: [
                SettingsSwitchRow(
                  title: 'Send media to the provider',
                  icon: 'shield',
                  value: _upload,
                  onChanged: _saving ? null : (v) => _edit(() => _upload = v),
                ),
                SettingsSwitchRow(
                  title: 'Read replies aloud',
                  icon: 'voice',
                  note: speechOff ? 'Turn on Speech first' : null,
                  value: _autoplay && !speechOff,
                  onChanged: _saving || speechOff
                      ? null
                      : (v) => _edit(() => _autoplay = v),
                ),
              ],
            ),
          ),
          PhoneSettingsSection(
            referenceStyle: true,
            title: 'Voice',
            child: PhoneSettingsCard(
              iconRows: true,
              children: [
                SettingsSwitchRow(
                  title: 'Use the microphone',
                  icon: 'mic',
                  value: _microphone,
                  onChanged: _saving
                      ? null
                      : (v) => _edit(() => _microphone = v),
                ),
                PhoneSettingsTile(
                  title: 'Recording limit',
                  subtitle: _limitError,
                  iconWidget: const MockIcon('clock', size: 14.4),
                  trailing: Row(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      SizedBox(
                        width: 64.8,
                        child: TextField(
                          key: const ValueKey('recording-limit'),
                          controller: _limit,
                          enabled: !_saving,
                          keyboardType: TextInputType.number,
                          textAlign: TextAlign.end,
                          decoration: const InputDecoration(
                            isDense: true,
                            hintText: '60',
                          ),
                          onChanged: (_) => _edit(() => _limitError = null),
                        ),
                      ),
                      const SizedBox(width: 5.4),
                      const Text('s'),
                    ],
                  ),
                ),
              ],
            ),
          ),
          if (_dirty) ...[
            Row(
              mainAxisAlignment: MainAxisAlignment.end,
              spacing: 7.2,
              children: [
                PhoneRowButton(
                  label: 'Discard',
                  onPressed: _saving ? null : _discard,
                ),
                PhoneRowButton(
                  label: _saving ? 'Saving…' : 'Save',
                  primary: true,
                  onPressed: _saving || _awaitingRevision ? null : _save,
                ),
              ],
            ),
          ],
        ],
      ],
    );
  }
}
