import 'package:flutter/material.dart';

import '../bridge.dart';
import '../color_tokens.dart';
import '../grabber_sheet.dart';
import '../mock_icons.dart';
import '../phone_banner.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import 'focus_settings_dialog.dart';
import 'machine_details.dart';
import 'notification_delivery.dart';
import 'phone_preferences.dart';
import 'phone_settings_detail.dart';
import 'settings_widgets.dart';

/// General, the first settings page: this phone's machines, how the app
/// opens, chat and sound choices. The mock's DevicePanel 'app' section on a
/// phone is the spec.
class GeneralProfilePage extends StatefulWidget {
  const GeneralProfilePage({
    super.key,
    required this.bridge,
    required this.machineId,
    required this.onOpenMachine,
    this.onMachinesChanged,
  });

  final KantoBridge bridge;

  /// The machine in use, or null when none is chosen.
  final String? machineId;

  /// Opens the Machines page for one machine.
  final Future<void> Function(String machineId) onOpenMachine;

  final VoidCallback? onMachinesChanged;

  @override
  State<GeneralProfilePage> createState() => _GeneralProfilePageState();
}

class _GeneralProfilePageState extends State<GeneralProfilePage> {
  final _machines = SettingsRead<List<api.MachineSummary>>();

  /// Each machine's meta line: "Linux · 1 device", or "Offline" when its
  /// details can't be read.
  final _meta = <String, String>{};
  final _feedback = PhoneSettingsFeedback();

  @override
  void initState() {
    super.initState();
    _loadMachines();
  }

  @override
  void didUpdateWidget(GeneralProfilePage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.bridge != widget.bridge) {
      _meta.clear();
      _machines.cancel(clear: true);
      _loadMachines();
    }
  }

  @override
  void dispose() {
    _machines.cancel();
    super.dispose();
  }

  void _loadMachines() {
    final bridge = widget.bridge;
    _machines.load(() async => List.of(await bridge.pairedMachines()), () {
      final machines = _machines.value!;
      final ids = machines.map((machine) => machine.id).toSet();
      _meta.removeWhere((id, _) => !ids.contains(id));
      setState(() {});
      for (final machine in machines) {
        _loadMeta(bridge, machine.id);
      }
    });
  }

  Future<void> _loadMeta(KantoBridge bridge, String machineId) async {
    String meta;
    try {
      final details = await bridge.machineDetails(machineId);
      meta = machineMeta(details);
    } catch (_) {
      meta = 'Offline';
    }
    if (!mounted || widget.bridge != bridge) return;
    setState(() => _meta[machineId] = meta);
  }

  Future<void> _openMachine(String machineId) async {
    await widget.onOpenMachine(machineId);
    if (mounted) _loadMachines();
  }

  Future<void> _addMachine() async {
    final bridge = widget.bridge;
    final paired = await showPhoneSheet<api.MachineSummary>(
      context: context,
      builder: (_) => AddMachineSheet(bridge: bridge),
    );
    if (paired == null || !mounted || widget.bridge != bridge) return;
    widget.onMachinesChanged?.call();
    _loadMachines();
  }

  @override
  Widget build(BuildContext context) {
    final machines = _machines.value;
    final preferences = PhonePreferencesScope.of(context);
    Future<void> save(PreferenceEdit edit) =>
        _feedback.save(context, preferences, edit);
    final values = preferences.value;
    return PhoneSettingsDetail(
      title: 'General',
      surfaceColor: focusSettingsBackground(context),
      children: [
        if (machines != null)
          PhoneSettingsSection(
            title: 'Machines',
            child: PhoneSettingsCard(
              iconRows: true,
              children: [
                for (final machine in machines)
                  PhoneSettingsTile(
                    key: ValueKey(machine.id),
                    title: machine.label,
                    subtitle: _meta[machine.id],
                    iconWidget: MockIcon(
                      machine.id == widget.machineId ? 'laptop' : 'monitor',
                      size: 14.4,
                    ),
                    trailing: machine.id == widget.machineId
                        ? const PhoneChip('In use')
                        : null,
                    chevron: true,
                    onTap: () => _openMachine(machine.id),
                  ),
                PhoneAddRow(label: 'Add remote machine', onTap: _addMachine),
              ],
            ),
          ),
        if (values != null) ...[
          PhoneSettingsSection(
            title: 'Startup',
            child: PhoneSettingsCard(
              children: [
                PhoneSegmentRow<api.PhoneStartupDestination>(
                  title: 'Open with',
                  icon: 'window',
                  value: values.startupDestination,
                  options: const [
                    (api.PhoneStartupDestination.lastChat, 'Last chat'),
                    (api.PhoneStartupDestination.newChat, 'New chat'),
                    (api.PhoneStartupDestination.dashboard, 'Dashboard'),
                  ],
                  onChanged: (value) => save(
                    (saved) => saved.copyWith(startupDestination: value),
                  ),
                ),
              ],
            ),
          ),
          PhoneSettingsSection(
            title: 'Chat',
            child: PhoneSettingsCard(
              iconRows: true,
              children: [
                // The mock leaves this to desktop; the phone composer
                // follows it, so it stays.
                PhoneSegmentRow<api.PhoneSendShortcut>(
                  title: 'Send with',
                  icon: 'keyboard',
                  value: values.sendShortcut,
                  options: const [
                    (api.PhoneSendShortcut.enter, 'Enter'),
                    (api.PhoneSendShortcut.controlEnter, 'Ctrl+Enter'),
                  ],
                  onChanged: (value) =>
                      save((saved) => saved.copyWith(sendShortcut: value)),
                ),
                SettingsSwitchRow(
                  title: 'Paste files as attachments',
                  icon: 'attach',
                  value: values.pasteFiles ?? true,
                  onChanged: (value) =>
                      save((saved) => saved.copyWith(pasteFiles: value)),
                ),
                SettingsSwitchRow(
                  title: 'Response stats',
                  icon: 'chart',
                  note:
                      'Time to first token, tokens and cache use under the composer',
                  value: values.showStats,
                  onChanged: (value) =>
                      save((saved) => saved.copyWith(showStats: value)),
                ),
                SettingsSwitchRow(
                  title: 'Context sent to the model',
                  icon: 'eye',
                  note: 'Show instructions and added context in the conversation',
                  value: values.showContextInjection,
                  onChanged: (value) => save(
                    (saved) => saved.copyWith(showContextInjection: value),
                  ),
                ),
                SettingsSwitchRow(
                  title: 'Copy buttons',
                  icon: 'copy',
                  value: values.clipboardCopy,
                  onChanged: (value) =>
                      save((saved) => saved.copyWith(clipboardCopy: value)),
                ),
              ],
            ),
          ),
          PhoneSettingsSection(
            title: 'Sounds',
            child: PhoneSettingsCard(
              iconRows: true,
              children: [
                SettingsSwitchRow(
                  title: 'Sound when a chat ends',
                  icon: 'volume',
                  value: (values.notifications ?? defaultNotifications).sound,
                  onChanged: (value) => save(
                    (saved) => saved.copyWith(
                      notifications: changeNotification(
                        saved.notifications ?? defaultNotifications,
                        'sound',
                        value,
                      ),
                    ),
                  ),
                ),
              ],
            ),
          ),
          PhoneSettingsSection(
            title: 'Confirmations',
            child: PhoneSettingsCard(
              iconRows: true,
              children: [
                SettingsSwitchRow(
                  title: 'Ask before deleting a chat',
                  icon: 'trash',
                  note: 'Off deletes right away',
                  value: values.confirmDelete,
                  onChanged: (value) =>
                      save((saved) => saved.copyWith(confirmDelete: value)),
                ),
              ],
            ),
          ),
        ],
      ],
    );
  }
}

/// The mock's "Add a machine" sheet: one pairing code and Continue. It closes
/// with the paired machine.
class AddMachineSheet extends StatefulWidget {
  const AddMachineSheet({super.key, required this.bridge});

  final KantoBridge bridge;

  @override
  State<AddMachineSheet> createState() => _AddMachineSheetState();
}

class _AddMachineSheetState extends State<AddMachineSheet> {
  final _code = TextEditingController();
  bool _busy = false;

  @override
  void dispose() {
    _code.dispose();
    super.dispose();
  }

  bool get _ready => !_busy && _code.text.trim().isNotEmpty;

  Future<void> _continue() async {
    if (!_ready) return;
    final ticket = _code.text.trim();
    setState(() => _busy = true);
    api.MachineSummary? machine;
    String? problem;
    try {
      machine = await widget.bridge.pairMachine(ticket);
      if (machine == null) problem = 'Set up the owner on another device first.';
    } catch (_) {
      problem = "Couldn't connect to that machine.";
    }
    if (!mounted) return;
    if (machine != null) {
      Navigator.of(context).pop(machine);
      return;
    }
    setState(() => _busy = false);
    if (problem != null) showPhoneBanner(context, problem);
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return Padding(
      padding: EdgeInsets.only(bottom: MediaQuery.viewInsetsOf(context).bottom),
      child: Theme(
        data: Theme.of(context).copyWith(
          inputDecorationTheme: phoneFieldDecorationTheme(colors),
        ),
        child: GrabberSheetBody(
          footer: PhoneSheetAction(
            label: _busy ? 'Connecting…' : 'Continue',
            onPressed: _ready ? _continue : null,
          ),
          children: [
            const PhoneSheetTitle('Add a machine'),
            PhoneField(
              label: 'Pairing code',
              hint: 'On that machine: Settings › Machines › Add device.',
              child: TextField(
                key: const ValueKey('pairing-code'),
                controller: _code,
                autofocus: true,
                enabled: !_busy,
                minLines: 4,
                maxLines: 4,
                autocorrect: false,
                enableSuggestions: false,
                style: TextStyle(
                  color: colors.textPrimary,
                  fontSize: 13.5,
                  fontFamily: 'Phone Mono',
                ),
                decoration: const InputDecoration(hintText: 'kanto…'),
                onChanged: (_) => setState(() {}),
              ),
            ),
          ],
        ),
      ),
    );
  }
}
