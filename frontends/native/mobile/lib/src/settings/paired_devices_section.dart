import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../bridge.dart';
import '../color_tokens.dart';
import '../grabber_sheet.dart';
import '../mock_icons.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import 'phone_preferences.dart';
import 'phone_settings_detail.dart';
import 'settings_widgets.dart';

/// The Machines page's "Paired devices": the devices that can reach one
/// machine. A device row opens a sheet whose one red button revokes it; "Add
/// device" makes a pairing code for another device.
class PairedDevicesSection extends StatefulWidget {
  const PairedDevicesSection({
    super.key,
    required this.bridge,
    required this.machineId,
  });

  final KantoBridge bridge;
  final String machineId;

  @override
  State<PairedDevicesSection> createState() => _PairedDevicesSectionState();
}

class _PairedDevicesSectionState extends State<PairedDevicesSection> {
  final _devices = SettingsRead<List<api.DeviceRow>>();
  final _feedback = PhoneSettingsFeedback();
  int _resource = 0;
  bool _acting = false;

  @override
  void initState() {
    super.initState();
    _reload();
  }

  @override
  void didUpdateWidget(PairedDevicesSection oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.bridge != widget.bridge ||
        oldWidget.machineId != widget.machineId) {
      _resource++;
      _acting = false;
      _devices.cancel(clear: true);
      _reload();
    }
  }

  @override
  void dispose() {
    _devices.cancel();
    super.dispose();
  }

  void _reload() {
    final machineId = widget.machineId;
    final bridge = widget.bridge;
    _devices.load(
      () async => List.of(await bridge.pairedDevices(machineId)),
      () => setState(() {}),
    );
  }

  Future<void> _open(api.DeviceRow device) async {
    if (_acting) return;
    final resource = _resource;
    final revoke = await showPhoneSheet<bool>(
      context: context,
      builder: (sheetContext) => GrabberSheetBody(
        footer: PhoneSheetAction(
          label: 'Revoke access',
          danger: true,
          onPressed: () => Navigator.of(sheetContext).pop(true),
        ),
        children: [
          PhoneSheetTitle(device.name),
          Text(
            'It has to pair again to reconnect. Its chats stay.',
            style: TextStyle(
              color: KantoColors.of(sheetContext).textMuted,
              fontSize: 12,
              height: 1.45,
            ),
          ),
        ],
      ),
    );
    if (!mounted || resource != _resource || revoke != true || _acting) {
      return;
    }
    final finish = _feedback.begin(context);
    _acting = true;
    var removed = false;
    try {
      removed = await widget.bridge.revokeDevice(
        machineId: widget.machineId,
        deviceId: device.id,
      );
    } catch (_) {
      // The list stays as it was until a read succeeds.
    }
    if (!mounted || resource != _resource) return;
    _acting = false;
    if (removed) {
      _reload();
    } else {
      finish("Couldn't remove the device.");
    }
  }

  Future<void> _addDevice() async {
    if (_acting) return;
    final resource = _resource;
    final finish = _feedback.begin(context);
    _acting = true;
    api.PairingOfferView? offer;
    try {
      offer = await widget.bridge.createPairingOffer(widget.machineId);
    } catch (_) {
      if (mounted && resource == _resource) finish("Couldn't add the device.");
    } finally {
      if (resource == _resource) _acting = false;
    }
    if (offer == null || !mounted || resource != _resource) return;
    await showPhoneSheet<void>(
      context: context,
      builder: (_) => _PairingCodeSheet(offer: offer!),
    );
  }

  @override
  Widget build(BuildContext context) {
    final devices = _devices.value;
    return PhoneSettingsSection(
      title: 'Paired devices',
      child: PhoneSettingsCard(
        iconRows: true,
        children: [
          for (final device in devices ?? const <api.DeviceRow>[])
            device.enabled
                ? PhoneSettingsTile(
                    key: ValueKey(device.id),
                    title: device.name,
                    iconWidget: const MockIcon('laptop', size: 14.4),
                    onTap: () => _open(device),
                  )
                : PhoneSettingsTile(
                    key: ValueKey(device.id),
                    title: device.name,
                    iconWidget: const MockIcon('laptop', size: 14.4),
                    trailing: const PhoneChip('Revoked'),
                  ),
          PhoneAddRow(
            label: 'Add device',
            onTap: devices == null ? null : _addDevice,
          ),
        ],
      ),
    );
  }
}

/// The mock's "Add a device" sheet: the code and one Copy code button.
class _PairingCodeSheet extends StatefulWidget {
  const _PairingCodeSheet({required this.offer});

  final api.PairingOfferView offer;

  @override
  State<_PairingCodeSheet> createState() => _PairingCodeSheetState();
}

class _PairingCodeSheetState extends State<_PairingCodeSheet> {
  Timer? _expiryTimer;
  Timer? _copiedTimer;
  bool _copied = false;

  DateTime get _expiry => DateTime.fromMillisecondsSinceEpoch(
    widget.offer.expiresAt.toInt() * 1000,
  );

  @override
  void initState() {
    super.initState();
    final remaining = _expiry.difference(DateTime.now());
    if (remaining > Duration.zero) {
      _expiryTimer = Timer(remaining, () => setState(() {}));
    }
  }

  @override
  void dispose() {
    _expiryTimer?.cancel();
    _copiedTimer?.cancel();
    super.dispose();
  }

  Future<void> _copy() async {
    await Clipboard.setData(ClipboardData(text: widget.offer.ticket));
    if (!mounted) return;
    setState(() => _copied = true);
    _copiedTimer?.cancel();
    _copiedTimer = Timer(const Duration(milliseconds: 1600), () {
      if (mounted) setState(() => _copied = false);
    });
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final active = _expiry.isAfter(DateTime.now());
    final dates = MaterialLocalizations.of(context);
    return GrabberSheetBody(
      footer: PhoneSheetAction(
        label: _copied ? 'Copied' : 'Copy code',
        onPressed: active ? _copy : null,
      ),
      children: [
        const PhoneSheetTitle('Add a device'),
        if (active) ...[
          Semantics(
            label: 'Pairing code',
            child: Container(
              padding: const EdgeInsets.all(10.8),
              decoration: BoxDecoration(
                color: colors.canvas,
                border: Border.all(color: colors.border),
                borderRadius: BorderRadius.circular(7.2),
              ),
              child: SelectableText(
                widget.offer.ticket,
                style: TextStyle(
                  color: colors.textPrimary,
                  fontFamily: 'Phone Mono',
                  fontSize: 10.8,
                  height: 1.55,
                ),
              ),
            ),
          ),
          SettingsNote(
            'Expires ${dates.formatShortDate(_expiry)} at '
            '${dates.formatTimeOfDay(TimeOfDay.fromDateTime(_expiry))}.',
          ),
        ] else
          const SettingsNote('This code has expired.'),
      ],
    );
  }
}
