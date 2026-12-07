// This phone's profile, after the mock's phone settings index: a card at the
// top with its picture and name, opening a sheet that edits both. The name goes
// to paired machines; the picture stays on this phone.
import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter/material.dart';

import '../avatar_picture.dart';
import '../bridge.dart';
import '../color_tokens.dart';
import '../loading_spinner.dart';
import '../mock_icons.dart';
import '../phone_banner.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import 'settings_widgets.dart' show PhoneField;

/// The words the machine and this sheet use for a name it can't take.
const deviceNameRule = 'Use 1–64 characters without control characters.';

/// The card at the top of the settings index. Tap it to edit the profile.
class DeviceProfileCard extends StatelessWidget {
  const DeviceProfileCard({
    super.key,
    required this.profile,
    required this.onTap,
  });

  /// Null until a name is saved or while it can't be read.
  final api.DeviceProfileInfo? profile;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return Material(
      color: colors.panel,
      clipBehavior: Clip.antiAlias,
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(14),
        side: BorderSide(color: colors.border),
      ),
      child: Semantics(
        button: true,
        label: 'Edit device profile',
        value: profile?.name,
        excludeSemantics: true,
        onTap: onTap,
        child: InkWell(
          onTap: onTap,
          hoverColor: colors.hover,
          highlightColor: colors.hover,
          splashFactory: NoSplash.splashFactory,
          excludeFromSemantics: true,
          child: ConstrainedBox(
            constraints: const BoxConstraints(minHeight: 48),
            child: Padding(
              padding: const EdgeInsets.symmetric(
                horizontal: 12,
                vertical: 8,
              ),
              child: Row(
                children: [
                  _Picture(avatar: profile?.avatar, size: 32, iconSize: 18),
                  const SizedBox(width: 12),
                  Expanded(
                    child: Text(
                      profile?.name ?? 'Name this device',
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: TextStyle(color: colors.textPrimary, fontSize: 14),
                    ),
                  ),
                  const SizedBox(width: 12),
                  MockIcon('right', size: 16, color: colors.textMuted),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// Opens the profile sheet. Returns the saved profile, or null when closed
/// without saving.
Future<api.DeviceProfileInfo?> showDeviceProfileSheet(
  BuildContext context, {
  required KantoBridge bridge,
  required api.DeviceProfileInfo? profile,
  AvatarImagePicker? pickImage,
}) => showPhoneSheet<api.DeviceProfileInfo>(
  context: context,
  backgroundColor: KantoColors.of(context).raised,
  builder: (_) =>
      _ProfileSheet(bridge: bridge, profile: profile, pickImage: pickImage),
);

class _ProfileSheet extends StatefulWidget {
  const _ProfileSheet({
    required this.bridge,
    required this.profile,
    required this.pickImage,
  });

  final KantoBridge bridge;
  final api.DeviceProfileInfo? profile;
  final AvatarImagePicker? pickImage;

  @override
  State<_ProfileSheet> createState() => _ProfileSheetState();
}

class _ProfileSheetState extends State<_ProfileSheet> {
  late final _name = TextEditingController(text: widget.profile?.name ?? '');
  late String? _avatar = widget.profile?.avatar;
  bool _opening = false;
  bool _saving = false;
  String? _error;

  /// Counts picture choices, so a slow one never lands after a newer one.
  int _pick = 0;

  @override
  void dispose() {
    _name.dispose();
    super.dispose();
  }

  Future<void> _choose() async {
    final pick = ++_pick;
    setState(() {
      _opening = true;
      _error = null;
    });
    String? picture;
    String? failure;
    try {
      picture = await pickAvatarPicture(picker: widget.pickImage);
    } catch (_) {
      failure = "Couldn't open this image.";
    }
    if (!mounted || pick != _pick) return;
    setState(() {
      _opening = false;
      if (picture != null) _avatar = picture;
    });
    if (failure != null) showPhoneBanner(context, failure);
  }

  void _remove() => setState(() {
    _pick++;
    _opening = false;
    _avatar = null;
    _error = null;
  });

  Future<void> _save() async {
    final name = _name.text.trim();
    final problem = name.isEmpty
        ? 'Enter a name.'
        : name.runes.length > 64 ||
              name.runes.any((rune) => rune < 0x20 || rune == 0x7f)
        ? deviceNameRule
        : null;
    if (problem != null) {
      setState(() => _error = problem);
      return;
    }
    setState(() {
      _saving = true;
      _error = null;
    });
    try {
      final saved = await widget.bridge.saveDeviceProfile(
        name: name,
        avatar: _avatar,
      );
      if (mounted) Navigator.of(context).pop(saved);
    } catch (error) {
      if (!mounted) return;
      final rule = error == deviceNameRule;
      setState(() {
        _saving = false;
        if (rule) _error = deviceNameRule;
      });
      if (!rule) showPhoneBanner(context, "Couldn't save the profile.");
    }
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final busy = _opening || _saving;
    final error = _error;
    return SafeArea(
      top: false,
      child: SingleChildScrollView(
        padding: EdgeInsets.fromLTRB(
          24,
          24,
          24,
          24 + MediaQuery.viewInsetsOf(context).bottom,
        ),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Center(
              child: Semantics(
                button: true,
                label: 'Change avatar',
                enabled: !busy,
                excludeSemantics: true,
                onTap: busy ? null : _choose,
                child: GestureDetector(
                  onTap: busy ? null : _choose,
                  excludeFromSemantics: true,
                  child: SizedBox.square(
                    dimension: 123,
                    child: Stack(
                      children: [
                        _Picture(avatar: _avatar, size: 120, iconSize: 48),
                        Positioned(
                          right: 0,
                          bottom: 0,
                          child: Container(
                            width: 34,
                            height: 34,
                            alignment: Alignment.center,
                            decoration: BoxDecoration(
                              color: colors.panel,
                              shape: BoxShape.circle,
                              border: Border.all(
                                color: colors.raised,
                                width: 3,
                              ),
                            ),
                            child: MockIcon(
                              'camera',
                              size: 19,
                              color: colors.textPrimary,
                            ),
                          ),
                        ),
                      ],
                    ),
                  ),
                ),
              ),
            ),
            if (_avatar != null)
              Center(
                child: TextButton(
                  onPressed: _saving ? null : _remove,
                  child: const Text('Remove avatar'),
                ),
              ),
            if (_opening)
              const Padding(
                padding: EdgeInsets.only(top: 4),
                child: Center(
                  child: LoadingSpinner('Opening image', inline: true),
                ),
              ),
            const SizedBox(height: 12),
            Text(
              'Choose a picture with the camera button.',
              textAlign: TextAlign.center,
              style: TextStyle(color: colors.textMuted, fontSize: 13),
            ),
            const SizedBox(height: 24),
            PhoneField(
              label: 'Device name',
              child: TextField(
                controller: _name,
                enabled: !_saving,
                maxLength: 64,
                autocorrect: false,
                onChanged: (_) {
                  if (_error != null) setState(() => _error = null);
                },
                onSubmitted: (_) {
                  if (!busy) unawaited(_save());
                },
                decoration: const InputDecoration(counterText: ''),
              ),
            ),
            if (error != null)
              Padding(
                padding: const EdgeInsets.only(top: 8),
                child: Text(
                  error,
                  style: TextStyle(color: colors.danger, fontSize: 13),
                ),
              ),
            const SizedBox(height: 24),
            Center(
              child: FilledButton(
                onPressed: busy ? null : _save,
                style: FilledButton.styleFrom(
                  minimumSize: const Size(0, 48),
                  padding: const EdgeInsets.symmetric(horizontal: 28),
                  shape: const StadiumBorder(),
                ),
                child: const Text('Save profile'),
              ),
            ),
            const SizedBox(height: 12),
            Center(
              child: TextButton(
                onPressed: _saving ? null : () => Navigator.of(context).pop(),
                style: TextButton.styleFrom(minimumSize: const Size(0, 44)),
                child: const Text('Cancel'),
              ),
            ),
          ],
        ),
      ),
    );
  }
}

/// The phone's picture in a circle, or the laptop icon while it has none.
class _Picture extends StatelessWidget {
  const _Picture({
    required this.avatar,
    required this.size,
    required this.iconSize,
  });

  final String? avatar;
  final double size;
  final double iconSize;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final icon = Center(
      child: MockIcon('laptop', size: iconSize, color: colors.textSecondary),
    );
    final bytes = _decode(avatar);
    return Container(
      width: size,
      height: size,
      clipBehavior: Clip.antiAlias,
      decoration: BoxDecoration(
        color: size > 32 ? colors.panel : colors.raised,
        shape: BoxShape.circle,
        border: size > 32 ? Border.all(color: colors.border) : null,
      ),
      child: bytes == null
          ? icon
          : Image.memory(
              bytes,
              fit: BoxFit.cover,
              gaplessPlayback: true,
              errorBuilder: (_, _, _) => icon,
            ),
    );
  }
}

/// The bytes of a PNG or JPEG data URL, or null for anything else.
Uint8List? _decode(String? avatar) {
  if (avatar == null) return null;
  for (final lead in ['data:image/png;base64,', 'data:image/jpeg;base64,']) {
    if (!avatar.startsWith(lead)) continue;
    try {
      return base64Decode(avatar.substring(lead.length));
    } on FormatException {
      return null;
    }
  }
  return null;
}
