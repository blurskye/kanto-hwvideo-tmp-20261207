import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart';

import '../bridge.dart';
import '../color_tokens.dart';
import '../mock_icons.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import 'about_page.dart';
import 'agents_page.dart';
import 'appearance_page.dart';
import 'backup_import_page.dart';
import 'bots_page.dart';
import 'browser_profiles_page.dart';
import 'connected_machines_page.dart';
import 'connectors_page.dart';
import 'device_profile.dart';
import 'editor_terminal_page.dart';
import 'extensions_mcp_page.dart';
import 'focus_settings_dialog.dart' show focusSettingsBackground;
import 'general_profile_page.dart';
import 'hooks_page.dart';
import 'media_voice_page.dart';
import 'memory_page.dart';
import 'model_overrides_page.dart';
import 'model_serving_page.dart';
import 'notifications_page.dart';
import 'phone_settings_detail.dart' show SettingsRead;
import 'phone_settings_shell.dart';
import 'pools_models_page.dart';
import 'projects_page.dart';
import 'prompts_page.dart';
import 'provider_accounts_page.dart';
import 'quota_usage_page.dart';
import 'secrets_page.dart';
import 'settings_widgets.dart';
import 'shortcuts_page.dart';
import 'skills_page.dart';
import 'storage_data_page.dart';
import 'tools_permissions_page.dart';

typedef _SettingsEntry = ({
  String id,
  String title,
  String icon,
  String keywords,
  WidgetBuilder builder,
});

/// The words of [text], lowercased: letters and digits only.
List<String> _words(String text) => text
    .toLowerCase()
    .split(RegExp(r'[^\p{L}\p{N}]+', unicode: true))
    .where((word) => word.isNotEmpty)
    .toList();

/// Every word typed starts a word of the metadata: "co" finds Connectors and
/// colour, not "background".
bool settingsSearchMatches(String query, String metadata) {
  final haystack = _words(metadata);
  return _words(
    query,
  ).every((word) => haystack.any((candidate) => candidate.startsWith(word)));
}

/// The phone settings index: the mock's groups (App, AI, Tools, Machine, Data
/// & updates), searched by title and keywords. Each section keeps its own page
/// and backend calls.
class SettingsScreen extends StatefulWidget {
  const SettingsScreen({
    super.key,
    required this.bridge,
    this.machineId,
    this.onMachinesChanged,
    this.onOpenChat,
    this.onOpenSchedules,
  });

  final KantoBridge bridge;

  /// The machine machine pages open on, or null when none is chosen.
  final String? machineId;
  final VoidCallback? onMachinesChanged;

  /// Leave settings for a chat or for Schedules. Projects is listed when the
  /// app gives both, since its pages open chats and schedules.
  final OpenChat? onOpenChat;
  final VoidCallback? onOpenSchedules;

  @override
  State<SettingsScreen> createState() => _SettingsScreenState();
}

class _SettingsScreenState extends State<SettingsScreen> {
  String _query = '';
  Animation<double>? _detailAnimation;
  final _mouse = RendererBinding.instance.mouseTracker;
  final _profile = SettingsRead<api.DeviceProfileInfo?>();

  @override
  void initState() {
    super.initState();
    _mouse.addListener(_mouseChanged);
    _profile.load(widget.bridge.deviceProfile, () => setState(() {}));
  }

  @override
  void dispose() {
    _mouse.removeListener(_mouseChanged);
    _profile.cancel();
    super.dispose();
  }

  Future<void> _editProfile() async {
    _profile.cancel();
    final saved = await showDeviceProfileSheet(
      context,
      bridge: widget.bridge,
      profile: _profile.value,
    );
    if (saved != null && mounted) setState(() => _profile.value = saved);
  }

  void _mouseChanged() {
    if (mounted) setState(() {});
  }

  _SettingsEntry _entry(
    String id,
    String title,
    String icon,
    String keywords,
    WidgetBuilder builder,
  ) => (
    id: id,
    title: title,
    icon: icon,
    keywords: keywords,
    builder: builder,
  );

  List<(String, List<_SettingsEntry>)> get _sections {
    final bridge = widget.bridge;
    final machineId = widget.machineId;
    return [
      (
        'App',
        [
          _entry(
            'app',
            'General',
            'settings',
            'machines add remote machine pair startup open with last chat '
                'new chat dashboard response stats context injection sound '
                'chime confirm delete paste files attachments copy buttons '
                'clipboard',
            _general,
          ),
          _entry(
            'appearance',
            'Appearance',
            'panel',
            'theme themes color scheme system light dark ocean ember grove '
                'iris rose contrast glass interface scale code size font '
                'typography monospace word wrap reduced motion density layout '
                'chat width',
            (_) => AppearancePage(bridge: bridge),
          ),
          _entry(
            'notifications',
            'Notifications',
            'bell',
            'completion approval question failure schedule low quota '
                'exhaustion expiring resets permission quiet hours background '
                'delivery',
            (_) => const NotificationsPage(),
          ),
          // Shortcuts are keyboard-only: listed only while a mouse is attached.
          if (_mouse.mouseIsConnected)
            _entry(
              'shortcuts',
              'Shortcuts',
              'keyboard',
              'search actions custom keymap bindings conflicts reset import '
                  'export hotkeys',
              (_) => ShortcutsPage(bridge: bridge),
            ),
        ],
      ),
      (
        'AI',
        [
          _entry(
            'providers',
            'Providers',
            'plug',
            'add connection provider account oauth api key credentials '
                'reconnect pause resume label remove user agent endpoint '
                'memberships',
            (_) => ProviderAccountsPage(bridge: bridge, machineId: machineId),
          ),
          _entry(
            'pools-models',
            'Models',
            'layers',
            'pool slug route account catalog model defaults reasoning effort '
                'failover',
            (_) => PoolsModelsPage(bridge: bridge, machineId: machineId),
          ),
          _entry(
            'model-overrides',
            'Model overrides',
            'code',
            'per model system prompt override tool style lean codemode code '
                'mode exec script guided codemode pi scripts reasoning effort '
                'context limit provider',
            (_) => ModelOverridesPage(bridge: bridge, machineId: machineId),
          ),
          _entry(
            'serving',
            'Model serving',
            'send',
            'serve models gateway openrouter proxy http api key endpoint openai '
                'compatible connected instance kanto provider share',
            (_) => ModelServingPage(bridge: bridge, machineId: machineId),
          ),
          _entry(
            'agents',
            'Agents',
            'agent',
            'create duplicate delete name instructions prompt custom '
                'delegation subagents profile harness tools limits model pool '
                'effort save discard',
            (_) => AgentsPage(bridge: bridge, machineId: machineId),
          ),
          _entry(
            'bots',
            'Bots',
            'messages',
            'bot defaults copy worktree plain copy engine sandbox container '
                'virtual machine remote projects live copy secrets approvals '
                'connections telegram discord slack',
            (_) => BotsPage(
              bridge: bridge,
              machineId: machineId,
              onOpenChat: widget.onOpenChat,
              onOpenSchedules: widget.onOpenSchedules,
            ),
          ),
          _entry(
            'prompts',
            'Prompts',
            'prompt',
            'prompt library kanto prompt system prompt reminder prompt stack '
                'instructions every agent bot blocks fill-ins linked copy '
                'instruction bundles extensions',
            (_) => PromptsPage(bridge: bridge, machineId: machineId),
          ),
          _entry(
            'memory',
            'Memory',
            'brain',
            'memory md folder memory agent embeddings learn recall forget',
            (_) => MemoryPage(bridge: bridge, machineId: machineId),
          ),
          _entry(
            'media-voice',
            'Media & voice',
            'image',
            'image video transcription speech realtime pool models '
                'acquisition privacy devices voices languages native support',
            (_) => MediaVoicePage(bridge: bridge, machineId: machineId),
          ),
          _entry(
            'quota-usage',
            'Usage',
            'chart',
            'overview accounts reports requests statistics trends tokens cost '
                'latency first token time reset benefit capacity freshness '
                'filters',
            (_) => QuotaUsagePage(bridge: bridge, machineId: machineId),
          ),
        ],
      ),
      (
        'Tools',
        [
          _entry(
            'tools',
            'Tools & permissions',
            'wrench',
            'builtin provider tools approval policy enabled granted scope '
                'path program network sandbox enforcement binding pool pinned '
                'account connect',
            (_) => ToolsPermissionsPage(bridge: bridge, machineId: machineId),
          ),
          _entry(
            'extensions',
            'Extensions & MCP',
            'puzzle',
            'installed plugins instruction bundles mcp directory search add '
                'import configure enable disable permissions secrets version '
                'update uninstall discovery failures',
            (_) => ExtensionsMcpPage(bridge: bridge, machineId: machineId),
          ),
          _entry(
            'skills',
            'Skills',
            'book',
            'skill SKILL.md agent skills install git url repository folder '
                'preview files personal project copy move update remove on off',
            (_) => SkillsPage(bridge: bridge, machineId: machineId),
          ),
          _entry(
            'connectors',
            'Connectors',
            'chat',
            'discord telegram slack external service bot identity destination '
                'sender grants action access activity pause reconnect '
                'disconnect credentials',
            (_) => ConnectorsPage(bridge: bridge, machineId: machineId),
          ),
          _entry(
            'hooks',
            'Hooks',
            'bolt',
            'event trigger scripts checks notifications scope filters action '
                'permissions timeout order failure policy activity test '
                'disabled import',
            (_) => HooksPage(bridge: bridge, machineId: machineId),
          ),
          _entry(
            'editor-terminal',
            'Editor & terminal',
            'terminal',
            'plain manual vim editor choice command KANTO_EDITOR shell keymap '
                'language servers formatter diagnostics lifecycle',
            (_) => EditorTerminalPage(bridge: bridge, machineId: machineId),
          ),
          _entry(
            'browser',
            'Browser',
            'window',
            'web agent browser access profiles cookies incognito open links '
                'search engine preview trackers recordings frame rate key '
                'presses passwords logins sign in autofill',
            (_) => BrowserProfilesPage(bridge: bridge, machineId: machineId),
          ),
        ],
      ),
      (
        'Machine',
        [
          _entry(
            'machines',
            'Machines',
            'monitor',
            'machine name platform default forget owner password paired '
                'devices revoke pairing code add device network default route '
                'proxies proxy per-service routes',
            (_) => _connectedMachines(),
          ),
          if ((widget.onOpenChat, widget.onOpenSchedules) case (
            final openChat?,
            final openSchedules?,
          ))
            _entry(
              'projects',
              'Projects',
              'folder',
              'project folder path label bot copy worktree plain copy',
              (_) => ProjectsPage(
                bridge: bridge,
                machineId: machineId,
                onOpenChat: openChat,
                onOpenSchedules: openSchedules,
              ),
            ),
          _entry(
            'secrets',
            'Secrets',
            'key',
            'metadata named secret provider connector mcp service tool hook '
                'environment add replace revoke delete expiry consumer '
                'reference write only protected',
            (_) => SecretsPage(bridge: bridge, machineId: machineId),
          ),
        ],
      ),
      (
        'Data & updates',
        [
          _entry(
            'storage',
            'Storage',
            'database',
            'canonical sqlite local files size attachments saved caches '
                'retention cleanup preview vector service',
            (_) => StorageDataPage(bridge: bridge, machineId: machineId),
          ),
          _entry(
            'backup-import',
            'Import & export',
            'download',
            'preview data configuration export import collision drafts '
                'protected secret backup restore verification recovery',
            (_) => BackupImportPage(bridge: bridge, machineId: machineId),
          ),
          _entry(
            'about-updates',
            'About',
            'info',
            'installed daemon frontend version build provenance update policy '
                'check install restart impact licences licenses diagnostics '
                'health report logs',
            (_) => AboutUpdatesPage(bridge: bridge, machineId: machineId),
          ),
        ],
      ),
    ];
  }

  Future<void> _open(_SettingsEntry row) async {
    final route = PhoneSettingsRoute<void>(
      builder: row.builder,
      reducedMotion: phoneReducedMotion(context),
    );
    final closed = Navigator.of(context).push<void>(route);
    setState(() => _detailAnimation = route.animation);
    await closed;
    if (mounted) setState(() => _detailAnimation = null);
  }

  Widget _connectedMachines([String? machineId]) => ConnectedMachinesPage(
    bridge: widget.bridge,
    machineId: machineId,
    activeMachineId: widget.machineId,
    onMachinesChanged: widget.onMachinesChanged,
  );

  Widget _general(BuildContext _) => GeneralProfilePage(
    bridge: widget.bridge,
    machineId: widget.machineId,
    onMachinesChanged: widget.onMachinesChanged,
    onOpenMachine: (machineId) => Navigator.of(context).push<void>(
      PhoneSettingsRoute<void>(
        builder: (_) => _connectedMachines(machineId),
        reducedMotion: phoneReducedMotion(context),
      ),
    ),
  );

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final background = focusSettingsBackground(context);
    final sections = [
      for (final (title, rows) in _sections)
        (
          title,
          [
            for (final row in rows)
              if (settingsSearchMatches(_query, '${row.title} ${row.keywords}'))
                row,
          ],
        ),
    ].where((section) => section.$2.isNotEmpty).toList();
    final page = Scaffold(
      backgroundColor: background,
      appBar: PhoneSettingsHeader(
        title: 'Settings',
        backTooltip: 'Back to app',
        backgroundColor: background,
      ),
      body: SafeArea(
        child: ListView(
          padding: const EdgeInsets.fromLTRB(16, 16, 16, 24),
          children: [
            PhoneSearchField(
              hint: 'Search settings',
              onChanged: (value) => setState(() => _query = value),
            ),
            const SizedBox(height: 22),
            if (_query.trim().isEmpty) ...[
              DeviceProfileCard(
                profile: _profile.value,
                onTap: () => unawaited(_editProfile()),
              ),
              const SizedBox(height: 22),
            ],
            if (sections.isEmpty) const SettingsNote('No settings found'),
            for (final (title, rows) in sections)
              Padding(
                padding: const EdgeInsets.only(bottom: 22),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    Semantics(
                      header: true,
                      child: Padding(
                        padding: const EdgeInsets.only(bottom: 6),
                        child: Text(
                          title,
                          style: TextStyle(
                            color: colors.textMuted,
                            fontSize: 13,
                            fontWeight: FontWeight.w600,
                          ),
                        ),
                      ),
                    ),
                    _SettingsGroupCard(
                      children: [
                        for (final row in rows)
                          _SettingsLink(
                            key: ValueKey('settings-destination-${row.id}'),
                            title: row.title,
                            icon: row.icon,
                            onTap: () => _open(row),
                          ),
                      ],
                    ),
                  ],
                ),
              ),
          ],
        ),
      ),
    );
    final animation = _detailAnimation ?? kAlwaysDismissedAnimation;
    return AnimatedBuilder(
      animation: animation,
      child: page,
      builder: (context, child) => FractionalTranslation(
        translation: Offset(
          -.24 * phoneSettingsEase.transform(animation.value),
          0,
        ),
        child: child,
      ),
    );
  }
}

/// One group's card: 14 rounded, bordered, rows split by inset lines.
class _SettingsGroupCard extends StatelessWidget {
  const _SettingsGroupCard({required this.children});

  final List<Widget> children;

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
      child: Column(
        children: [
          for (var index = 0; index < children.length; index++) ...[
            if (index > 0)
              Divider(
                height: 1,
                thickness: 1,
                indent: 52,
                endIndent: 12,
                color: colors.border,
              ),
            children[index],
          ],
        ],
      ),
    );
  }
}

/// A destination row: the icon tile, the title and the chevron, 48 high.
class _SettingsLink extends StatelessWidget {
  const _SettingsLink({
    super.key,
    required this.title,
    required this.icon,
    required this.onTap,
  });

  final String title;
  final String icon;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return InkWell(
      onTap: onTap,
      hoverColor: colors.hover,
      highlightColor: colors.hover,
      splashFactory: NoSplash.splashFactory,
      child: ConstrainedBox(
        constraints: const BoxConstraints(minHeight: 48),
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
          child: Row(
            children: [
              Container(
                width: 30,
                height: 30,
                decoration: BoxDecoration(
                  color: colors.raised,
                  borderRadius: BorderRadius.circular(8),
                ),
                alignment: Alignment.center,
                child: MockIcon(icon, size: 18, color: colors.textSecondary),
              ),
              const SizedBox(width: 12),
              Expanded(
                child: Text(
                  title,
                  style: TextStyle(color: colors.textPrimary, fontSize: 14),
                ),
              ),
              const SizedBox(width: 12),
              MockIcon('right', size: 16, color: colors.textMuted),
            ],
          ),
        ),
      ),
    );
  }
}
