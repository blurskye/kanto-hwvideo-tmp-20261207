import 'package:flutter/material.dart';

import '../color_tokens.dart';
import '../mock_icons.dart';
import 'phone_settings_detail.dart';

/// One copy-only project or secret grant.
class GrantRow extends StatelessWidget {
  const GrantRow({
    super.key,
    required this.title,
    required this.lead,
    this.sub,
    this.mono = false,
    this.onOpen,
    this.openLabel = 'Open',
    this.onRemove,
    this.removeLabel = 'Remove',
  });

  final String title;
  final Widget lead;
  final String? sub;
  final bool mono;
  final VoidCallback? onOpen;
  final String openLabel;
  final VoidCallback? onRemove;
  final String removeLabel;

  @override
  Widget build(BuildContext context) => PhoneSettingsTile(
    referenceStyle: true,
    title: title,
    subtitle: sub,
    monoTitle: mono,
    iconWidget: lead,
    onTap: onOpen,
    trailing: onRemove == null
        ? null
        : _GrantChip(
            label: 'Can use',
            semantics: 'Access to $title: Can use',
            onTap: () async {
              final action = await showModalBottomSheet<VoidCallback>(
                context: context,
                builder: (context) => SafeArea(
                  child: Column(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      ListTile(title: Text(title), leading: lead),
                      if (onOpen != null)
                        ListTile(
                          title: Text(openLabel),
                          onTap: () => Navigator.of(context).pop(onOpen),
                        ),
                      ListTile(
                        title: Text(removeLabel),
                        onTap: () => Navigator.of(context).pop(onRemove),
                      ),
                    ],
                  ),
                ),
              );
              if (context.mounted) action?.call();
            },
          ),
  );
}

class _GrantChip extends StatelessWidget {
  const _GrantChip({
    required this.label,
    required this.semantics,
    required this.onTap,
  });

  final String label;
  final String semantics;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final color = colors.textSecondary;
    return Semantics(
      button: true,
      label: semantics,
      excludeSemantics: true,
      child: InkWell(
        onTap: onTap,
        customBorder: const StadiumBorder(),
        child: ConstrainedBox(
          constraints: const BoxConstraints(minHeight: 44),
          child: Center(
            widthFactor: 1,
            child: Container(
              padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 3),
              decoration: ShapeDecoration(
                color: colors.raised,
                shape: const StadiumBorder(),
              ),
              child: Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  Text(label, style: TextStyle(color: color, fontSize: 13)),
                  const SizedBox(width: 4),
                  MockIcon('chevron', size: 11, color: color),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// The line under every Projects list.
class GrantNote extends StatelessWidget {
  const GrantNote({super.key});

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.fromLTRB(2, 8, 2, 0),
    child: Text(
      'Bots work in their own copies. Projects they make live in their home folder.',
      style: TextStyle(color: KantoColors.of(context).textMuted, fontSize: 12.5),
    ),
  );
}
