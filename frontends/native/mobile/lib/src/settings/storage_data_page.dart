import 'dart:convert';
import 'package:flutter/material.dart';
import '../bridge.dart';
import '../loading_spinner.dart';
import 'phone_settings_detail.dart';
import 'settings_widgets.dart';
import 'settings_icon.dart';
import 'focus_settings_dialog.dart';
import '../icons.dart';
import '../color_tokens.dart';

class StorageDataPage extends StatefulWidget {
  const StorageDataPage({
    super.key,
    required this.bridge,
    required this.machineId,
  });
  final KantoBridge bridge;
  final String? machineId;
  @override
  State<StorageDataPage> createState() => _StorageDataPageState();
}

class _StorageDataPageState extends State<StorageDataPage> {
  late String? _machineId = widget.machineId;
  final _read = SettingsRead<Map<String, dynamic>>();

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void didUpdateWidget(StorageDataPage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.machineId != widget.machineId ||
        oldWidget.bridge != widget.bridge) {
      _reset(widget.machineId);
    }
  }

  @override
  void dispose() {
    _read.cancel();
    super.dispose();
  }

  void _reset(String? id) {
    _read.cancel(clear: true);
    _machineId = id;
    _load();
  }

  Future<void> _load() async {
    final id = _machineId;
    final bridge = widget.bridge;
    if (id == null) return;
    await _read.load(
      () async =>
          jsonDecode(await bridge.storageSettings(id)) as Map<String, dynamic>,
      () => setState(() {}),
    );
  }

  String _bytes(num bytes) {
    if (bytes < 1024) {
      return '$bytes B';
    }
    if (bytes < 1024 * 1024) {
      return '${(bytes / 1024).toStringAsFixed(0)} KB';
    }
    if (bytes < 1024 * 1024 * 1024) {
      return '${(bytes / (1024 * 1024)).toStringAsFixed(1)} MB';
    }
    return '${(bytes / (1024 * 1024 * 1024)).toStringAsFixed(1)} GB';
  }

  String _measurement(Map<String, dynamic> value) => value['bytes'] == null
      ? '—'
      : '${value['complete'] == true ? '' : 'At least '}${_bytes(value['bytes'] as num)}';

  @override
  Widget build(BuildContext context) => PhoneSettingsDetail(
    title: 'Storage',
    referenceStyle: true,
    topPadding: 22,
    surfaceColor: focusSettingsBackground(context),
    onRefresh: _load,
    machinePicker: PhoneSettingsMachinePicker(
      bridge: widget.bridge,
      referenceStyle: true,
      fontSize: 13,
      value: _machineId,
      onChanged: (value) => setState(() => _reset(value)),
    ),
    children: [
      Builder(
        builder: (context) {
          if (_machineId == null) {
            return const SettingsNote('No machine is chosen.');
          }
          final data = _read.value;
          if (data == null) {
            return const LoadingSpinner('Loading');
          }
          final usage = data['usage'] as Map<String, dynamic>;
          final infrastructure = data['infrastructure'] as Map<String, dynamic>;
          return Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              PhoneSettingsSection(
                title: 'Storage',
                referenceStyle: true,
                bottomSpacing: 8,
                child: Padding(
                  padding: const EdgeInsets.only(top: 9),
                  child: PhoneSettingsCard(
                    dividerIndent: 58,
                    children: [
                      PhoneSettingsTile(
                        title: 'Database size',
                        subtitle: _measurement(
                          usage['sqlite'] as Map<String, dynamic>,
                        ),
                        iconWidget: const SettingsIcon('database'),
                        referenceStyle: true,
                        padding: const EdgeInsets.symmetric(
                          horizontal: 22,
                          vertical: 9,
                        ),
                      ),
                      PhoneSettingsTile(
                        title: 'Attachments',
                        subtitle:
                            '${usage['attachment_count']} · ${_bytes(usage['attachment_stored_bytes'] as num)}',
                        iconWidget: const WebIcon.folder(size: 16),
                        referenceStyle: true,
                        padding: const EdgeInsets.symmetric(
                          horizontal: 22,
                          vertical: 9,
                        ),
                      ),
                      PhoneSettingsTile(
                        title: 'Memory index',
                        subtitle: infrastructure['vector_kind'] == 'edge'
                            ? 'Local'
                            : '—',
                        iconWidget: const SettingsIcon('memory'),
                        referenceStyle: true,
                        padding: const EdgeInsets.symmetric(
                          horizontal: 22,
                          vertical: 9,
                        ),
                      ),
                      PhoneSettingsTile(
                        title: 'Files',
                        referenceStyle: true,
                        padding: const EdgeInsets.symmetric(
                          horizontal: 22,
                          vertical: 9,
                        ),
                        subtitle: _measurement(
                          usage['local_files'] as Map<String, dynamic>,
                        ),
                      ),
                      PhoneSettingsTile(
                        title: 'Saved items',
                        referenceStyle: true,
                        padding: const EdgeInsets.symmetric(
                          horizontal: 22,
                          vertical: 9,
                        ),
                        subtitle: '${usage['saved_count']}',
                      ),
                    ],
                  ),
                ),
              ),
              Text(
                'Manual cleanup can remove usage snapshots and provider response events older than ${usage['retention']['usage_cache_days']} days.',
                style: TextStyle(
                  fontSize: 11,
                  height: 1.5,
                  color: KantoColors.of(context).textMuted,
                ),
              ),
            ],
          );
        },
      ),
    ],
  );
}
