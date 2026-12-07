import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:url_launcher/url_launcher.dart';

import '../bridge.dart';
import '../color_tokens.dart';
import '../composer/choice_page.dart';
import '../composer/model_choice_sheet.dart';
import '../mock_icons.dart';
import '../phone_banner.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import 'phone_settings_detail.dart';
import 'secret_detail_page.dart' show SecretInput;
import 'settings_widgets.dart';

/// What a chat service needs from you, in the words its own setup pages use.
typedef _Service = ({
  String label,
  String link,
  String linkLabel,
  List<String> steps,
  List<({String key, String label, String placeholder})> fields,
  bool allMessages,
});

const _services = <String, _Service>{
  'telegram': (
    label: 'Telegram',
    link: 'https://t.me/BotFather',
    linkLabel: 'Open BotFather',
    steps: [
      'Open BotFather',
      'Send /newbot and pick a name',
      'Copy the token it gives you',
    ],
    fields: [
      (key: 'bot_token', label: 'Bot token', placeholder: '123456789:AA…'),
    ],
    allMessages: true,
  ),
  'discord': (
    label: 'Discord',
    link: 'https://discord.com/developers/applications',
    linkLabel: 'Open Discord developers',
    steps: [
      'Create an application',
      'Under Bot, reset and copy the token',
      'Invite the bot to your server',
    ],
    fields: [
      (key: 'bot_token', label: 'Bot token', placeholder: 'MTA…'),
    ],
    allMessages: false,
  ),
  'slack': (
    label: 'Slack',
    link: 'https://api.slack.com/apps',
    linkLabel: 'Open Slack apps',
    steps: [
      'Create an app',
      'Turn on Socket Mode and copy the app token',
      'Install it and copy the bot token',
    ],
    fields: [
      (key: 'app_token', label: 'App token', placeholder: 'xapp-…'),
      (key: 'bot_token', label: 'Bot token', placeholder: 'xoxb-…'),
    ],
    allMessages: true,
  ),
};

/// Connect a chat service in three steps: its token, which bot answers and
/// how, then pairing your chats with a code. Pops true once it is saved.
Future<bool?> setupConnector(
  BuildContext context,
  KantoBridge bridge,
  String machineId,
  String service,
) async {
  final bots = await bridge.listBots(machineId);
  if (!context.mounted) return null;
  return showPhoneSheet<bool>(
    context: context,
    backgroundColor: KantoColors.of(context).panel,
    builder: (_) => _ConnectorSetup(
      bridge: bridge,
      machineId: machineId,
      service: service,
      bots: bots,
    ),
  );
}

typedef _Paired = ({String sender, api.PhoneConnectorDestination chat});

class _ConnectorSetup extends StatefulWidget {
  const _ConnectorSetup({
    required this.bridge,
    required this.machineId,
    required this.service,
    required this.bots,
  });

  final KantoBridge bridge;
  final String machineId;
  final String service;
  final List<api.BotInfo> bots;

  @override
  State<_ConnectorSetup> createState() => _ConnectorSetupState();
}

class _ConnectorSetupState extends State<_ConnectorSetup> {
  late final _Service _spec =
      _services[widget.service] ?? _services['telegram']!;
  late final _values = {
    for (final field in _spec.fields) field.key: TextEditingController(),
  };
  final _manual = TextEditingController();
  var _step = 1;
  bool _busy = false;
  api.PhoneConnectorDetail? _saved;
  String _handle = '';
  late String _bot = widget.bots.firstOrNull?.id ?? '';
  var _reply = 'mention_or_direct';
  api.ConnectorPairCodeView? _code;
  Timer? _poll;
  bool _byHand = false;
  final _paired = <_Paired>[];

  /// Chats you removed stay out when the code is seen again.
  final _dismissed = <String>{};
  bool _finished = false;

  @override
  void dispose() {
    _poll?.cancel();
    for (final value in _values.values) {
      value.dispose();
    }
    _manual.dispose();
    // A connection left before Finish is removed, so nothing half-set stays.
    final saved = _saved;
    if (saved != null && !_finished) {
      unawaited(
        widget.bridge
            .removeConnector(widget.machineId, saved.id, saved.revision)
            .catchError((_) {}),
      );
    }
    super.dispose();
  }

  String get _botName =>
      widget.bots.where((bot) => bot.id == _bot).firstOrNull?.name ?? _bot;

  bool get _missing =>
      _values.values.any((value) => value.text.trim().isEmpty);

  /// The connection as saved so far, with [access] in place.
  Future<api.PhoneConnectorDetail> _save({
    List<_Paired> paired = const [],
    bool withCredentials = false,
  }) {
    final saved = _saved;
    return widget.bridge.saveConnector(
      widget.machineId,
      jsonEncode({
        'operation_id': 'connector-${DateTime.now().microsecondsSinceEpoch}',
        'id': saved?.id,
        'expected_revision': saved?.revision,
        'draft': {
          'service': widget.service,
          'label': '$_botName on ${_spec.label}',
          'bot_id': _bot,
          'access': {
            'sender_ids': {for (final row in paired) row.sender}.toList(),
            'destinations': [
              for (final row in paired)
                {
                  'source_id': row.chat.sourceId,
                  'conversation_id': row.chat.conversationId,
                  'thread_id': row.chat.threadId,
                  'direct': row.chat.direct,
                },
            ],
            'actions': paired.isEmpty ? [] : ['receive_text', 'send_text'],
            'response_mode': _reply,
          },
        },
        'replacement': withCredentials
            ? {
                'bot_token': _values['bot_token']!.text.trim(),
                'app_token': _values['app_token']?.text.trim(),
              }
            : null,
      }),
    );
  }

  /// Step 1: save the token with no access yet and check it.
  Future<void> _check() async {
    if (_busy || _missing || _bot.isEmpty) return;
    setState(() => _busy = true);
    try {
      final saved = await _save(withCredentials: true);
      _saved = saved;
      final handle = await widget.bridge.checkConnectorCredentials(
        widget.machineId,
        jsonEncode({'id': saved.id, 'expected_revision': saved.revision}),
      );
      if (!mounted) return;
      setState(() {
        _busy = false;
        _handle = handle;
        _step = 2;
      });
    } catch (_) {
      if (!mounted) return;
      setState(() => _busy = false);
      showPhoneBanner(context, "Couldn't check the token.");
    }
  }

  /// Step 2: save who answers and how, make it the bot's connection, then
  /// ask for a pair code.
  Future<void> _startPairing() async {
    if (_busy || _bot.isEmpty) return;
    setState(() => _busy = true);
    try {
      var saved = await _save();
      _saved = saved;
      final previous = saved.activeConnectionId;
      if (previous != null && previous != saved.id) {
        await widget.bridge.activateConnector(
          widget.machineId,
          jsonEncode({
            'bot_id': saved.botId,
            'expected_binding_revision': saved.bindingRevision,
            'expected_connection_id': previous,
            'connection_id': saved.id,
            'expected_connection_revision': saved.revision,
          }),
        );
        saved = await widget.bridge.connectorDetail(widget.machineId, saved.id);
        _saved = saved;
      }
      final code = await widget.bridge.connectorPairCode(
        widget.machineId,
        saved.id,
        saved.revision,
      );
      if (!mounted) return;
      setState(() {
        _busy = false;
        _code = code;
        _step = 3;
      });
      _listen();
    } catch (_) {
      if (!mounted) return;
      setState(() => _busy = false);
      showPhoneBanner(context, "Couldn't start pairing.");
    }
  }

  /// Checks for chats that sent the code until it expires, then asks for a
  /// new one.
  void _listen() {
    _poll?.cancel();
    _poll = Timer.periodic(const Duration(seconds: 2), (_) => _read());
  }

  Future<void> _read() async {
    final saved = _saved;
    final code = _code;
    if (saved == null || code == null || _step != 3) return;
    final now = DateTime.now().millisecondsSinceEpoch ~/ 1000;
    try {
      if (now >= code.expiresAt) {
        final next = await widget.bridge.connectorPairCode(
          widget.machineId,
          saved.id,
          saved.revision,
        );
        if (mounted && _step == 3) setState(() => _code = next);
        return;
      }
      final rows = await widget.bridge.connectorPairCandidates(
        widget.machineId,
        saved.id,
        saved.revision,
      );
      if (!mounted || _step != 3) return;
      setState(() {
        for (final row in rows) {
          final key = _key(row.senderId, row.destination);
          final known = _paired.any(
            (paired) => _key(paired.sender, paired.chat) == key,
          );
          if (_dismissed.contains(key) || known) continue;
          _paired.add((sender: row.senderId, chat: row.destination));
        }
      });
    } catch (_) {
      // The next tick tries again; the code line stays as it is.
    }
  }

  String _key(String sender, api.PhoneConnectorDestination chat) => [
    sender,
    chat.sourceId,
    chat.conversationId,
    chat.threadId ?? '',
  ].join('\n');

  void _addManual() {
    final id = _manual.text.trim();
    if (id.isEmpty || _paired.any((row) => row.sender == id)) return;
    setState(() {
      _paired.add((
        sender: id,
        chat: api.PhoneConnectorDestination(
          sourceId: id,
          conversationId: id,
          direct: true,
        ),
      ));
      _manual.clear();
    });
  }

  Future<void> _finish() async {
    if (_busy) return;
    _poll?.cancel();
    setState(() => _busy = true);
    try {
      _saved = await _save(paired: _paired);
      _finished = true;
      if (mounted) Navigator.of(context).pop(true);
    } catch (_) {
      if (!mounted) return;
      setState(() => _busy = false);
      showPhoneBanner(context, "Couldn't save the connection.");
      _listen();
    }
  }

  void _back() {
    _poll?.cancel();
    setState(() => _step--);
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final (action, onAction) = switch (_step) {
      1 => (
        _busy ? 'Checking…' : 'Next',
        _busy || _missing || _bot.isEmpty ? null : _check,
      ),
      2 => ('Next', _busy || _bot.isEmpty ? null : _startPairing),
      _ => (
        _paired.isEmpty ? 'Finish without chats' : 'Finish',
        _busy ? null : _finish,
      ),
    };
    return SafeArea(
      top: false,
      child: SingleChildScrollView(
        padding: const EdgeInsets.all(16),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Text(
              'Connect ${_spec.label}',
              style: Theme.of(context).textTheme.titleMedium,
            ),
            const SizedBox(height: 2),
            Text(
              'Step $_step of 3',
              style: TextStyle(color: colors.textMuted, fontSize: 13),
            ),
            const SizedBox(height: 14),
            ...switch (_step) {
              1 => _tokenStep(colors),
              2 => _botStep(colors),
              _ => _pairStep(colors),
            },
            const SizedBox(height: 16),
            Row(
              children: [
                if (_step > 1)
                  TextButton(
                    onPressed: _busy ? null : _back,
                    child: const Text('Back'),
                  ),
                Expanded(
                  child: Align(
                    alignment: Alignment.centerRight,
                    child: FilledButton(
                      onPressed: onAction,
                      child: Text(
                        action,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                      ),
                    ),
                  ),
                ),
              ],
            ),
          ],
        ),
      ),
    );
  }

  List<Widget> _tokenStep(KantoColors colors) => [
    for (final (index, text) in _spec.steps.indexed)
      Padding(
        padding: const EdgeInsets.only(bottom: 8),
        child: Row(
          children: [
            Container(
              width: 24,
              height: 24,
              alignment: Alignment.center,
              decoration: BoxDecoration(
                shape: BoxShape.circle,
                border: Border.all(color: colors.border),
              ),
              child: Text(
                '${index + 1}',
                style: TextStyle(color: colors.textSecondary, fontSize: 12),
              ),
            ),
            const SizedBox(width: 10),
            Expanded(child: Text(text, style: const TextStyle(fontSize: 13))),
          ],
        ),
      ),
    Align(
      alignment: Alignment.centerLeft,
      child: OutlinedButton.icon(
        onPressed: () => launchUrl(
          Uri.parse(_spec.link),
          mode: LaunchMode.externalApplication,
        ),
        icon: const MockIcon('external', size: 13),
        label: Text(_spec.linkLabel),
      ),
    ),
    for (final field in _spec.fields) ...[
      const SizedBox(height: 14),
      PhoneField(
        label: field.label,
        child: SecretInput(
          controller: _values[field.key]!,
          placeholder: field.placeholder,
          onChanged: (_) => setState(() {}),
        ),
      ),
    ],
    if (widget.bots.isEmpty) ...[
      const SizedBox(height: 10),
      const SettingsNote('Make a bot first; it answers here.'),
    ],
  ];

  List<Widget> _botStep(KantoColors colors) => [
    PhoneSettingsCard(
      children: [
        PhoneSettingsTile(
          referenceStyle: true,
          title: _handle,
          iconWidget: const MockIcon('send', size: 16),
        ),
      ],
    ),
    const SizedBox(height: 14),
    PhoneField(
      label: 'Which bot answers',
      child: OutlinedButton(
        onPressed: () => showChoiceSheet<String>(
          context: context,
          title: 'Which bot answers',
          items: [
            for (final bot in widget.bots)
              ChoiceItem(value: bot.id, label: bot.name),
          ],
          selected: _bot,
          onPick: (value) async => setState(() => _bot = value),
        ),
        style: OutlinedButton.styleFrom(
          minimumSize: const Size.fromHeight(44),
          alignment: Alignment.centerLeft,
        ),
        child: Row(
          children: [
            Expanded(
              child: Text(
                _botName,
                overflow: TextOverflow.ellipsis,
                style: TextStyle(color: colors.textPrimary),
              ),
            ),
            MockIcon('down', size: 14, color: colors.textMuted),
          ],
        ),
      ),
    ),
    const SizedBox(height: 14),
    PhoneField(
      label: 'Reply to',
      child: Row(
        children: [
          Expanded(
            child: _choice(
              colors,
              title: 'Mentions and DMs',
              detail: 'Quiet in groups',
              value: 'mention_or_direct',
            ),
          ),
          const SizedBox(width: 8),
          Expanded(
            child: _choice(
              colors,
              title: 'Every message',
              detail: _spec.allMessages
                  ? 'From allowed people'
                  : 'Not on ${_spec.label}',
              value: 'all_permitted',
              enabled: _spec.allMessages,
            ),
          ),
        ],
      ),
    ),
  ];

  Widget _choice(
    KantoColors colors, {
    required String title,
    required String detail,
    required String value,
    bool enabled = true,
  }) {
    final on = _reply == value;
    return Semantics(
      button: true,
      selected: on,
      enabled: enabled,
      child: InkWell(
        borderRadius: BorderRadius.circular(8),
        onTap: enabled ? () => setState(() => _reply = value) : null,
        child: Container(
          padding: const EdgeInsets.all(10),
          decoration: BoxDecoration(
            borderRadius: BorderRadius.circular(8),
            border: Border.all(
              color: on ? colors.textPrimary : colors.border,
              width: on ? 1.5 : 1,
            ),
          ),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(
                title,
                style: TextStyle(
                  color: enabled ? colors.textPrimary : colors.textMuted,
                  fontSize: 13,
                  fontWeight: FontWeight.w500,
                ),
              ),
              const SizedBox(height: 2),
              Text(
                detail,
                style: TextStyle(color: colors.textMuted, fontSize: 12),
              ),
            ],
          ),
        ),
      ),
    );
  }

  List<Widget> _pairStep(KantoColors colors) => [
    PhoneField(
      label: 'Send this to $_handle from each chat you want to use',
      child: CopyField(
        text: '/pair ${_code?.code ?? ''}',
        label: 'Copy pair code',
      ),
    ),
    const SizedBox(height: 14),
    if (_paired.isEmpty)
      const PhoneEmptyLine('Waiting for your message…')
    else
      PhoneSettingsCard(
        iconRows: true,
        children: [
          for (final row in _paired)
            PhoneSettingsTile(
              key: ValueKey('paired-${row.sender}'),
              referenceStyle: true,
              title: row.sender,
              subtitle: row.chat.direct
                  ? 'Direct chat'
                  : row.chat.conversationId,
              iconWidget: const MockIcon('users', size: 16),
              trailing: IconButton(
                tooltip: 'Remove ${row.sender}',
                onPressed: () => setState(() {
                  _paired.remove(row);
                  _dismissed.add(_key(row.sender, row.chat));
                }),
                icon: MockIcon('x', size: 14, color: colors.textMuted),
              ),
            ),
        ],
      ),
    const SizedBox(height: 8),
    Align(
      alignment: Alignment.centerLeft,
      child: TextButton.icon(
        onPressed: () => setState(() => _byHand = !_byHand),
        icon: AnimatedRotation(
          turns: _byHand ? 0.25 : 0,
          duration: phoneMotionDuration(context, 160),
          child: const MockIcon('chevron', size: 14),
        ),
        label: const Text('Add by hand'),
      ),
    ),
    if (_byHand)
      PhoneField(
        label: 'User ID',
        child: Row(
          children: [
            Expanded(
              child: TextField(
                controller: _manual,
                autocorrect: false,
                enableSuggestions: false,
                style: const TextStyle(fontFamily: 'Phone Mono'),
                onSubmitted: (_) => _addManual(),
              ),
            ),
            const SizedBox(width: 8),
            OutlinedButton(onPressed: _addManual, child: const Text('Add')),
          ],
        ),
      ),
  ];
}
