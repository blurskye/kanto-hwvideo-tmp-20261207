import 'package:flutter/material.dart';

import '../color_tokens.dart';
import '../grabber_sheet.dart';
import 'phone_confirm_sheet.dart';
import 'phone_preferences.dart';
import 'phone_settings_detail.dart' show phoneFieldDecorationTheme;

/// Safe feedback from an action that kept its form open.
class SettingsFormMessage implements Exception {
  const SettingsFormMessage(this.text);

  final String text;
}

/// Phone settings sheet. A failed save keeps the form and its draft open.
class SettingsFormDialog extends StatefulWidget {
  const SettingsFormDialog({
    super.key,
    required this.title,
    required this.fields,
    required this.controllers,
    this.onSave,
    this.beforeSave,
    this.onFailure,
    this.onRemove,
    this.onRevoke,
    this.removeMessage,
    this.confirmRemove,
    this.locked = false,
    this.subtitle,
    this.saveLabel = 'Save',
    this.failureMessage,
  });

  final String title;
  final String? subtitle;
  final List<Widget> fields;
  final List<TextEditingController> controllers;
  final Future<void> Function()? onSave;

  /// Checks the validated draft before saving. False revalidates the fields.
  final Future<bool> Function()? beforeSave;

  /// Handles a failed action. Return true to block further saves in this sheet.
  final bool Function()? onFailure;
  final Future<void> Function()? onRemove;
  final Future<void> Function()? onRevoke;
  final String? removeMessage;
  final Future<bool> Function()? confirmRemove;
  final bool locked;
  final String saveLabel;
  final String? failureMessage;

  @override
  State<SettingsFormDialog> createState() => _SettingsFormDialogState();
}

class _SettingsFormDialogState extends State<SettingsFormDialog> {
  final _form = GlobalKey<FormState>();
  final _feedback = PhoneSettingsFeedback();
  bool _submitting = false, _unconfirmed = false;
  bool get _busy => _submitting || widget.locked;

  @override
  void dispose() {
    _feedback.clear();
    for (final controller in widget.controllers) {
      controller.dispose();
    }
    super.dispose();
  }

  Future<void> _submit(
    Future<void> Function() action, {
    bool validate = true,
  }) async {
    if (_busy) return;
    final finish = _feedback.begin(context);
    if (validate && !(_form.currentState?.validate() ?? false)) return;
    FocusScope.of(context).unfocus();
    setState(() => _submitting = true);
    try {
      final beforeSave = validate ? widget.beforeSave : null;
      if (beforeSave != null) {
        final ready = await beforeSave();
        if (!mounted) return;
        if (!ready) {
          setState(() => _submitting = false);
          _form.currentState?.validate();
          return;
        }
      }
      await action();
      if (!mounted) return;
      setState(() => _submitting = false);
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted) Navigator.of(context).pop(true);
      });
    } catch (error) {
      if (!mounted) return;
      final onFailure = widget.onFailure;
      final blockSave = onFailure?.call() ?? false;
      setState(() {
        _submitting = false;
        _unconfirmed = blockSave;
      });
      if (onFailure == null) {
        finish(error is SettingsFormMessage
            ? error.text
            : widget.failureMessage ?? PhoneSettingsFeedback.saveFailure);
      }
    }
  }

  Future<void> _retire(bool revoke) async {
    if (_busy) return;
    _feedback.clear();
    final confirmRemove = widget.confirmRemove;
    if (!revoke && confirmRemove != null) {
      if (!await confirmRemove() || !mounted) return;
    } else if (widget.removeMessage != null) {
      final confirmed = await confirmPhoneAction(
        context: context,
        title: revoke ? 'Revoke secret?' : 'Delete secret?',
        message: widget.removeMessage!,
        confirmLabel: revoke ? 'Revoke' : 'Delete',
      );
      if (!confirmed || !mounted) return;
    }
    await _submit(
      revoke ? widget.onRevoke! : widget.onRemove!,
      validate: false,
    );
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final media = MediaQuery.of(context);
    final hasActions =
        widget.onSave != null ||
        widget.onRemove != null ||
        widget.onRevoke != null;
    return PopScope(
      canPop: !_busy,
      child: Padding(
        padding: EdgeInsets.only(bottom: media.viewInsets.bottom),
        child: LayoutBuilder(
          builder: (context, constraints) {
            final maxHeight = constraints.maxHeight * .92;
            // Keep the action pinned unless there is too little room for the
            // title, fields and action to share the available height.
            final short = maxHeight < media.textScaler.scale(220);
            final fields = Padding(
              padding: const EdgeInsets.fromLTRB(16, 0, 16, 10.8),
              child: Form(
                key: _form,
                onChanged: () {
                  if (!_busy) _feedback.clear();
                },
                child: ExcludeFocus(
                  excluding: _busy,
                  child: AbsorbPointer(
                    absorbing: _busy,
                    child: Column(
                      mainAxisSize: MainAxisSize.min,
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      children: [
                        for (
                          var index = 0;
                          index < widget.fields.length;
                          index++
                        ) ...[
                          if (index > 0) const SizedBox(height: 14.4),
                          widget.fields[index],
                        ],
                      ],
                    ),
                  ),
                ),
              ),
            );
            final removeLabel = widget.removeMessage == null
                ? 'Remove'
                : 'Delete';
            final actions = <Widget>[
              if (widget.onRemove != null)
                widget.onSave == null && widget.onRevoke == null
                    ? Expanded(
                        child: PhoneSheetAction(
                          label: removeLabel,
                          danger: true,
                          onPressed: _busy ? null : () => _retire(false),
                        ),
                      )
                    : _SoftDanger(
                        label: removeLabel,
                        onPressed: _busy ? null : () => _retire(false),
                      ),
              if (widget.onRevoke != null)
                widget.onSave == null
                    ? Expanded(
                        child: PhoneSheetAction(
                          label: 'Revoke',
                          danger: true,
                          onPressed: _busy ? null : () => _retire(true),
                        ),
                      )
                    : _SoftDanger(
                        label: 'Revoke',
                        onPressed: _busy ? null : () => _retire(true),
                      ),
              if (widget.onSave != null)
                Expanded(
                  child: PhoneSheetAction(
                    label: _busy ? 'Saving…' : widget.saveLabel,
                    onPressed: _busy || _unconfirmed
                        ? null
                        : () => _submit(widget.onSave!),
                  ),
                ),
            ];
            final content = Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                // `.ps-grabber`; a swipe down or a tap outside cancels.
                SizedBox(
                  height: 25.2,
                  child: Align(
                    alignment: Alignment.topCenter,
                    child: Container(
                      width: 36,
                      height: 3.6,
                      margin: const EdgeInsets.only(top: 7.2),
                      decoration: BoxDecoration(
                        color: colors.textMuted,
                        borderRadius: BorderRadius.circular(999),
                      ),
                    ),
                  ),
                ),
                Padding(
                  padding: const EdgeInsets.fromLTRB(16, 1.8, 16, 9),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Semantics(
                        header: true,
                        child: Text(
                          widget.title,
                          style: TextStyle(
                            color: colors.textPrimary,
                            fontSize: 14.4,
                            fontWeight: FontWeight.w600,
                            height: 1.3,
                          ),
                        ),
                      ),
                      if (widget.subtitle != null) ...[
                        const SizedBox(height: 2.7),
                        Text(
                          widget.subtitle!,
                          style: TextStyle(
                            color: colors.textMuted,
                            fontSize: 12,
                            height: 1.4,
                          ),
                        ),
                      ],
                    ],
                  ),
                ),
                if (short)
                  fields
                else
                  Flexible(child: SingleChildScrollView(child: fields)),
                if (hasActions)
                  Padding(
                    padding: EdgeInsets.fromLTRB(
                      16,
                      7.2,
                      16,
                      10.8 + media.padding.bottom,
                    ),
                    child: Row(spacing: 7.2, children: actions),
                  )
                else
                  SizedBox(height: 10.8 + media.padding.bottom),
              ],
            );
            return ConstrainedBox(
              constraints: BoxConstraints(maxHeight: maxHeight),
              child: Material(
                color: colors.content,
                shape: Border(top: BorderSide(color: colors.border)),
                clipBehavior: Clip.antiAlias,
                child: Theme(
                  data: Theme.of(context).copyWith(
                    inputDecorationTheme: phoneFieldDecorationTheme(colors),
                  ),
                  child: DefaultTextStyle.merge(
                    style: TextStyle(color: colors.textPrimary, fontSize: 13.5),
                    child: short
                        ? SingleChildScrollView(child: content)
                        : content,
                  ),
                ),
              ),
            );
          },
        ),
      ),
    );
  }
}

/// A destructive action beside the sheet's primary one: soft red, 48 high.
class _SoftDanger extends StatelessWidget {
  const _SoftDanger({required this.label, required this.onPressed});

  final String label;
  final VoidCallback? onPressed;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return TextButton(
      onPressed: onPressed,
      style: TextButton.styleFrom(
        minimumSize: const Size(72, 43.2),
        foregroundColor: colors.danger,
        backgroundColor: colors.danger.withValues(alpha: .14),
        shape: RoundedRectangleBorder(
          borderRadius: BorderRadius.circular(12.6),
        ),
        textStyle: const TextStyle(
          fontFamily: 'Phone Sans',
          fontSize: 13.5,
          fontWeight: FontWeight.w600,
        ),
      ),
      child: Text(label),
    );
  }
}
