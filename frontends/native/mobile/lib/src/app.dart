import 'package:flutter/material.dart';

import 'bridge.dart';
import 'chat/pending_sends.dart';
import 'chats/chats_screen.dart';
import 'color_tokens.dart';
import 'loading_spinner.dart';
import 'pairing/pairing_screen.dart';
import 'rust/api.dart' as api;
import 'settings/notification_delivery.dart';
import 'settings/phone_preferences.dart';
import 'theme.dart';

class KantoApp extends StatefulWidget {
  const KantoApp({super.key, required this.bridge});

  final KantoBridge bridge;

  @override
  State<KantoApp> createState() => _KantoAppState();
}

class _KantoAppState extends State<KantoApp> with WidgetsBindingObserver {
  /// Unconfirmed sends live for the app, so a reopened chat still finds them.
  final PendingSends _pendingSends = PendingSends();
  List<api.MachineSummary>? _machines;
  bool _filesReady = false;
  bool _startupFailed = false;

  late final PhonePreferences _preferences = PhonePreferences(widget.bridge);

  late final NotificationDelivery _notifications = NotificationDelivery(
    widget.bridge,
    _preferences,
  );

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    _load();
  }

  Future<void> _load() async {
    List<api.MachineSummary>? machines;
    for (var delay = 500; mounted && machines == null; delay *= 2) {
      try {
        if (!_filesReady) {
          await widget.bridge.initialize();
          _filesReady = true;
        }
        if (!mounted) return;
        machines = await widget.bridge.pairedMachines();
      } catch (_) {
        if (!mounted) return;
        if (delay == 4000) {
          setState(() => _startupFailed = true);
          return;
        }
        await Future<void>.delayed(Duration(milliseconds: delay));
      }
    }
    if (!mounted || machines == null) return;
    await _preferences.load(waitForRetry: true);
    if (!mounted) return;
    setState(() => _machines = machines);
    await _notifications.start();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.resumed && _machines != null) {
      _notifications.refreshPermission();
    }
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    _notifications.dispose();
    _preferences.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return PhonePreferencesScope(
      preferences: _preferences,
      child: NotificationDeliveryScope(
        delivery: _notifications,
        child: ListenableBuilder(
          listenable: _preferences,
          builder: (context, _) {
            final value = _preferences.value;
            return MaterialApp(
              title: 'Kanto',
              debugShowCheckedModeBanner: false,
              theme: kantoTheme(
                Brightness.light,
                appearance: KantoColors.forAppearance(
                  false,
                  palette: value?.themeLight,
                ),
                compact: value?.compact ?? false,
              ),
              darkTheme: kantoTheme(
                Brightness.dark,
                appearance: KantoColors.forAppearance(
                  true,
                  palette: value?.themeDark,
                ),
                compact: value?.compact ?? false,
              ),
              themeMode: _themeMode(value?.theme),
              builder: (context, child) {
                final scale = (value?.scale ?? 100) / 100;
                final content = child ?? const SizedBox.shrink();
                final media = MediaQuery.of(context);
                return MediaQuery(
                  data: scale == 1
                      ? media
                      : media.copyWith(
                          textScaler: _AppTextScaler(media.textScaler, scale),
                        ),
                  child: content,
                );
              },
              home: _home(),
            );
          },
        ),
      ),
    );
  }

  Widget _home() {
    final machines = _machines;
    if (machines == null) {
      return Scaffold(
        body: Center(
          child: _startupFailed
              ? Column(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    const Padding(
                      padding: EdgeInsets.symmetric(horizontal: 24),
                      child: Text(
                        "Couldn't read saved phone data.",
                        textAlign: TextAlign.center,
                      ),
                    ),
                    TextButton(
                      onPressed: () {
                        if (!_startupFailed) return;
                        setState(() => _startupFailed = false);
                        _load();
                      },
                      child: const Text('Retry'),
                    ),
                  ],
                )
              : const LoadingSpinner('Loading', inline: true),
        ),
      );
    }
    if (machines.isEmpty) {
      return PairingScreen(
        bridge: widget.bridge,
        onPaired: (machine) => setState(() => _machines = [machine]),
      );
    }
    return ChatsScreen(
      bridge: widget.bridge,
      pendingSends: _pendingSends,
      initialMachines: machines,
    );
  }
}

ThemeMode _themeMode(api.PhoneTheme? theme) => switch (theme) {
  api.PhoneTheme.light => ThemeMode.light,
  api.PhoneTheme.dark => ThemeMode.dark,
  _ => ThemeMode.system,
};

class _AppTextScaler extends TextScaler {
  const _AppTextScaler(this.platform, this.factor);

  final TextScaler platform;
  final double factor;

  @override
  double scale(double fontSize) => platform.scale(fontSize) * factor;

  @override
  double get textScaleFactor => scale(14) / 14;

  @override
  bool operator ==(Object other) =>
      other is _AppTextScaler &&
      platform == other.platform &&
      factor == other.factor;

  @override
  int get hashCode => Object.hash(platform, factor);
}
