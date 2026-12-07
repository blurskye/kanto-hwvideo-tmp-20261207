import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../bridge.dart';
import '../color_tokens.dart';
import '../phone_banner.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import 'pairing_illustration.dart';
import 'scan_screen.dart';
import 'ticket_input.dart';

/// Pairs this phone with a machine using a pasted or scanned ticket.
class PairingScreen extends StatefulWidget {
  const PairingScreen({
    super.key,
    required this.bridge,
    required this.onPaired,
  });

  final KantoBridge bridge;
  final ValueChanged<api.MachineSummary> onPaired;

  @override
  State<PairingScreen> createState() => _PairingScreenState();
}

class _PairingScreenState extends State<PairingScreen> {
  final TextEditingController _ticket = TextEditingController();
  bool _busy = false;
  Future<ClipboardData?>? _pendingPaste;
  String? _problem;

  @override
  void dispose() {
    _ticket.dispose();
    super.dispose();
  }

  bool get _canPair => !_busy && _ticket.text.trim().isNotEmpty;

  Future<void> _paste() async {
    final route = ModalRoute.of(context);
    if (_busy || route?.isCurrent != true) return;
    final pending = _pendingPaste = Clipboard.getData(Clipboard.kTextPlain);
    ClipboardData? data;
    String? problem;
    try {
      data = await pending;
    } on PlatformException {
      problem = "Couldn't read the clipboard.";
    } on MissingPluginException {
      problem = "Couldn't read the clipboard.";
    }
    if (!mounted || route?.isCurrent != true || _pendingPaste != pending) {
      return;
    }
    _pendingPaste = null;
    final raw = data?.text;
    if (raw != null && !ticketFits(raw)) {
      setState(() => _problem = 'The ticket is too long.');
      return;
    }
    if (problem != null) {
      showPhoneBanner(context, problem);
      return;
    }
    final text = raw?.trim();
    if (text == null || text.isEmpty) return;
    setState(() {
      _ticket.text = text;
      _problem = null;
    });
  }

  Future<void> _scan() async {
    final route = ModalRoute.of(context);
    if (_busy || route?.isCurrent != true) return;
    _pendingPaste = null;
    final code = await Navigator.of(context).push<String>(
      MaterialPageRoute<String>(
        builder: (_) =>
            ScanScreen(isPairingTicket: widget.bridge.isPairingTicket),
      ),
    );
    if (code == null || !mounted || route?.isCurrent != true) return;
    setState(() {
      _ticket.text = code;
      _problem = null;
    });
  }

  Future<void> _pair() async {
    final route = ModalRoute.of(context);
    if (!_canPair || route?.isCurrent != true) return;
    _pendingPaste = null;
    final ticket = _ticket.text.trim();
    final bridge = widget.bridge;
    setState(() {
      _busy = true;
      _problem = null;
    });
    api.MachineSummary? machine;
    String? problem;
    try {
      machine = await bridge.pairMachine(ticket);
      if (machine == null) {
        problem = 'Set up the owner on another device first.';
      }
    } catch (_) {
      problem = "Couldn't reach the machine.";
    }
    if (!mounted) return;
    setState(() => _busy = false);
    if (problem != null) showPhoneBanner(context, problem);
    if (machine != null && route?.isCurrent == true) widget.onPaired(machine);
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final accent = colors.link == KantoColors.dark.link
        ? const Color(0xff2377e8)
        : colors.link;
    final transition = phoneMotionDuration(context, 120);
    final buttonText = Theme.of(
      context,
    ).textTheme.labelLarge?.copyWith(fontWeight: FontWeight.w600);
    final labelStyle = TextStyle(
      color: colors.textPrimary,
      fontSize: 14,
      height: 20 / 14,
      fontWeight: FontWeight.w500,
    );
    final corners = RoundedRectangleBorder(
      borderRadius: BorderRadius.circular(9),
    );
    return Scaffold(
      backgroundColor: colors.workspaceCanvas,
      body: SafeArea(
        child: LayoutBuilder(
          builder: (context, viewport) => Center(
            child: ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 460),
              child: SingleChildScrollView(
                padding: const EdgeInsets.fromLTRB(24, 24, 24, 48),
                child: ConstrainedBox(
                  constraints: BoxConstraints(
                    minHeight: (viewport.maxHeight - 72)
                        .clamp(0.0, double.infinity)
                        .toDouble(),
                  ),
                  child: Column(
                    mainAxisAlignment: MainAxisAlignment.center,
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      Row(
                        children: [
                          KantoMark(color: accent),
                          const SizedBox(width: 8),
                          Text(
                            'Kanto',
                            style: labelStyle.copyWith(
                              fontSize: 15,
                              fontWeight: FontWeight.w600,
                            ),
                          ),
                        ],
                      ),
                      const SizedBox(height: 32),
                      PairingIllustration(
                        line: colors.textSecondary,
                        accent: accent,
                      ),
                      const SizedBox(height: 32),
                      Text(
                        'Pair this phone',
                        style: labelStyle.copyWith(fontSize: 24, height: 1.25),
                      ),
                      const SizedBox(height: 24),
                      FilledButton.icon(
                        onPressed: _busy ? null : _scan,
                        style: FilledButton.styleFrom(
                          shape: corners,
                          minimumSize: const Size(0, 50),
                          backgroundColor: accent,
                          foregroundColor: Colors.white,
                          animationDuration: transition,
                          textStyle: buttonText?.copyWith(fontSize: 16),
                        ),
                        icon: const PairingScanIcon(),
                        label: const Text('Scan QR code'),
                      ),
                      const SizedBox(height: 24),
                      Stack(
                        alignment: Alignment.center,
                        children: [
                          SizedBox(
                            width: double.infinity,
                            child: Divider(color: colors.border),
                          ),
                          ColoredBox(
                            color: colors.workspaceCanvas,
                            child: Padding(
                              padding: const EdgeInsets.symmetric(
                                horizontal: 16,
                              ),
                              child: Text(
                                'or paste a ticket',
                                textAlign: TextAlign.center,
                                style: labelStyle.copyWith(
                                  color: colors.textMuted,
                                  fontWeight: FontWeight.w400,
                                ),
                              ),
                            ),
                          ),
                        ],
                      ),
                      const SizedBox(height: 24),
                      Text('Pairing ticket', style: labelStyle),
                      const SizedBox(height: 6),
                      _TicketField(
                        key: const ValueKey('ticket-field'),
                        controller: _ticket,
                        enabled: !_busy,
                        onPaste: _paste,
                        onChanged: () {
                          _pendingPaste = null;
                          setState(() => _problem = null);
                        },
                      ),
                      const SizedBox(height: 16),
                      TextButton(
                        key: const ValueKey('pair-button'),
                        onPressed: _canPair ? _pair : null,
                        style: TextButton.styleFrom(
                          shape: corners,
                          side: BorderSide(color: colors.border),
                          minimumSize: const Size(0, 46),
                          backgroundColor: colors.raised,
                          foregroundColor: colors.textPrimary,
                          disabledBackgroundColor: colors.raised,
                          disabledForegroundColor: colors.textMuted,
                          animationDuration: transition,
                          textStyle: buttonText?.copyWith(fontSize: 15),
                        ),
                        child: const Text('Pair'),
                      ),
                      if (_problem != null) ...[
                        const SizedBox(height: 12),
                        Text(
                          _problem!,
                          style: TextStyle(
                            color: colors.danger,
                            fontSize: 13,
                            height: 18 / 13,
                          ),
                        ),
                      ],
                      const SizedBox(height: 36),
                      const _PairingStep(
                        number: 1,
                        text:
                            'On your computer:\nSettings › Paired devices › Add device',
                      ),
                      const SizedBox(height: 16),
                      const _PairingStep(number: 2, text: 'Scan the code'),
                    ],
                  ),
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
}

class _TicketField extends StatelessWidget {
  const _TicketField({
    super.key,
    required this.controller,
    required this.enabled,
    required this.onPaste,
    required this.onChanged,
  });

  final TextEditingController controller;
  final bool enabled;
  final VoidCallback onPaste;
  final VoidCallback onChanged;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final border = OutlineInputBorder(
      borderRadius: BorderRadius.circular(9),
      borderSide: BorderSide(color: colors.border),
    );
    return TextField(
      controller: controller,
      enabled: enabled,
      obscureText: true,
      autocorrect: false,
      enableSuggestions: false,
      enableIMEPersonalizedLearning: false,
      inputFormatters: [
        TextInputFormatter.withFunction(
          (oldValue, newValue) =>
              ticketFits(newValue.text) ? newValue : oldValue,
        ),
      ],
      onChanged: (_) => onChanged(),
      style: TextStyle(color: colors.textPrimary, fontSize: 15),
      decoration: InputDecoration(
        hintText: 'Paste ticket',
        hintStyle: TextStyle(color: colors.textMuted, fontSize: 15),
        filled: true,
        fillColor: colors.content,
        isDense: true,
        contentPadding: const EdgeInsets.symmetric(
          horizontal: 14,
          vertical: 10,
        ),
        border: border,
        enabledBorder: border,
        disabledBorder: border,
        focusedBorder: border.copyWith(
          borderSide: BorderSide(color: colors.textSecondary),
        ),
        suffixIconConstraints: const BoxConstraints(minHeight: 46),
        suffixIcon: TextButton(
          onPressed: enabled ? onPaste : null,
          style: TextButton.styleFrom(
            minimumSize: const Size(44, 44),
            foregroundColor: colors.textMuted,
            animationDuration: phoneMotionDuration(context, 120),
          ),
          child: const Text('Paste'),
        ),
      ),
    );
  }
}

class _PairingStep extends StatelessWidget {
  const _PairingStep({required this.number, required this.text});

  final int number;
  final String text;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return MergeSemantics(
      child: Row(
        children: [
          Container(
            constraints: const BoxConstraints(minHeight: 23, minWidth: 23),
            alignment: Alignment.center,
            padding: const EdgeInsets.all(2),
            decoration: BoxDecoration(
              shape: BoxShape.circle,
              border: Border.all(color: colors.textMuted, width: 1.5),
            ),
            child: Text(
              '$number',
              style: TextStyle(color: colors.textSecondary, fontSize: 12),
            ),
          ),
          const SizedBox(width: 12),
          Expanded(
            child: Text(
              text,
              style: TextStyle(
                color: colors.textSecondary,
                fontSize: 13,
                height: 1.25,
              ),
            ),
          ),
        ],
      ),
    );
  }
}
