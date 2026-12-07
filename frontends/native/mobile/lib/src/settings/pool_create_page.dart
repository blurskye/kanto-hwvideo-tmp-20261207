import 'dart:convert';

import 'package:flutter/material.dart';

import '../bridge.dart';
import '../color_tokens.dart';
import '../grabber_sheet.dart';
import '../mock_icons.dart';
import '../phone_motion.dart';
import '../rust/api.dart' as api;
import 'focus_settings_dialog.dart';
import 'phone_confirm_sheet.dart';
import 'phone_preferences.dart';
import 'phone_settings_detail.dart';
import 'phone_settings_dropdown.dart';
import 'provider_logo.dart';
import 'settings_widgets.dart';

/// What chats pick a pool by: its name in lowercase words, as in the mock.
String poolSlug(String name) => name
    .toLowerCase()
    .trim()
    .replaceAll(RegExp(r'[^a-z0-9]+'), '-')
    .replaceAll(RegExp(r'^-+|-+$'), '');

/// Reads the machine's pool form and opens New pool. True when one was added.
Future<bool?> createPool(
  BuildContext context,
  KantoBridge bridge,
  String machineId,
  bool Function() isCurrent,
) async {
  final data =
      jsonDecode(await bridge.poolForm(machineId)) as Map<String, dynamic>;
  if (!context.mounted ||
      !isCurrent() ||
      ModalRoute.of(context)?.isCurrent == false) {
    return null;
  }
  return Navigator.of(context).push<bool>(
    MaterialPageRoute(
      builder: (_) =>
          NewPoolPage(bridge: bridge, machineId: machineId, data: data),
    ),
  );
}

/// One account in the pool and the model it serves.
class _Route {
  _Route(this.account, this.model);

  final Map<String, dynamic> account;
  String model;
  bool enabled = true;

  String get provider => account['provider_id'] as String;
  String get accountId => account['id'] as String;
  String get label => account['label'] as String;
}

/// The chat models an account offers, from the pool form.
List<Map<String, dynamic>> _models(Map<String, dynamic> account) {
  final chat = (account['conversation_models'] as List? ?? const []).toSet();
  return [
    for (final model in account['models'] as List? ?? const [])
      if (chat.contains((model as Map)['id']))
        model.cast<String, dynamic>(),
  ];
}

String _modelLabel(Map<String, dynamic> model) {
  final label = (model['label'] as String? ?? '').trim();
  return label.isEmpty ? model['id'] as String : label;
}

/// The mock's New pool page: the name, the accounts it routes to, and
/// Paused. Routing and limits keep the machine's defaults.
class NewPoolPage extends StatefulWidget {
  const NewPoolPage({
    super.key,
    required this.bridge,
    required this.machineId,
    required this.data,
  });

  final KantoBridge bridge;
  final String machineId;

  /// The pool form: the default draft and the accounts with their models.
  final Map<String, dynamic> data;

  @override
  State<NewPoolPage> createState() => _NewPoolPageState();
}

class _NewPoolPageState extends State<NewPoolPage> {
  final _name = TextEditingController();
  final _routes = <_Route>[];
  final _feedback = PhoneSettingsFeedback();

  /// Provider names and marks for the rows; the rows read without them.
  final _accounts = SettingsRead<api.AccountsPage>();
  bool _paused = false;
  bool _saving = false;

  @override
  void initState() {
    super.initState();
    _accounts.load(
      () => widget.bridge.providerAccountsPage(widget.machineId),
      () => setState(() {}),
    );
  }

  @override
  void dispose() {
    _accounts.cancel();
    _feedback.clear();
    _name.dispose();
    super.dispose();
  }

  List<Map<String, dynamic>> get _formAccounts => [
    for (final account in widget.data['accounts'] as List? ?? const [])
      (account as Map).cast<String, dynamic>(),
  ];

  api.ProviderAccountRow? _row(_Route route) => _accounts.value?.accounts
      .where(
        (row) =>
            row.providerId == route.provider && row.accountId == route.accountId,
      )
      .firstOrNull;

  String _providerLabel(String provider) =>
      _accounts.value?.accounts
          .where((row) => row.providerId == provider)
          .firstOrNull
          ?.providerLabel ??
      provider;

  bool get _dirty =>
      _name.text.trim().isNotEmpty || _routes.isNotEmpty || _paused;

  /// What stops Add pool, in the mock's words.
  String? get _problem {
    final slug = poolSlug(_name.text);
    if (_name.text.trim().isEmpty) return 'Enter a name.';
    if (slug.isEmpty) return 'Use letters or numbers in the name.';
    if (_routes.isEmpty) return 'Add an account.';
    if (_routes.any((route) => route.model.isEmpty)) {
      return 'Choose a model from that account.';
    }
    return null;
  }

  Future<void> _close() async {
    if (_saving) return;
    if (_dirty) {
      final discard = await confirmPhoneAction(
        context: context,
        title: 'Discard this pool?',
        message: "It hasn't been added yet.",
        confirmLabel: 'Discard',
      );
      if (!discard || !mounted) return;
    }
    if (mounted) Navigator.of(context).pop();
  }

  Future<void> _addAccount() async {
    final taken = {for (final route in _routes) (route.provider, route.accountId)};
    final open = [
      for (final account in _formAccounts)
        if (!taken.contains((account['provider_id'], account['id'])) &&
            _models(account).isNotEmpty)
          account,
    ];
    final picked = await showPhoneSheet<Map<String, dynamic>>(
      context: context,
      builder: (sheetContext) => GrabberSheetBody(
        children: [
          const PhoneSheetTitle('Add account'),
          if (open.isEmpty)
            PhoneEmptyLine(
              _routes.isEmpty
                  ? 'No connected accounts'
                  : 'No other account has a model',
            ),
          for (final account in open)
            PhoneSheetRow(
              label: account['label'] as String,
              description: _providerLabel(account['provider_id'] as String),
              icon: 'user',
              onTap: () => Navigator.of(sheetContext).pop(account),
            ),
        ],
      ),
    );
    if (picked == null || !mounted) return;
    final models = _models(picked);
    // Start from the model the pool already serves, when this account has it.
    final served = {for (final route in _routes) route.model};
    final model =
        models.where((m) => served.contains(m['id'])).firstOrNull ??
        models.first;
    setState(() => _routes.add(_Route(picked, model['id'] as String)));
  }

  Future<void> _openRoute(_Route route) => showPhoneSheet<void>(
    context: context,
    builder: (sheetContext) => StatefulBuilder(
      builder: (sheetContext, setSheet) {
        final index = _routes.indexOf(route);
        void change(VoidCallback edit) {
          setState(edit);
          setSheet(() {});
        }

        final models = _models(route.account);
        return GrabberSheetBody(
          children: [
            PhoneSheetTitle(route.label),
            PhoneSettingsCard(
              iconRows: true,
              children: [
                PhoneSettingsDropdown<String>(
                  key: ValueKey(route.model),
                  row: true,
                  title: 'Model',
                  icon: 'brain',
                  searchable: models.length > 8,
                  initialValue: route.model.isEmpty ? null : route.model,
                  hint: const Text('Choose model'),
                  items: [
                    for (final model in models)
                      DropdownMenuItem(
                        value: model['id'] as String,
                        child: Text(_modelLabel(model)),
                      ),
                  ],
                  onChanged: (id) {
                    if (id != null) change(() => route.model = id);
                  },
                ),
              ],
            ),
            const SizedBox(height: 10.8),
            if (index > 0)
              PhoneSheetRow(
                label: 'Move up',
                icon: 'up',
                onTap: () => change(() {
                  _routes
                    ..removeAt(index)
                    ..insert(index - 1, route);
                }),
              ),
            if (index < _routes.length - 1)
              PhoneSheetRow(
                label: 'Move down',
                icon: 'down',
                onTap: () => change(() {
                  _routes
                    ..removeAt(index)
                    ..insert(index + 1, route);
                }),
              ),
            PhoneSheetRow(
              label: 'Remove from pool',
              icon: 'x',
              danger: true,
              onTap: () {
                setState(() => _routes.remove(route));
                Navigator.of(sheetContext).pop();
              },
            ),
          ],
        );
      },
    ),
  );

  Future<void> _add() async {
    if (_saving) return;
    final finish = _feedback.begin(context);
    if (_problem case final problem?) {
      finish(problem);
      return;
    }
    final name = _name.text.trim();
    final slug = poolSlug(name);
    final draft = Map<String, dynamic>.from(widget.data['draft'] as Map);
    draft
      ..['label'] = name
      ..['slug'] = slug
      ..['paused'] = _paused
      ..['members'] = [
        for (final (index, route) in _routes.indexed)
          {
            'provider_id': route.provider,
            'account_id': route.accountId,
            'enabled': route.enabled,
            'priority': index,
            'weight': 1,
          },
      ]
      // Chats pick the pool by its name: one model name over every route.
      ..['aliases'] = [
        {
          'id': null,
          'slug': slug,
          'label': name,
          'declared_identity': name,
          'requirements': {
            'operation': 'conversation',
            'input_tokens': 0,
            'output_tokens': 0,
            'input_modalities': ['text'],
            'output_modalities': ['text'],
            'tools': false,
            'forced_tool_choice': false,
            'reasoning': null,
          },
          'targets': [
            for (final (index, route) in _routes.indexed)
              {
                'id': null,
                'provider_id': route.provider,
                'account_id': route.accountId,
                'model_id': route.model,
                'protocol': _models(
                  route.account,
                ).firstWhere((m) => m['id'] == route.model)['protocol'],
                'enabled': route.enabled,
                'priority': index,
                'weight': null,
              },
          ],
        },
      ];
    setState(() => _saving = true);
    try {
      await widget.bridge.savePool(
        widget.machineId,
        jsonEncode({'pool_id': null, 'expected_revision': 0, 'draft': draft}),
      );
    } catch (_) {
      if (!mounted) return;
      setState(() => _saving = false);
      finish("Couldn't add the pool.");
      return;
    }
    if (mounted) Navigator.of(context).pop(true);
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final slug = poolSlug(_name.text);
    return PopScope(
      canPop: !_saving && !_dirty,
      onPopInvokedWithResult: (didPop, _) {
        if (!didPop) _close();
      },
      child: PhoneSettingsDetail(
        title: 'New pool',
        backTooltip: 'Back',
        surfaceColor: focusSettingsBackground(context),
        footer: PhoneSheetAction(
          label: _saving ? 'Adding…' : 'Add pool',
          onPressed: _saving || _name.text.trim().isEmpty ? null : _add,
        ),
        children: [
          // `.sk-hero`: the pool's tile, its name typed in place, and how
          // chats pick it.
          Padding(
            padding: const EdgeInsets.only(bottom: 19.8),
            child: Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Container(
                  width: 36,
                  height: 36,
                  decoration: BoxDecoration(
                    color: colors.raised,
                    borderRadius: BorderRadius.circular(9),
                  ),
                  child: Center(
                    child: MockIcon(
                      'layers',
                      size: 18,
                      color: colors.textSecondary,
                    ),
                  ),
                ),
                const SizedBox(width: 10.8),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      TextField(
                        controller: _name,
                        enabled: !_saving,
                        onChanged: (_) => setState(() {}),
                        style: TextStyle(
                          color: colors.textPrimary,
                          fontSize: 18,
                          fontWeight: FontWeight.w600,
                          height: 1.4,
                        ),
                        decoration: InputDecoration(
                          hintText: 'Opus 5.5',
                          hintStyle: TextStyle(
                            color: colors.textMuted,
                            fontSize: 18,
                            fontWeight: FontWeight.w600,
                          ),
                          border: InputBorder.none,
                          enabledBorder: InputBorder.none,
                          focusedBorder: InputBorder.none,
                          disabledBorder: InputBorder.none,
                          contentPadding: const EdgeInsets.only(top: 4),
                          constraints: const BoxConstraints(minHeight: 36),
                        ),
                      ),
                      if (slug.isNotEmpty) ...[
                        const SizedBox(height: 3.6),
                        Text(
                          'Chats pick it as $slug',
                          style: TextStyle(
                            color: colors.textMuted,
                            fontSize: 11.7,
                          ),
                        ),
                      ],
                    ],
                  ),
                ),
              ],
            ),
          ),
          PhoneSettingsSection(
            title: 'Routes',
            child: PhoneSettingsCard(
              iconRows: true,
              children: [
                if (_routes.isEmpty) const _EmptyLine('No accounts yet'),
                for (final route in _routes)
                  PhoneSettingsTile(
                    key: ObjectKey(route),
                    title: route.label,
                    subtitle: [
                      _providerLabel(route.provider),
                      _models(route.account)
                              .where((m) => m['id'] == route.model)
                              .map(_modelLabel)
                              .firstOrNull ??
                          'No model',
                    ].join(' · '),
                    iconWidget: ProviderLogo(_row(route)?.mark?.svg),
                    trailing: PhoneSettingsSwitch(
                      value: route.enabled,
                      onChanged: _saving
                          ? null
                          : (on) => setState(() => route.enabled = on),
                    ),
                    chevron: true,
                    onTap: _saving ? null : () => _openRoute(route),
                  ),
                PhoneAddRow(
                  label: 'Add account',
                  onTap: _saving ? null : _addAccount,
                ),
              ],
            ),
          ),
          PhoneSettingsCard(
            iconRows: true,
            children: [
              SettingsSwitchRow(
                title: 'Paused',
                icon: 'pause',
                value: _paused,
                onChanged: _saving
                    ? null
                    : (on) => setState(() => _paused = on),
              ),
            ],
          ),
        ],
      ),
    );
  }
}

/// A card's quiet empty line (`.sk-empty-line`), set in from the icon column.
class _EmptyLine extends StatelessWidget {
  const _EmptyLine(this.text);

  final String text;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.fromLTRB(46.8, 12.6, 10.8, 12.6),
    child: Text(
      text,
      style: TextStyle(color: KantoColors.of(context).textMuted, fontSize: 12.6),
    ),
  );
}
