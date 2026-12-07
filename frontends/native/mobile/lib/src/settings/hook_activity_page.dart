import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';

import '../bridge.dart';
import '../phone_banner.dart';
import '../rust/api.dart' show MachineUpdate;
import 'focus_settings_dialog.dart';
import 'hook_editor_page.dart';
import 'phone_settings_detail.dart';
import 'settings_widgets.dart';

class HookActivityPage extends StatefulWidget {
  const HookActivityPage({
    super.key,
    required this.bridge,
    required this.machineId,
    required this.row,
  });
  final KantoBridge bridge;
  final String machineId;
  final Map<String, dynamic> row;
  @override
  State<HookActivityPage> createState() => _HookActivityPageState();
}

class _HookActivityPageState extends State<HookActivityPage> {
  Map<String, dynamic>? _preview;
  late Map<String, dynamic> _row = widget.row;
  Map<String, dynamic>? _activity;
  List<dynamic> _result = const [];
  String? _testId;
  bool _testing = false;
  bool _testFailed = false;
  Timer? _previewRetry;
  Timer? _activityRetry;
  Timer? _confirmTest;
  StreamSubscription<MachineUpdate>? _updates;
  int _resource = 0;
  int _previewRead = 0;
  int _read = 0;
  bool _readingActivity = false;

  bool get _pending => (_activity?['invocations'] as List? ?? []).any(
    (v) => ['pending', 'running', 'unknown'].contains(v['state']),
  );

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void didUpdateWidget(HookActivityPage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.bridge != widget.bridge ||
        oldWidget.machineId != widget.machineId ||
        oldWidget.row['id'] != widget.row['id'] ||
        oldWidget.row['revision'] != widget.row['revision']) {
      _stopReads();
      _preview = null;
      _row = widget.row;
      _activity = null;
      _result = const [];
      _testId = null;
      _testing = false;
      _testFailed = false;
      _load();
    }
  }

  @override
  void dispose() {
    _stopReads();
    super.dispose();
  }

  void _stopReads() {
    _resource++;
    _previewRetry?.cancel();
    _activityRetry?.cancel();
    _stopConfirming();
  }

  void _stopConfirming() {
    _confirmTest?.cancel();
    _updates?.cancel();
    _updates = null;
  }

  bool _current(int resource) => mounted && resource == _resource;

  void _load() {
    _previewRetry?.cancel();
    setState(() => _preview = null);
    _readPreview(_resource, ++_previewRead, 1);
    _loadActivity();
  }

  Future<void> _readPreview(int resource, int read, int delay) async {
    bool current() => _current(resource) && read == _previewRead;
    try {
      final bridge = widget.bridge;
      final machine = widget.machineId;
      final rows = jsonDecode(await bridge.hooksList(machine)) as List;
      if (!current()) return;
      final matches = rows.where((row) => row['id'] == widget.row['id']);
      if (matches.isEmpty) return;
      final row = matches.first as Map<String, dynamic>;
      final preview = jsonDecode(
        await bridge.previewHookTest(
          machine,
          row['id'] as String,
          row['revision'] as int,
        ),
      ) as Map<String, dynamic>;
      if (current()) {
        setState(() {
          _row = row;
          _preview = preview;
        });
      }
    } catch (_) {
      if (current()) {
        _previewRetry = Timer(
          Duration(seconds: delay),
          () => _readPreview(resource, read, delay < 16 ? delay * 2 : 30),
        );
      }
    }
  }

  Future<void> _loadActivity({int? before, bool finalCheck = false}) {
    _activityRetry?.cancel();
    return _readActivity(_resource, ++_read, before, 1, finalCheck);
  }

  Future<void> _readActivity(
    int resource,
    int read,
    int? before,
    int delay,
    bool finalCheck,
  ) async {
    _readingActivity = true;
    try {
      final activity =
          jsonDecode(
                await widget.bridge.hookActivity(
                  widget.machineId,
                  jsonEncode({
                    'hook_id': widget.row['id'],
                    'before_sequence': before,
                    'limit': 50,
                  }),
                ),
              )
              as Map<String, dynamic>;
      if (!_current(resource) || read != _read) return;
      setState(() {
        _activity = activity;
        if (!_testing) {
          _observeResult(activity['invocations'] as List);
          if (finalCheck && _testId != null) _testFailed = true;
        }
      });
    } catch (_) {
      if (_current(resource) && read == _read) {
        if (finalCheck && _testId != null) setState(() => _testFailed = true);
        _activityRetry = Timer(
          Duration(seconds: delay),
          () => _readActivity(
            resource,
            read,
            before,
            delay < 16 ? delay * 2 : 30,
            false,
          ),
        );
      }
    } finally {
      if (_current(resource) && read == _read) _readingActivity = false;
    }
  }

  void _observeResult(List<dynamic> invocations) {
    if (_testId == null) return;
    for (final invocation in invocations) {
      if (invocation['event_id'] != _testId || invocation['is_test'] != true) {
        continue;
      }
      switch (invocation['state']) {
        case 'pending':
        case 'running':
          return;
        case 'passed':
        case 'succeeded':
        case 'warned':
        case 'blocked':
        case 'failed':
        case 'cancelled':
          _result = [invocation];
          _testId = null;
          _testFailed = false;
          _stopConfirming();
        default:
          _testFailed = true;
      }
      return;
    }
  }

  void _confirmResult(int resource) {
    if (_testId == null) return;
    _updates = widget.bridge.watchMachine(widget.machineId).listen((_) {
      if (_current(resource) && _testId != null && !_readingActivity) {
        _loadActivity();
      }
    }, onError: (Object _) {});
    // One final observation after the action's time budget, not an effect retry.
    final timeout = _row['draft']['timeout_seconds'] as int? ?? 30;
    _confirmTest = Timer(Duration(seconds: timeout + 5), () {
      if (_current(resource) && _testId != null) {
        _loadActivity(finalCheck: true);
      }
    });
  }

  Future<void> _test() async {
    final resource = _resource;
    final preview = _preview!;
    final row = _row;
    final confirmed = await showFocusSettingsDialog<bool>(
      context,
      builder: (context) => AlertDialog(
        title: const Text('Run an explicit hook test?'),
        content: Text(preview['consequence'] as String),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context, false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            onPressed: () => Navigator.pop(context, true),
            child: const Text('Run test action'),
          ),
        ],
      ),
    );
    if (confirmed != true ||
        !_current(resource) ||
        _testId != null ||
        _testing) {
      return;
    }
    setState(() {
      _testing = true;
      _testFailed = false;
      _result = const [];
    });
    try {
      final identity = await widget.bridge.hookIdentity(widget.machineId);
      if (!_current(resource)) return;
      _testId = identity;
      final result =
          jsonDecode(
                await widget.bridge.testHook(
                  widget.machineId,
                  jsonEncode({
                    'id': row['id'],
                    'expected_revision': row['revision'],
                    'operation_id': identity,
                    'confirmed_effects': true,
                  }),
                ),
              )
              as Map<String, dynamic>;
      if (_current(resource)) {
        setState(() {
          _result = result['invocations'] as List;
          _observeResult(_result);
        });
      }
    } catch (error) {
      if (_current(resource)) {
        if (error == SettingsSaveRefusal.hookRefused) {
          setState(() => _testId = null);
          if (!mounted) return;
          showPhoneBanner(
            context,
            "Couldn't run the test. Review the saved action.",
          );
        } else if (_testId == null) {
          setState(() => _testFailed = true);
        }
      }
    } finally {
      if (_current(resource)) {
        setState(() => _testing = false);
        _confirmResult(resource);
        _load();
      }
    }
  }

  String? _invocationLabel(Map invocation) {
    final state = switch (invocation['state']) {
      'pending' => 'Waiting',
      'running' => 'Running',
      'passed' || 'succeeded' => 'Done',
      'warned' => 'Warning',
      'blocked' => 'Blocked',
      'failed' => 'Failed',
      'unknown' => 'Unknown',
      'cancelled' => 'Stopped',
      _ => '',
    };
    final label = [
      hookEventLabel(invocation['event']),
      state,
    ].where((part) => part.isNotEmpty).join(' · ');
    return label.isEmpty ? null : label;
  }

  @override
  Widget build(BuildContext context) {
    final support = _preview?['support'] as Map?;
    final unavailable = support != null && support['available'] == false
        ? support['reason']
        : null;
    final recorded = _activity?['invocations'] as List? ?? [];
    final invocations = [
      ..._result.where(
        (row) => !recorded.any((saved) => saved['id'] == row['id']),
      ),
      ...recorded,
    ];
    return PopScope(
      canPop: !_testing,
      child: PhoneSettingsDetail(
        title: _row['draft']['name'] as String,
        surfaceColor: focusSettingsBackground(context),
        children: [
          if (_preview != null)
            TextButton(
              onPressed:
                  _testing ||
                      _preview!['support']['available'] != true ||
                      _activity == null ||
                      _pending ||
                      _testId != null
                  ? null
                  : _test,
              child: const Text('Test saved action…'),
            ),
          if (unavailable is String) SettingsNote(unavailable),
          if (_testFailed) const SettingsNote("Couldn't get the test result."),
          TextButton(
            onPressed: _testing ? null : _load,
            child: const Text('Refresh'),
          ),
          if (_activity != null && invocations.isEmpty)
            const PhoneSettingsCard(
              children: [
                SizedBox(
                  height: 76,
                  child: Center(
                    child: Text(
                      'No activity yet',
                      style: TextStyle(fontSize: 13, color: Color(0xff989898)),
                    ),
                  ),
                ),
              ],
            ),
          for (final invocation in invocations)
            Padding(
              padding: const EdgeInsets.symmetric(vertical: 12),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  if (_invocationLabel(invocation) case final label?)
                    Text(label),
                  Text(
                    'Ran at ${invocation['started_at']} · version ${invocation['definition_revision']}',
                    style: const TextStyle(fontSize: 11),
                  ),
                  if (invocation['duration_ms'] != null)
                    Text(
                      '${invocation['duration_ms']} ms',
                      style: const TextStyle(fontSize: 11),
                    ),
                  if (invocation['summary'] case final String summary)
                    Text(summary, style: const TextStyle(fontSize: 11)),
                  if (invocation['output_withheld'] == true)
                    const Text(
                      'Output is hidden because scripts can print secrets.',
                      style: TextStyle(fontSize: 11),
                    ),
                ],
              ),
            ),
          if (_activity?['next_before'] != null)
            TextButton(
              onPressed: _testing
                  ? null
                  : () =>
                        _loadActivity(before: _activity!['next_before'] as int),
              child: const Text('Older activity'),
            ),
        ],
      ),
    );
  }
}
