import 'package:flutter/material.dart';

import '../bridge.dart';
import '../mock_icons.dart';
import '../rust/api.dart' as api;
import 'extension_install_dialog.dart';
import 'focus_settings_dialog.dart' show focusSettingsBackground;
import 'phone_confirm_sheet.dart';
import 'phone_preferences.dart';
import 'phone_settings_detail.dart';
import 'settings_form_dialog.dart';
import 'settings_widgets.dart';

/// Installed extensions and MCP servers on the selected machine.
class ExtensionsMcpPage extends StatefulWidget {
  const ExtensionsMcpPage({
    super.key,
    required this.bridge,
    required this.machineId,
  });

  final KantoBridge bridge;
  final String? machineId;

  @override
  State<ExtensionsMcpPage> createState() => _ExtensionsMcpPageState();
}

class _ExtensionsMcpPageState extends State<ExtensionsMcpPage> {
  late String? _machineId = widget.machineId;
  final _extensions = SettingsRead<api.PhoneExtensionPage>();
  final _servers = SettingsRead<api.PhoneMcpPage>();

  @override
  void initState() {
    super.initState();
    _reload();
  }

  @override
  void didUpdateWidget(ExtensionsMcpPage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.bridge != widget.bridge ||
        oldWidget.machineId != widget.machineId) {
      _select(widget.machineId);
    }
  }

  @override
  void dispose() {
    _extensions.cancel();
    _servers.cancel();
    super.dispose();
  }

  void _select(String? machineId) {
    _extensions.cancel(clear: true);
    _servers.cancel(clear: true);
    setState(() => _machineId = machineId);
    _reload();
  }

  Future<void> _reload() async {
    final machineId = _machineId;
    if (machineId == null) return;
    final bridge = widget.bridge;
    await Future.wait([
      _extensions.load(
        () => bridge.extensionsList(machineId),
        () => setState(() {}),
      ),
      _servers.load(
        () => bridge.mcpList(machineId),
        () => setState(() {}),
      ),
    ]);
  }

  Future<void> _add(
    Future<bool?> Function(BuildContext, KantoBridge, String) show,
  ) async {
    final id = _machineId!;
    final bridge = widget.bridge;
    if (await show(context, bridge, id) == true &&
        mounted &&
        id == _machineId &&
        bridge == widget.bridge) {
      await _reload();
    }
  }

  void _moreExtensions(api.PhoneExtensionPage page) {
    final bridge = widget.bridge;
    final machine = _machineId!;
    _extensions.load(() async {
      final next = await bridge.extensionsList(machine, after: page.nextAfter);
      return api.PhoneExtensionPage(
        items: [...page.items, ...next.items],
        nextAfter: next.nextAfter,
      );
    }, () => setState(() {}));
  }

  void _moreServers(api.PhoneMcpPage page) {
    final bridge = widget.bridge;
    final machine = _machineId!;
    _servers.load(() async {
      final next = await bridge.mcpList(machine, after: page.nextAfter);
      return api.PhoneMcpPage(
        items: [...page.items, ...next.items],
        nextAfter: next.nextAfter,
      );
    }, () => setState(() {}));
  }

  Future<bool> _confirmRemoval(BuildContext context, String name) =>
      confirmPhoneAction(
        context: context,
        title: 'Remove $name?',
        message: 'It is removed from this machine.',
        confirmLabel: 'Remove',
      );

  Future<void> _extension(api.PhoneExtensionView extension) => _add(
    (context, bridge, machine) {
      var enabled = extension.enabled;
      var instructions = extension.instructionsGranted;
      final tools = extension.grantedTools.toSet();
      return showModalBottomSheet<bool>(
        context: context,
        isScrollControlled: true,
        useSafeArea: true,
        isDismissible: false,
        enableDrag: false,
        builder: (_) => StatefulBuilder(
          builder: (sheet, update) => SettingsFormDialog(
            title: extension.name,
            subtitle: '${extension.kind} · Version ${extension.version}',
            controllers: const [],
            fields: [
              SettingsSwitchRow(
                title: 'On',
                icon: 'puzzle',
                value: enabled,
                onChanged: (value) => update(() => enabled = value),
              ),
              if (extension.kind == 'Instructions')
                SettingsSwitchRow(
                  title: 'Allow instructions',
                  icon: 'file',
                  value: instructions,
                  onChanged: (value) => update(() => instructions = value),
                ),
              for (final tool in extension.availableTools)
                SettingsSwitchRow(
                  title: tool,
                  icon: 'wrench',
                  value: tools.contains(tool),
                  onChanged: (value) => update(() {
                    if (value) {
                      tools.add(tool);
                    } else {
                      tools.remove(tool);
                    }
                  }),
                ),
            ],
            onSave: () async {
              await bridge.configureExtension(
                machine,
                extension.reference,
                enabled: enabled,
                grantedTools: tools.toList(),
                instructionsGranted: instructions,
              );
            },
            onRemove: () async {
              await bridge.uninstallExtension(machine, extension.reference);
            },
            confirmRemove: () => _confirmRemoval(sheet, extension.name),
          ),
        ),
      );
    },
  );

  Future<api.PhoneMcpServer?> _currentServer(
    KantoBridge bridge,
    String machine,
    String id,
  ) async {
    String? after;
    do {
      final page = await bridge.mcpList(machine, after: after);
      for (final server in page.items) {
        if (server.reference.id == id) return server;
      }
      after = page.nextAfter;
    } while (after != null);
    return null;
  }

  Future<void> _server(api.PhoneMcpServer initial) => _add(
    (context, bridge, machine) async {
      var server = initial;
      var enabled = server.enabled;
      final tools = server.grantedTools.toSet();
      var discovering = false;
      var discoveryAttempted = false;
      var discoveryUnconfirmed = false;
      var refreshNeeded = false;
      var refreshAttempted = false;
      var removed = false;
      final feedback = PhoneSettingsFeedback();
      final removedOrSaved = await showModalBottomSheet<bool>(
        context: context,
        isScrollControlled: true,
        useSafeArea: true,
        isDismissible: false,
        enableDrag: false,
        builder: (_) => StatefulBuilder(
          builder: (sheet, update) => PopScope(
            canPop: !discovering,
            child: SettingsFormDialog(
              title: server.name,
              subtitle: server.discovery,
              controllers: const [],
              fields: [
                SettingsSwitchRow(
                  title: 'On',
                  icon: 'plug',
                  value: enabled,
                  onChanged: discovering
                      ? null
                      : (value) => update(() => enabled = value),
                ),
                if (!server.enabled)
                  const SettingsNote('Turn it on and save before finding tools.'),
                Align(
                  alignment: Alignment.centerLeft,
                  child: PhoneRowButton(
                    onPressed: discovering ||
                            refreshNeeded ||
                            removed ||
                            discoveryUnconfirmed ||
                            !server.enabled ||
                            server.discovery == 'Checking'
                        ? null
                        : () async {
                            final finish = feedback.begin(sheet);
                            update(() => discovering = true);
                            try {
                              final operation = await bridge.newProviderOperationId();
                              discoveryAttempted = true;
                              final next = await bridge.discoverMcpTools(
                                machine,
                                server.reference,
                                operation,
                              );
                              if (!sheet.mounted) return;
                              update(() {
                                if (next.reference.revision !=
                                    server.reference.revision) {
                                  tools
                                    ..clear()
                                    ..addAll(next.grantedTools);
                                }
                                server = next;
                              });
                            } catch (_) {
                              if (sheet.mounted) {
                                update(() {
                                  discoveryUnconfirmed = discoveryAttempted;
                                });
                                finish("Couldn't confirm tool discovery.");
                              }
                            } finally {
                              if (sheet.mounted) update(() => discovering = false);
                            }
                          },
                    label: discovering ? 'Finding tools…' : 'Find tools',
                  ),
                ),
                for (final tool in server.tools)
                  SettingsSwitchRow(
                    title: tool.name,
                    icon: 'wrench',
                    value: tools.contains(tool.name),
                    onChanged: discovering
                        ? null
                        : (value) => update(() {
                            if (value) {
                              tools.add(tool.name);
                            } else {
                              tools.remove(tool.name);
                            }
                          }),
                  ),
              ],
              locked: discovering,
              onSave: removed
                  ? null
                  : () async {
                      if (!refreshNeeded) {
                        try {
                          await bridge.configureMcpServer(
                            machine,
                            server.reference,
                            enabled: enabled,
                            grantedTools: tools.toList(),
                          );
                          return;
                        } on SettingsSaveRefusal catch (error) {
                          if (error != SettingsSaveRefusal.mcpConflict) rethrow;
                          if (!sheet.mounted) return;
                          update(() => refreshNeeded = true);
                        }
                      }
                      refreshAttempted = true;
                      final api.PhoneMcpServer? latest;
                      try {
                        latest = await _currentServer(
                          bridge,
                          machine,
                          server.reference.id,
                        );
                      } catch (_) {
                        throw const SettingsFormMessage(
                          "Couldn't check the server. Save again to retry.",
                        );
                      }
                      if (!sheet.mounted) return;
                      update(() {
                        refreshNeeded = false;
                        removed = latest == null;
                        if (latest != null) {
                          if (latest.reference.revision !=
                              server.reference.revision) {
                            tools
                              ..clear()
                              ..addAll(latest.grantedTools);
                          }
                          server = latest;
                        }
                      });
                      throw SettingsFormMessage(
                        removed
                            ? 'This server was removed.'
                            : 'Server changed. Review and save again.',
                      );
                    },
              onRemove: removed || refreshNeeded
                  ? null
                  : () => bridge.removeMcpServer(machine, server.reference),
              confirmRemove: () => _confirmRemoval(sheet, server.name),
            ),
          ),
        ),
      );
      feedback.clear();
      return removedOrSaved == true || discoveryAttempted || refreshAttempted;
    },
  );

  @override
  Widget build(BuildContext context) {
    final extensions = _extensions.value;
    final servers = _servers.value;
    return PhoneSettingsDetail(
      surfaceColor: focusSettingsBackground(context),
      title: 'Extensions & MCP',
      onRefresh: _reload,
      machinePicker: PhoneSettingsMachinePicker(
        bridge: widget.bridge,
        value: _machineId,
        referenceStyle: true,
        onChanged: _select,
      ),
      children: [
        if (_machineId == null)
          const SettingsNote('No machine is chosen.')
        else ...[
          if (extensions != null)
            PhoneSettingsSection(
              title: 'Extensions',
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  PhoneSettingsCard(
                    iconRows: true,
                    children: [
                      if (extensions.items.isEmpty)
                        const PhoneEmptyLine('No extensions yet'),
                      for (final extension in extensions.items)
                        PhoneSettingsTile(
                          title: extension.name,
                          iconWidget: const MockIcon('puzzle', size: 14.4),
                          onTap: () => _extension(extension),
                          subtitle: [
                            extension.kind == 'Instructions'
                                ? 'Instructions'
                                : '${extension.grantedTools.length} of '
                                      '${extension.availableTools.length} '
                                      'tools on',
                            'Version ${extension.version}',
                          ].join(' · '),
                          trailing: extension.enabled
                              ? null
                              : const PhoneChip('Off'),
                          chevron: true,
                        ),
                      PhoneAddRow(
                        label: 'Add extension',
                        onTap: () => _add(addExtension),
                      ),
                    ],
                  ),
                  if (extensions.nextAfter != null)
                    Padding(
                      padding: const EdgeInsets.only(top: 7.2),
                      child: PhoneRowButton(
                        label: 'Show more',
                        onPressed: () => _moreExtensions(extensions),
                      ),
                    ),
                ],
              ),
            ),
          if (servers != null)
            PhoneSettingsSection(
              title: 'MCP servers',
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  PhoneSettingsCard(
                    iconRows: true,
                    children: [
                      if (servers.items.isEmpty)
                        const PhoneEmptyLine('No servers yet'),
                      for (final server in servers.items)
                        PhoneSettingsTile(
                          title: server.name,
                          iconWidget: const MockIcon('plug', size: 14.4),
                          onTap: () => _server(server),
                          subtitle: server.tools.isEmpty
                              ? 'Not checked yet'
                              : '${server.grantedTools.length} of '
                                    '${server.tools.length} tools on',
                          trailing: server.enabled
                              ? null
                              : const PhoneChip('Off'),
                          chevron: true,
                        ),
                      PhoneAddRow(
                        label: 'Add server',
                        onTap: () => _add(addMcpServer),
                      ),
                    ],
                  ),
                  if (servers.nextAfter != null)
                    Padding(
                      padding: const EdgeInsets.only(top: 7.2),
                      child: PhoneRowButton(
                        label: 'Show more',
                        onPressed: () => _moreServers(servers),
                      ),
                    ),
                ],
              ),
            ),
        ],
      ],
    );
  }
}
