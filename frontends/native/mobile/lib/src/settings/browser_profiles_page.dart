import 'dart:convert';

import 'package:flutter/material.dart';

import '../bridge.dart';
import '../phone_banner.dart';
import '../phone_motion.dart';
import '../workspace/browser_profiles.dart';
import '../color_tokens.dart';
import 'phone_confirm_sheet.dart';
import 'phone_settings_detail.dart';
import 'phone_settings_dropdown.dart';
import 'settings_widgets.dart' show PhoneField;

class BrowserProfilesPage extends StatelessWidget {
  const BrowserProfilesPage({super.key, required this.bridge, this.machineId});

  final KantoBridge bridge;
  final String? machineId;

  @override
  Widget build(BuildContext context) => _BrowserProfiles(
    key: ValueKey((bridge, machineId)), bridge: bridge, machineId: machineId,
  );
}

class _BrowserProfiles extends StatefulWidget {
  const _BrowserProfiles({super.key, required this.bridge, this.machineId});

  final KantoBridge bridge;
  final String? machineId;

  @override
  State<_BrowserProfiles> createState() => _BrowserProfilesState();
}

class _BrowserProfilesState extends State<_BrowserProfiles> {
  BrowserProfiles? _roster;
  bool _savingAgent = false;
  bool _clearing = false;

  @override
  void initState() {
    super.initState();
    _load();
  }

  Future<void> _load() async {
    await _readRoster();
  }

  Future<BrowserProfiles?> _readRoster() async {
    final machine = widget.machineId;
    if (machine == null) return null;
    try {
      final roster = BrowserProfiles.decode(
        await widget.bridge.phoneBrowserProfiles(machine),
      );
      if (mounted) _publish(roster);
      return roster;
    } catch (_) {
      // Changes apply only to a roster read from this machine.
      return null;
    }
  }

  void _publish(BrowserProfiles roster) {
    if ((_roster?.revision ?? -1) <= roster.revision) {
      setState(() => _roster = roster);
    }
  }

  Future<BrowserProfiles> _write(
    BrowserProfiles reviewed,
    String action,
    Map<String, Object?> fields,
  ) async {
    final before = reviewed;
    try {
      final roster = BrowserProfiles.decode(
        await widget.bridge.phoneChangeBrowserProfiles(
          widget.machineId!,
          before.change(action, fields),
        ),
      );
      if (mounted) _publish(roster);
      return roster;
    } catch (_) {
      final after = await _readRoster();
      if (after != null && _confirmsChange(before, after, action, fields)) {
        return after;
      }
      rethrow;
    }
  }

  Future<void> _setAgent(BrowserProfiles reviewed, String id) async {
    if (_savingAgent) return;
    setState(() => _savingAgent = true);
    try {
      await _write(reviewed, 'set_agent', {'id': id.isEmpty ? null : id});
    } catch (_) {
      if (mounted) showPhoneBanner(context, _unconfirmedProfileChange);
    } finally {
      if (mounted) setState(() => _savingAgent = false);
    }
  }

  Future<void> _clear() async {
    final machine = widget.machineId;
    if (machine == null || _clearing) return;
    final confirmed = await confirmPhoneAction(
      context: context,
      title: 'Clear browsing data?',
      message:
          'Saved pages and history in the Kanto browser are removed. '
          'Sign-ins stay.',
      confirmLabel: 'Clear',
    );
    if (!confirmed || !mounted) return;
    setState(() => _clearing = true);
    try {
      await widget.bridge.phoneClearBrowsingData(machine);
      if (mounted) showPhoneBanner(context, 'Cleared');
    } catch (_) {
      if (mounted) showPhoneBanner(context, "Couldn't clear browsing data.");
    } finally {
      if (mounted) setState(() => _clearing = false);
    }
  }

  Future<void> _edit(
    BrowserProfiles roster, [
    SavedBrowserProfile? profile,
  ]) async {
    if (_savingAgent) return;
    await showPhoneSheet<void>(
      context: context,
      builder: (_) => _ProfileEditor(
        profile: profile,
        roster: roster,
        write: _write,
        reload: _readRoster,
      ),
    );
    if (mounted) _load();
  }

  @override
  Widget build(BuildContext context) {
    final roster = _roster;
    return PhoneSettingsDetail(
      title: 'Browser',
      referenceStyle: true,
      onRefresh: _load,
      children: [
        PhoneSettingsSection(
          title: 'Browsing',
          referenceStyle: true,
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              PhoneSettingsCard(children: [
                PhoneSettingsTile(
                  title: 'Profiles',
                  subtitle: 'Each keeps its own cookies and sign-ins',
                  trailing: OutlinedButton(
                    onPressed: roster == null || _savingAgent
                        ? null
                        : () => _edit(roster),
                    child: const Text('Add profile'),
                  ),
                ),
                for (final profile in roster?.profiles ?? <SavedBrowserProfile>[])
                  PhoneSettingsTile(
                    title: profile.name,
                    trailing: Row(mainAxisSize: MainAxisSize.min, children: [
                      if (profile.id == roster?.defaultProfile)
                        Text(
                          'Default',
                          style: TextStyle(color: KantoColors.of(context).textMuted),
                        ),
                      const Icon(Icons.chevron_right, size: 16),
                    ]),
                    onTap: _savingAgent || roster == null
                        ? null
                        : () => _edit(roster, profile),
                  ),
              ]),
              const SizedBox(height: 12),
              PhoneSettingsCard(children: [
                const PhoneSettingsTile(title: 'Agent profile'),
                Padding(
                  padding: const EdgeInsets.fromLTRB(11, 0, 11, 10),
                  child: PhoneSettingsDropdown<String>(
                    title: 'Agent profile',
                    initialValue: roster?.agentProfile ?? '',
                    items: [
                      const DropdownMenuItem(value: '', child: Text('Separate session (signed out)')),
                      for (final profile in roster?.profiles ?? <SavedBrowserProfile>[])
                        DropdownMenuItem(value: profile.id, child: Text(profile.name)),
                    ],
                    onChanged: roster == null || _savingAgent ? null : (id) {
                      if (id != null && id != (roster.agentProfile ?? '')) {
                        _setAgent(roster, id);
                      }
                    },
                  ),
                ),
              ]),
            ],
          ),
        ),
        PhoneSettingsSection(
          title: 'Browsing data',
          referenceStyle: true,
          child: PhoneSettingsCard(
            children: [
              PhoneSettingsTile(
                title: 'Clear browsing data',
                onTap: widget.machineId == null || _clearing ? null : _clear,
              ),
            ],
          ),
        ),
      ],
    );
  }
}

const _unconfirmedProfileChange = "Couldn't confirm the profile change.";

bool _confirmsChange(
  BrowserProfiles before,
  BrowserProfiles after,
  String action,
  Map<String, Object?> fields,
) {
  if (after.revision <= before.revision) return false;
  final id = fields['id'];
  final name = fields['name'];
  return switch (action) {
    'create' => after.revision == before.revision + 1 &&
        after.profiles.any(
          (profile) => profile.name == name &&
              !before.profiles.any((old) => old.id == profile.id),
        ),
    'rename' => after.profiles.any(
      (profile) => profile.id == id && profile.name == name,
    ),
    'delete' => !after.profiles.any((profile) => profile.id == id),
    'set_default' => after.defaultProfile == id,
    'set_agent' => after.agentProfile == id,
    _ => false,
  };
}

class _ProfileEditor extends StatefulWidget {
  const _ProfileEditor({
    required this.profile,
    required this.roster,
    required this.write,
    required this.reload,
  });

  final SavedBrowserProfile? profile;
  final BrowserProfiles roster;
  final Future<BrowserProfiles> Function(
    BrowserProfiles,
    String,
    Map<String, Object?>,
  ) write;
  final Future<BrowserProfiles?> Function() reload;

  @override
  State<_ProfileEditor> createState() => _ProfileEditorState();
}

class _ProfileEditorState extends State<_ProfileEditor> {
  late BrowserProfiles _roster = widget.roster;
  late final _name = TextEditingController(text: widget.profile?.name);
  bool _pending = false;
  bool _showRoster = false;

  @override
  void dispose() {
    _name.dispose();
    super.dispose();
  }

  SavedBrowserProfile? get _profile =>
      _roster.profiles.where((p) => p.id == widget.profile?.id).firstOrNull;

  Future<void> _save(String action, Map<String, Object?> fields) async {
    if (_pending) return;
    setState(() => _pending = true);
    try {
      final roster = await widget.write(_roster, action, fields);
      if (!mounted) return;
      setState(() {
        _pending = false;
        _roster = roster;
      });
      if (action != 'set_default') {
        WidgetsBinding.instance.addPostFrameCallback((_) {
          if (mounted) Navigator.of(context).pop();
        });
      }
    } catch (_) {
      if (!mounted) return;
      BrowserProfiles? refreshed;
      try {
        refreshed = await widget.reload();
      } catch (_) {
        // Keep the reviewed revision when the current roster is unavailable.
      }
      if (!mounted) return;
      final changed =
          refreshed != null && refreshed.revision > _roster.revision;
      setState(() {
        _pending = false;
        if (changed) {
          _roster = refreshed!;
          _showRoster = true;
        }
      });
      showPhoneBanner(
        context,
        changed
            ? widget.profile != null && _profile == null
                  ? 'This profile was removed.'
                  : 'Profiles changed. Review them before trying again.'
            : switch (action) {
                'delete' => "Couldn't delete the profile.",
                'set_default' => "Couldn't change the default profile.",
                _ => "Couldn't save the profile.",
              },
      );
    }
  }

  Future<void> _confirmDelete(String id) async {
    // The server uses the first remaining profile in this roster.
    final replacement = id == _roster.defaultProfile
        ? _roster.profiles.where((profile) => profile.id != id).firstOrNull
        : null;
    final defaultChange = replacement == null
        ? ''
        : '\n${replacement.name} will become the default profile.';
    final confirmed = await confirmPhoneAction(
      context: context,
      title: 'Delete ${_profile!.name}?',
      message: 'Its cookies, sign-ins and passwords are removed.$defaultChange',
      confirmLabel: 'Delete',
    );
    if (mounted && confirmed) await _save('delete', {'id': id});
  }

  @override
  Widget build(BuildContext context) {
    final profile = _profile;
    final id = profile?.id;
    final removed = widget.profile != null && profile == null;
    final name = _name.text.trim();
    final valid = name.isNotEmpty && utf8.encode(name).length <= 64 &&
        !name.contains(RegExp(r'[\x00-\x1f\x7f-\x9f]'));
    return PopScope(
      canPop: !_pending,
      child: SingleChildScrollView(
        padding: const EdgeInsets.all(16),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Text(
              profile?.name ?? widget.profile?.name ?? 'New profile',
              style: Theme.of(context).textTheme.titleMedium,
            ),
            const SizedBox(height: 12),
            PhoneField(
              label: 'Name',
              child: TextField(
                controller: _name,
                enabled: !_pending && !removed,
                decoration: const InputDecoration(hintText: 'Work'),
                onChanged: (_) => setState(() {}),
              ),
            ),
            if (id != null) ...[
              const SizedBox(height: 12),
              PhoneSettingsCard(children: [
                PhoneSettingsTile(
                  title: 'Default profile',
                  subtitle: _roster.profiles
                      .where((p) => p.id == _roster.defaultProfile)
                      .firstOrNull
                      ?.name,
                  trailing: _roster.defaultProfile == id
                      ? const Text('This is the default')
                      : OutlinedButton(
                          onPressed: _pending ? null : () => _save('set_default', {'id': id}),
                          child: const Text('Make default'),
                        ),
                ),
              ]),
            ],
            if (_showRoster) ...[
              const SizedBox(height: 12),
              PhoneSettingsCard(
                children: [
                  const PhoneSettingsTile(title: 'Current profiles'),
                  for (final profile in _roster.profiles)
                    PhoneSettingsTile(
                      title: profile.name,
                      trailing: profile.id == _roster.defaultProfile
                          ? const Text('Default')
                          : null,
                    ),
                ],
              ),
            ],
            const SizedBox(height: 12),
            Row(children: [
              if (id != null && _roster.profiles.length > 1)
                TextButton(onPressed: _pending ? null : () => _confirmDelete(id), child: const Text('Delete')),
              const Spacer(),
              TextButton(onPressed: _pending ? null : () => Navigator.pop(context), child: const Text('Cancel')),
              FilledButton(
                onPressed:
                    _pending || removed || !valid || profile?.name == name
                    ? null
                    : () => _save(
                        id == null ? 'create' : 'rename',
                        {'id': ?id, 'name': name},
                      ),
                child: const Text('Save'),
              ),
            ]),
          ],
        ),
      ),
    );
  }
}
