import 'package:flutter/material.dart';

import '../bot_avatar.dart';
import '../color_tokens.dart';
import '../icons.dart';
import '../mock_icons.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;

/// Phone chat heading with navigation and tools controls. New chat lives in
/// the drawer.
///
/// A bot's chat shows the bot's face beside the title and opens the bot's page;
/// a group shows its members' faces and opens the list of them.
///
/// A null callback marks a control that is not available yet. It keeps its
/// place and shows muted, as the web shows an unavailable control.
class PhoneTopBar extends StatelessWidget {
  const PhoneTopBar({
    super.key,
    required this.title,
    required this.onMenu,
    required this.onWorkspace,
    this.subtitle,
    this.bots = const [],
    this.onOpenBot,
  });

  final String title;

  /// The line under the title: the project, or where a bot's chat is.
  final String? subtitle;

  /// The bots in the chat: one for a bot's chat, more for a group.
  final List<api.BotInfo> bots;
  final ValueChanged<api.BotInfo>? onOpenBot;
  final VoidCallback? onMenu;
  final VoidCallback? onWorkspace;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final bots = this.bots;
    final Widget heading;
    if (bots.isEmpty) {
      heading = _Title(title: title, subtitle: subtitle, center: true);
    } else {
      final group = bots.length > 1;
      final text = _Title(
        title: title,
        subtitle: group ? bots.map((bot) => bot.name).join(', ') : subtitle,
        center: false,
      );
      heading = Center(
        child: Semantics(
          button: true,
          label: group ? 'Show members' : 'Open ${bots.single.name}',
          excludeSemantics: true,
          child: InkWell(
            onTap: group
                ? () => _showMembers(context)
                : onOpenBot == null
                ? null
                : () => onOpenBot!(bots.single),
            borderRadius: BorderRadius.circular(12),
            highlightColor: colors.hover,
            child: Padding(
              padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 4),
              child: Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  if (group)
                    BotCluster(seeds: bots.map(faceSeed).toList(), size: 26)
                  else
                    BotAvatar(
                      seed: faceSeed(bots.single),
                      picture: bots.single.icon,
                      size: 20,
                    ),
                  const SizedBox(width: 8),
                  Flexible(child: text),
                ],
              ),
            ),
          ),
        ),
      );
    }
    return DecoratedBox(
      decoration: BoxDecoration(
        color: colors.chatCanvas,
        border: Border(bottom: BorderSide(color: colors.border)),
      ),
      child: Padding(
        padding: const EdgeInsets.fromLTRB(10, 4, 10, 4),
        child: Row(
          children: [
            _HeaderButton(
              label: 'Open navigation',
              onPressed: onMenu,
              child: const WebIcon.menu(size: 16),
            ),
            const SizedBox(width: 4),
            Expanded(child: heading),
            const SizedBox(width: 4),
            _HeaderButton(
              label: 'Open workspace',
              onPressed: onWorkspace,
              child: const WebIcon.panel(size: 16),
            ),
          ],
        ),
      ),
    );
  }

  Future<void> _showMembers(BuildContext context) => showPhoneSheet<void>(
    context: context,
    backgroundColor: KantoColors.of(context).panel,
    builder: (sheet) {
      final colors = KantoColors.of(sheet);
      return SafeArea(
        top: false,
        child: SingleChildScrollView(
          padding: const EdgeInsets.fromLTRB(8, 16, 8, 8),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Padding(
                padding: const EdgeInsets.fromLTRB(8, 0, 8, 8),
                child: Text(
                  title,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: Theme.of(sheet).textTheme.titleMedium,
                ),
              ),
              for (final bot in bots)
                ListTile(
                  minTileHeight: 52,
                  contentPadding: const EdgeInsets.symmetric(horizontal: 8),
                  shape: RoundedRectangleBorder(
                    borderRadius: BorderRadius.circular(12),
                  ),
                  leading: BotAvatar(
                    seed: faceSeed(bot),
                    picture: bot.icon,
                    size: 28,
                  ),
                  title: Text(
                    bot.name,
                    style: TextStyle(color: colors.textPrimary, fontSize: 15),
                  ),
                  trailing: MockIcon(
                    'right',
                    size: 16,
                    color: colors.textMuted,
                  ),
                  onTap: onOpenBot == null
                      ? null
                      : () {
                          Navigator.of(sheet).pop();
                          onOpenBot!(bot);
                        },
                ),
            ],
          ),
        ),
      );
    },
  );
}

class _Title extends StatelessWidget {
  const _Title({
    required this.title,
    required this.subtitle,
    required this.center,
  });

  final String title;
  final String? subtitle;
  final bool center;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final align = center ? TextAlign.center : TextAlign.start;
    final subtitle = this.subtitle;
    return Padding(
      padding: EdgeInsets.symmetric(horizontal: center ? 4 : 0),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: center
            ? CrossAxisAlignment.center
            : CrossAxisAlignment.start,
        children: [
          Text(
            title,
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
            textAlign: align,
            style: TextStyle(
              color: colors.textPrimary,
              fontSize: 15,
              height: 20 / 15,
              fontWeight: FontWeight.w600,
            ),
          ),
          if (subtitle != null && subtitle.isNotEmpty)
            Text(
              subtitle,
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              textAlign: align,
              style: TextStyle(
                color: colors.textMuted,
                fontSize: 11,
                height: 14 / 11,
              ),
            ),
        ],
      ),
    );
  }
}

/// A 44px square control with a 14px radius, neutral pressed fill, no ripple.
class _HeaderButton extends StatelessWidget {
  const _HeaderButton({
    required this.label,
    required this.onPressed,
    required this.child,
  });

  final String label;
  final VoidCallback? onPressed;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final color = onPressed == null ? colors.textMuted : colors.textSecondary;
    return Semantics(
      button: true,
      enabled: onPressed != null,
      label: label,
      child: InkWell(
        onTap: onPressed,
        borderRadius: BorderRadius.circular(14),
        highlightColor: colors.hover,
        child: SizedBox.square(
          dimension: 44,
          child: DefaultTextStyle.merge(
            style: TextStyle(color: color),
            child: Center(child: child),
          ),
        ),
      ),
    );
  }
}
