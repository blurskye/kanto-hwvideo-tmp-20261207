import 'package:flutter/material.dart';

import '../bridge.dart';
import '../grabber_sheet.dart';
import '../mock_icons.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import 'focus_settings_dialog.dart';
import 'machine_details.dart';
import 'network_section.dart';
import 'notification_delivery.dart';
import 'owner_password_sheet.dart';
import 'paired_devices_section.dart';
import 'phone_confirm_sheet.dart';
import 'phone_preferences.dart';
import 'phone_settings_detail.dart';
import 'settings_widgets.dart';

/// Machines: one paired machine at a time, picked under the header. Its name
/// row opens its details, then come its owner password, the devices that can
/// reach it and its network routes. The mock's MachinePanel on a phone is the
/// spec; the password and network sections are this app's own settings.
class ConnectedMachinesPage extends StatefulWidget {
  const ConnectedMachinesPage({
    super.key,
    required this.bridge,
    this.machineId,
    this.activeMachineId,
    this.onMachinesChanged,
  });

  final KantoBridge bridge;

  /// The machine shown first. Without one, the machine in use is shown.
  final String? machineId;

  /// The machine the app is using.
  final String? activeMachineId;
  final VoidCallback? onMachinesChanged;

  @override
  State<ConnectedMachinesPage> createState() => _ConnectedMachinesPageState();
}

class _ConnectedMachinesPageState extends State<ConnectedMachinesPage> {
  final _machines = SettingsRead<List<api.MachineSummary>>();
  final _details = SettingsRead<api.MachineDetails>();
  final _account = SettingsRead<api.AccountStatus>();
  final _feedback = PhoneSettingsFeedback();
  late String? _shown = widget.machineId;
  bool _changing = false;

  @override
  void initState() {
    super.initState();
    _reload();
  }

  @override
  void didUpdateWidget(ConnectedMachinesPage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.bridge != widget.bridge) {
      _machines.cancel(clear: true);
      _details.cancel(clear: true);
      _account.cancel(clear: true);
      _changing = false;
      _reload();
    }
  }

  @override
  void dispose() {
    _machines.cancel();
    _details.cancel();
    _account.cancel();
    super.dispose();
  }

  api.MachineSummary? _pick(List<api.MachineSummary> machines) =>
      machines.where((m) => m.id == _shown).firstOrNull ??
      machines.where((m) => m.id == widget.activeMachineId).firstOrNull ??
      machines.where((m) => m.isDefault).firstOrNull ??
      machines.firstOrNull;

  void _reload() {
    final bridge = widget.bridge;
    _machines.load(() async => List.of(await bridge.pairedMachines()), () {
      final shown = _pick(_machines.value!);
      final changed = shown?.id != _shown || _details.value == null;
      setState(() => _shown = shown?.id);
      if (changed) _loadMachine();
    });
  }

  void _loadMachine() {
    final bridge = widget.bridge;
    final id = _shown;
    _details.cancel(clear: true);
    _account.cancel(clear: true);
    if (id == null) return;
    _details.load(() => bridge.machineDetails(id), () => setState(() {}));
    _account.load(() => bridge.accountStatus(id), () => setState(() {}));
  }

  void _show(String id) {
    setState(() => _shown = id);
    _loadMachine();
  }

  Future<void> _run(Future<void> Function() action, String message) async {
    if (_changing) return;
    _changing = true;
    final bridge = widget.bridge;
    final onMachinesChanged = widget.onMachinesChanged;
    // The owning route may still be closing its sheet when the write finishes.
    final finish = _feedback.begin(context);
    try {
      await action();
    } catch (_) {
      if (mounted && widget.bridge == bridge) finish(message);
      return;
    } finally {
      if (mounted && widget.bridge == bridge) _changing = false;
    }
    onMachinesChanged?.call();
    if (mounted && widget.bridge == bridge) _reload();
  }

  Future<void> _openDetails(api.MachineSummary machine) async {
    final bridge = widget.bridge;
    final choice = await showPhoneSheet<_MachineChoice>(
      context: context,
      builder: (sheetContext) => GrabberSheetBody(
        footer: PhoneSheetAction(
          label: 'Forget machine',
          danger: true,
          onPressed: () =>
              Navigator.of(sheetContext).pop(_MachineChoice.forget),
        ),
        children: [
          PhoneSheetTitle(machine.label),
          MachineDetailsView(bridge: bridge, machineId: machine.id),
          const SizedBox(height: 10.8),
          PhoneSettingsCard(
            children: [
              SettingsSwitchRow(
                title: 'Open this machine first',
                value: machine.isDefault,
                onChanged: (_) =>
                    Navigator.of(sheetContext).pop(_MachineChoice.toggleDefault),
              ),
            ],
          ),
        ],
      ),
    );
    if (choice == null || !mounted || widget.bridge != bridge || _changing) {
      return;
    }
    switch (choice) {
      case _MachineChoice.toggleDefault:
        await _run(
          machine.isDefault
              ? bridge.clearDefaultMachine
              : () => bridge.setDefaultMachine(machine.id),
          PhoneSettingsFeedback.saveFailure,
        );
      case _MachineChoice.forget:
        await _forget(machine);
    }
  }

  Future<void> _forget(api.MachineSummary machine) async {
    final bridge = widget.bridge;
    final confirmed = await confirmPhoneAction(
      context: context,
      title: 'Forget ${machine.label}?',
      message: 'It is removed from this phone only.',
      confirmLabel: 'Forget',
    );
    if (!mounted || widget.bridge != bridge || !confirmed) return;
    final delivery = context
        .getInheritedWidgetOfExactType<NotificationDeliveryScope>()
        ?.notifier;
    await _run(() async {
      await bridge.forgetMachine(machine.id);
      delivery?.removeMachine(machine.id);
    }, "Couldn't remove the machine.");
  }

  Future<void> _password(String machineId, api.AccountStatus account) async {
    final bridge = widget.bridge;
    final saved = await showOwnerPasswordSheet(
      context,
      bridge: bridge,
      machineId: machineId,
      account: account,
    );
    if (!saved || !mounted || widget.bridge != bridge || _shown != machineId) {
      return;
    }
    setState(
      () => _account.value = api.AccountStatus(
        username: account.username,
        hasPassword: true,
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final machines = _machines.value;
    final shown = machines == null ? null : _pick(machines);
    final details = _details.value;
    final account = _account.value;
    return PhoneSettingsDetail(
      title: 'Machines',
      surfaceColor: focusSettingsBackground(context),
      machinePicker: PhoneSettingsMachinePicker(
        bridge: widget.bridge,
        machines: machines,
        value: shown?.id,
        onChanged: _changing ? null : _show,
      ),
      children: [
        if (machines != null && shown == null)
          const SettingsNote('No machines are paired yet.'),
        if (shown != null) ...[
          PhoneSettingsSection(
            title: 'Machines',
            child: PhoneSettingsCard(
              iconRows: true,
              children: [
                PhoneSettingsTile(
                  title: 'Name',
                  iconWidget: const MockIcon('monitor', size: 14.4),
                  value: details?.machineName?.trim().isNotEmpty == true
                      ? details!.machineName!.trim()
                      : shown.label,
                  chevron: true,
                  onTap: () => _openDetails(shown),
                ),
                PhoneSettingsTile(
                  title: 'Password',
                  iconWidget: const MockIcon('key', size: 14.4),
                  value: account == null
                      ? null
                      : account.hasPassword
                      ? 'Set'
                      : 'Not set',
                  chevron: true,
                  onTap: account == null
                      ? null
                      : () => _password(shown.id, account),
                ),
              ],
            ),
          ),
          PairedDevicesSection(
            key: ValueKey('devices:${shown.id}'),
            bridge: widget.bridge,
            machineId: shown.id,
          ),
          NetworkSection(
            key: ValueKey('network:${shown.id}'),
            bridge: widget.bridge,
            machineId: shown.id,
          ),
        ],
      ],
    );
  }
}

enum _MachineChoice { toggleDefault, forget }
