import 'package:flutter/material.dart';

import '../settings/settings_widgets.dart' show PhoneField;

// Both chat edits and project creation count Unicode scalars, not graphemes.
const nameLengthLimit = 80;
const nameLengthError = 'Use at most $nameLengthLimit characters.';

/// The field owns its controller through the dialog's closing animation.
class NameDialog extends StatefulWidget {
  const NameDialog({
    super.key,
    required this.title,
    required this.action,
    this.initial = '',
  });
  final String title;
  final String action;
  final String initial;

  @override
  State<NameDialog> createState() => _NameDialogState();
}

class _NameDialogState extends State<NameDialog> {
  late final _text = TextEditingController(text: widget.initial);
  @override
  void dispose() {
    _text.dispose();
    super.dispose();
  }

  void _save() {
    final name = _text.text.trim();
    if (name.isNotEmpty && name.runes.length <= nameLengthLimit) {
      Navigator.pop(context, name);
    }
  }

  @override
  Widget build(BuildContext context) => AlertDialog(
    title: Text(widget.title),
    content: PhoneField(
      label: 'Name',
      child: TextField(
        controller: _text,
        autofocus: true,
        onChanged: (_) => setState(() {}),
        decoration: InputDecoration(
          errorText: _text.text.trim().runes.length > nameLengthLimit
              ? nameLengthError
              : null,
        ),
        onSubmitted: (_) => _save(),
      ),
    ),
    actions: [
      TextButton(
        onPressed: () => Navigator.pop(context),
        child: const Text('Cancel'),
      ),
      TextButton(onPressed: _save, child: Text(widget.action)),
    ],
  );
}
