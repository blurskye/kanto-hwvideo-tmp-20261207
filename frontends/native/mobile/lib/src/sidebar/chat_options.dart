import 'package:flutter/material.dart';

import '../bridge.dart';
import '../color_tokens.dart';
import '../grabber_sheet.dart';
import '../phone_banner.dart';
import '../rust/api.dart' as api;
import '../settings/phone_preferences.dart';
import '../settings/settings_widgets.dart' show PhoneField;
import 'name_dialog.dart' show nameLengthError, nameLengthLimit;
import 'sidebar_icons.dart';
import 'sidebar_parts.dart';

/// What a held chat row's sheet chose.
sealed class ChatChoice {
  const ChatChoice();
}

final class RenameChat extends ChatChoice {
  const RenameChat();
}

final class DeleteChat extends ChatChoice {
  const DeleteChat();
}

final class MoveChat extends ChatChoice {
  const MoveChat(this.projectId);
  final int? projectId;
}

/// What a held bot row's sheet chose.
enum BotChoice { edit, delete }

/// The held chat's sheet: Rename, Move and Delete. Move turns the sheet into
/// the list of projects, with Back.
Future<ChatChoice?> showChatSheet(
  BuildContext context, {
  required api.ChatSummary chat,
  required List<api.ProjectGroup> projects,
  required int? projectId,
}) => showGrabberSheet<ChatChoice>(
  context,
  builder: (_) =>
      _ChatSheet(chat: chat, projects: projects, projectId: projectId),
);

/// The held bot's sheet: Edit and Delete.
Future<BotChoice?> showBotSheet(BuildContext context, api.BotInfo bot) =>
    showGrabberSheet<BotChoice>(
      context,
      builder: (sheet) => _SheetBody(
        title: bot.name,
        children: [
          _SheetOption(
            glyph: SidebarGlyph.edit,
            label: 'Edit',
            onTap: () => Navigator.pop(sheet, BotChoice.edit),
          ),
          _SheetOption(
            glyph: SidebarGlyph.trash,
            label: 'Delete',
            danger: true,
            onTap: () => Navigator.pop(sheet, BotChoice.delete),
          ),
        ],
      ),
    );

class _ChatSheet extends StatefulWidget {
  const _ChatSheet({
    required this.chat,
    required this.projects,
    required this.projectId,
  });

  final api.ChatSummary chat;
  final List<api.ProjectGroup> projects;
  final int? projectId;

  @override
  State<_ChatSheet> createState() => _ChatSheetState();
}

class _ChatSheetState extends State<_ChatSheet> {
  bool _moving = false;

  @override
  Widget build(BuildContext context) {
    final title = widget.chat.title;
    if (_moving) {
      return _SheetBody(
        title: 'Move $title',
        children: [
          if (widget.projectId != null)
            _SheetOption(
              glyph: SidebarGlyph.folder,
              label: 'Unassigned',
              onTap: () => Navigator.pop(context, const MoveChat(null)),
            ),
          for (final project in widget.projects)
            _SheetOption(
              glyph: SidebarGlyph.folder,
              label: project.title,
              onTap: project.projectId == widget.projectId
                  ? null
                  : () => Navigator.pop(context, MoveChat(project.projectId)),
            ),
          if (widget.projects.isEmpty && widget.projectId == null)
            Padding(
              padding: const EdgeInsets.symmetric(vertical: 36, horizontal: 18),
              child: Center(
                child: Text(
                  'No projects yet',
                  style: drawerStyle(
                    KantoColors.of(context).textMuted,
                    size: 13.5,
                  ),
                ),
              ),
            ),
          _SheetOption(
            glyph: SidebarGlyph.back,
            label: 'Back',
            onTap: () => setState(() => _moving = false),
          ),
        ],
      );
    }
    return _SheetBody(
      title: title,
      children: [
        _SheetOption(
          glyph: SidebarGlyph.edit,
          label: 'Rename',
          onTap: () => Navigator.pop(context, const RenameChat()),
        ),
        _SheetOption(
          glyph: SidebarGlyph.folder,
          label: 'Move',
          onTap: () => setState(() => _moving = true),
        ),
        _SheetOption(
          glyph: SidebarGlyph.trash,
          label: 'Delete',
          danger: true,
          onTap: () => Navigator.pop(context, const DeleteChat()),
        ),
      ],
    );
  }
}

class _SheetBody extends StatelessWidget {
  const _SheetBody({required this.title, required this.children});

  final String title;
  final List<Widget> children;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return GrabberSheetBody(
      children: [
        Padding(
          padding: const EdgeInsets.symmetric(vertical: 7.2, horizontal: 12.6),
          child: Text(
            title,
            style: drawerStyle(
              colors.textPrimary,
              size: 14.4,
              weight: FontWeight.w600,
            ),
          ),
        ),
        ...children,
      ],
    );
  }
}

class _SheetOption extends StatelessWidget {
  const _SheetOption({
    required this.glyph,
    required this.label,
    required this.onTap,
    this.danger = false,
  });

  final SidebarGlyph glyph;
  final String label;

  /// Null leaves the option shown but not pressable (the chat's own project).
  final VoidCallback? onTap;
  final bool danger;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final ink = danger ? colors.danger : colors.textSecondary;
    return Opacity(
      opacity: onTap == null ? .45 : 1,
      child: DrawerTap(
        onTap: onTap,
        radius: 10.8,
        pressed: colors.selected,
        label: label,
        child: ConstrainedBox(
          constraints: const BoxConstraints(minHeight: 56),
          child: Padding(
            padding: const EdgeInsets.symmetric(vertical: 9, horizontal: 12.6),
            child: Row(
              children: [
                SidebarIcon(glyph, color: ink),
                const SizedBox(width: 12.6),
                Expanded(
                  child: Text(
                    label,
                    style: drawerStyle(
                      ink,
                      size: 12.6,
                      weight: FontWeight.w600,
                    ),
                  ),
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}

/// Returns the title after a rename or move, an empty string after deletion,
/// or null when nothing changed.
Future<String?> applyChatChoice(
  BuildContext context, {
  required ChatChoice choice,
  required KantoBridge bridge,
  required String machineId,
  required api.ChatSummary chat,
  required int? projectId,
}) async {
  switch (choice) {
    case RenameChat():
      return showDialog<String>(
        context: context,
        builder: (_) => _ChatMutationDialog(
          bridge: bridge,
          machineId: machineId,
          chat: chat,
          projectId: projectId,
          rename: true,
        ),
      );
    case MoveChat(projectId: final target):
      final route = ModalRoute.of(context);
      try {
        await bridge.moveChat(machineId, chat.id, target, projectId);
        return chat.title;
      } catch (error) {
        if (context.mounted && (route?.isCurrent ?? true)) {
          const blocked =
              "Chats with attachments can't move to another project.";
          final message = error is StateError ? error.message : error;
          showPhoneBanner(
            context,
            message == blocked ? blocked : "Couldn't move the chat.",
          );
        }
        return null;
      }
    case DeleteChat():
      final route = ModalRoute.of(context);
      final confirm =
          PhonePreferencesScope.maybeOf(context)?.value?.confirmDelete != false;
      final api.ChatEditSnapshot snapshot;
      try {
        snapshot = await bridge.chatEditSnapshot(machineId, chat.id);
      } catch (_) {
        if (context.mounted && (route?.isCurrent ?? true)) {
          showPhoneBanner(context, "Couldn't delete the chat.");
        }
        return null;
      }
      if (!context.mounted || !(route?.isCurrent ?? true)) return null;
      if (!confirm) {
        try {
          if (await bridge.editChat(
            machineId,
            chat.id,
            chat.title,
            projectId,
            null,
            snapshot.lastMessageId,
          )) {
            return '';
          }
          if (context.mounted && (route?.isCurrent ?? true)) {
            showPhoneBanner(
              context,
              'The chat changed or is busy. Choose Delete again.',
            );
          }
        } catch (_) {
          if (context.mounted && (route?.isCurrent ?? true)) {
            showPhoneBanner(context, "Couldn't delete the chat.");
          }
        }
        return null;
      }
      return showDialog<String>(
        context: context,
        builder: (_) => _ChatMutationDialog(
          bridge: bridge,
          machineId: machineId,
          chat: chat,
          projectId: projectId,
          rename: false,
          lastMessageId: snapshot.lastMessageId,
        ),
      );
  }
}

class _ChatMutationDialog extends StatefulWidget {
  const _ChatMutationDialog({
    required this.bridge,
    required this.machineId,
    required this.chat,
    required this.projectId,
    required this.rename,
    this.lastMessageId = 0,
  });

  final KantoBridge bridge;
  final String machineId;
  final api.ChatSummary chat;
  final int? projectId;
  final bool rename;
  final int lastMessageId;

  @override
  State<_ChatMutationDialog> createState() => _ChatMutationDialogState();
}

class _ChatMutationDialogState extends State<_ChatMutationDialog> {
  late String _title = widget.chat.title;
  late String _expectedTitle = widget.chat.title;
  late int? _expectedProject = widget.projectId;
  late int _lastMessageId = widget.lastMessageId;
  bool _busy = false;
  bool _loading = false;
  bool _needsRefresh = false;
  String? _conflict;

  Future<void> _refresh() async {
    final route = ModalRoute.of(context);
    setState(() => _loading = true);
    try {
      final snapshot = await widget.bridge.chatEditSnapshot(
        widget.machineId,
        widget.chat.id,
      );
      if (!mounted || route?.isActive != true) return;
      final project = snapshot.projectTitle ?? 'Unassigned';
      setState(() {
        _expectedTitle = snapshot.title;
        _expectedProject = snapshot.projectId;
        _lastMessageId = snapshot.lastMessageId;
        _needsRefresh = false;
        _conflict = widget.rename
            ? 'Current name: ${snapshot.title}\nProject: $project'
            : 'Project: $project';
      });
    } catch (_) {
      if (mounted && route?.isActive == true) {
        showPhoneBanner(context, "Couldn't reload the chat.");
      }
    } finally {
      if (mounted && route?.isActive == true) {
        setState(() => _loading = false);
      }
    }
  }

  Future<void> _save() async {
    if (_busy || _loading) return;
    if (_needsRefresh) {
      await _refresh();
      return;
    }
    final title = _title.trim();
    if (widget.rename &&
        (title.isEmpty || title.runes.length > nameLengthLimit)) {
      return;
    }
    setState(() => _busy = true);
    try {
      final saved = await widget.bridge.editChat(
        widget.machineId,
        widget.chat.id,
        _expectedTitle,
        _expectedProject,
        widget.rename ? title : null,
        widget.rename ? 0 : _lastMessageId,
      );
      if (!mounted || ModalRoute.of(context)?.isCurrent != true) return;
      if (saved) {
        Navigator.pop(context, widget.rename ? title : '');
        return;
      }
      setState(() {
        _needsRefresh = true;
        _conflict = widget.rename
            ? 'The chat changed.'
            : 'The chat changed or is busy. Reload before deleting.';
      });
    } catch (_) {
      if (mounted && ModalRoute.of(context)?.isCurrent == true) {
        showPhoneBanner(
          context,
          widget.rename
              ? "Couldn't rename the chat."
              : "Couldn't delete the chat.",
        );
      }
    } finally {
      if (mounted) setState(() => _busy = false);
    }
    if (mounted && widget.rename && _needsRefresh) await _refresh();
  }

  @override
  Widget build(BuildContext context) => PopScope(
    canPop: !_busy,
    child: AlertDialog(
      scrollable: true,
      title: Text(widget.rename ? 'Rename chat' : 'Delete $_expectedTitle?'),
      content: widget.rename
          ? Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                if (_conflict case final message?) Text(message),
                PhoneField(
                  label: 'Name',
                  child: TextFormField(
                    initialValue: _title,
                    autofocus: true,
                    readOnly: _busy,
                    decoration: InputDecoration(
                      errorText: _title.trim().runes.length > nameLengthLimit
                          ? nameLengthError
                          : null,
                    ),
                    onChanged: (value) {
                      setState(() => _title = value);
                    },
                    onFieldSubmitted: (_) => _save(),
                  ),
                ),
              ],
            )
          : Text(
              [
                ?_conflict,
                if (!_needsRefresh)
                  'This chat and its messages will be permanently deleted.',
              ].join('\n'),
            ),
      actions: [
        TextButton(
          onPressed: _busy ? null : () => Navigator.pop(context),
          child: const Text('Cancel'),
        ),
        TextButton(
          onPressed: _busy || _loading ? null : _save,
          child: Text(
            _loading
                ? 'Reloading…'
                : _needsRefresh
                ? 'Reload'
                : widget.rename
                ? 'Save'
                : 'Delete',
          ),
        ),
      ],
    ),
  );
}
