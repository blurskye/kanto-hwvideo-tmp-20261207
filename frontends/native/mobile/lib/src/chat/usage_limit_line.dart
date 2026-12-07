import 'dart:async';

import 'package:flutter/material.dart';

import '../color_tokens.dart';
import '../loading_spinner.dart';
import '../phone_banner.dart';
import '../rust/api.dart' as api;
import '../settings/pools_models_page.dart';
import 'activity.dart' show activityDuration;
import 'chat_controller.dart';

class UsageLimitLine extends StatefulWidget {
  const UsageLimitLine({
    super.key,
    required this.controller,
    required this.id,
    required this.limit,
  });

  final ChatController controller;
  final String id;
  final api.PhoneUsageLimit limit;

  @override
  State<UsageLimitLine> createState() => _UsageLimitLineState();
}

class _UsageLimitLineState extends State<UsageLimitLine> {
  Timer? _ticker;
  bool _busy = false;
  api.PhoneUsageLimit get _limit => widget.limit;
  ChatController get _chat => widget.controller;
  bool get _showsReset =>
      !_limit.resumedAtReset &&
      _limit.resumedAccount == null &&
      _limit.resetsAt != null;
  int get _remaining =>
      (_limit.resetsAt ?? 0) - DateTime.now().millisecondsSinceEpoch ~/ 1000;

  @override
  void initState() {
    super.initState();
    _updateClock();
  }

  @override
  void didUpdateWidget(UsageLimitLine oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.limit.resetsAt != _limit.resetsAt ||
        oldWidget.limit.resumedAtReset != _limit.resumedAtReset ||
        oldWidget.limit.resumedAccount != _limit.resumedAccount) {
      _updateClock();
    }
  }

  void _updateClock() {
    _ticker?.cancel();
    if (!_showsReset || _remaining <= 0) return;
    _ticker = Timer.periodic(const Duration(seconds: 1), (timer) {
      if (_remaining <= 0) timer.cancel();
      setState(() {});
    });
  }

  @override
  void dispose() {
    _ticker?.cancel();
    super.dispose();
  }

  Future<void> _change({bool? on, String? account}) async {
    if (_busy || !_chat.isCurrentUsageLimit(widget.id)) return;
    setState(() => _busy = true);
    final saved = await _chat.changeUsageLimit(widget.id, on: on, account: account);
    if (!mounted) return;
    setState(() => _busy = false);
    if (!saved) showPhoneBanner(context, "Couldn't save.");
  }

  Future<void> _chooseAccount() async {
    final provider = _limit.provider;
    final accounts = _chat.bridge.chatUsageAccounts(
      _chat.machineId, _chat.chatId, _limit.runId,
    );
    final result = await showModalBottomSheet<_UsageChoice>(
      context: context,
      showDragHandle: true,
      builder: (context) => _UsageAccountSheet(
        provider: provider,
        accounts: accounts,
      ),
    );
    if (!mounted || result == null) return;
    if (result.account case final String account) {
      await _change(account: account);
    } else {
      await Navigator.of(context).push<void>(
        MaterialPageRoute(
          builder: (_) => PoolsModelsPage(
            bridge: _chat.bridge,
            machineId: _chat.machineId,
          ),
        ),
      );
    }
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final title = Theme.of(context).textTheme.bodySmall;
    String? detail;
    if (_limit.resumedAtReset) {
      detail = 'Resumed at reset';
    } else if (_limit.resumedAccount case final String account) {
      detail = 'Resumed on ${_limit.provider} · $account';
    } else if (!_limit.canResume && _limit.successorRunId != null) {
      detail = 'Resumed';
    } else if (_showsReset) {
      detail = _remaining <= 0
          ? 'Reset'
          : 'Resets in ${activityDuration(_remaining)}';
    }
    return ValueListenableBuilder<ChatStatus>(
      valueListenable: _chat.status,
      builder: (context, status, child) {
        final actionable = _chat.isCurrentUsageLimit(widget.id);
        return Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Row(
              children: [
                Icon(Icons.schedule, size: 14, color: colors.textMuted),
                const SizedBox(width: 8),
                Flexible(
                  child: Text(
                    'Usage limit reached · ${_limit.provider}',
                    style: title,
                  ),
                ),
              ],
            ),
            if (detail != null)
              Padding(
                padding: const EdgeInsets.only(left: 22, top: 4),
                child: Text(detail, style: title?.copyWith(color: colors.textMuted)),
              ),
            if (actionable)
              Padding(
                padding: const EdgeInsets.only(left: 22, top: 4),
                child: Wrap(
                  spacing: 8,
                  crossAxisAlignment: WrapCrossAlignment.center,
                  children: [
                    if (_limit.resetsAt != null)
                      FilterChip(
                        label: const Text('Resume at reset'),
                        selected: _limit.resumeAtReset,
                        onSelected: _busy ? null : (on) => unawaited(_change(on: on)),
                      ),
                    OutlinedButton(
                      onPressed: _busy ? null : _chooseAccount,
                      child: const Text('Use another account'),
                    ),
                  ],
                ),
              ),
          ],
        );
      },
    );
  }
}

class _UsageChoice {
  const _UsageChoice(this.account);

  final String? account;
}

class _UsageAccountSheet extends StatelessWidget {
  const _UsageAccountSheet({required this.provider, required this.accounts});

  final String provider;
  final Future<List<api.PhoneUsageAccount>> accounts;

  @override
  Widget build(BuildContext context) => SafeArea(
    child: FutureBuilder<List<api.PhoneUsageAccount>>(
      future: accounts,
      builder: (context, snapshot) => ListView(
        shrinkWrap: true,
        padding: const EdgeInsets.only(bottom: 8),
        children: [
          const ListTile(title: Text('Use another account')),
          if (snapshot.connectionState != ConnectionState.done)
            const LoadingSpinner('Loading accounts')
          else if (snapshot.hasError)
            const ListTile(title: Text("Couldn't load accounts."))
          else if (snapshot.data!.isEmpty)
            const ListTile(title: Text('No other account'))
          else
            for (final account in snapshot.data!)
              ListTile(
                leading: const Icon(Icons.key_outlined),
                title: Text('$provider · ${account.label}'),
                onTap: () => Navigator.of(context).pop(_UsageChoice(account.id)),
              ),
          const Divider(height: 1),
          ListTile(
            leading: const Icon(Icons.layers_outlined),
            title: const Text('Models'),
            onTap: () => Navigator.of(context).pop(const _UsageChoice(null)),
          ),
        ],
      ),
    ),
  );
}
