import 'package:flutter/material.dart';

import '../color_tokens.dart';
import '../mock_icons.dart';

/// HTML details has no height/rotation transition in the web settings styles.
class SettingsDisclosure extends StatefulWidget {
  const SettingsDisclosure({
    super.key,
    required this.title,
    required this.children,
    this.indent = 8,
  });
  final String title;
  final List<Widget> children;
  final double indent;
  @override
  State<SettingsDisclosure> createState() => _SettingsDisclosureState();
}

class _SettingsDisclosureState extends State<SettingsDisclosure> {
  bool _open = false;
  @override
  Widget build(BuildContext context) => Column(
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      Semantics(
        button: true,
        expanded: _open,
        child: InkWell(
          onTap: () => setState(() => _open = !_open),
          child: Padding(
            padding: EdgeInsets.fromLTRB(widget.indent, 10, 8, 10),
            child: Row(
              children: [
                MockIcon(
                  _open ? 'chevron' : 'right',
                  size: 14,
                  color: KantoColors.of(context).textMuted,
                ),
                const SizedBox(width: 4),
                Flexible(
                  child: Text(
                    widget.title,
                    style: TextStyle(
                      fontSize: 12,
                      height: 1.5,
                      color: KantoColors.of(context).textMuted,
                    ),
                  ),
                ),
              ],
            ),
          ),
        ),
      ),
      if (_open) ...widget.children,
    ],
  );
}
