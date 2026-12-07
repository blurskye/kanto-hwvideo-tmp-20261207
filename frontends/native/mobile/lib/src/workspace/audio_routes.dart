import 'package:flutter/services.dart';

enum AudioDirection { input, output }

class PhoneAudioRoute {
  const PhoneAudioRoute(this.id, this.name, this.input, this.output);
  final String id, name;
  final bool input, output;
}

class PhoneAudioRoutes {
  const PhoneAudioRoutes(this.direction);
  final AudioDirection direction;

  MethodChannel get _channel => switch (direction) {
    AudioDirection.input => const MethodChannel('bot.kanto.flutter/dictation'),
    AudioDirection.output => const MethodChannel('bot.kanto.flutter/browser_audio'),
  };

  Future<AudioRoutesSnapshot> read() => _query('routes');

  /// Starts a recording or playback session. Only recordings have a time limit.
  Future<AudioRoutesSnapshot> acquire(
    String? saved, {
    int? captureLimitSeconds,
  }) => _query('start', {
    'preferredRoute': saved,
    'captureLimitSeconds': ?captureLimitSeconds,
  });

  /// Sets a preference without starting an audio session.
  Future<AudioRoutesSnapshot> select(String? id) => _query('selectRoute', id);

  Future<AudioRoutesSnapshot> _query(String method, [Object? arguments]) async {
    final reply = await _channel.invokeMapMethod<String, Object?>(method, arguments);
    final entries = reply?['routes'] as List<Object?>? ?? const [];
    final routes = <PhoneAudioRoute>[
      for (final entry in entries)
        if (entry case {
          'id': final String id,
          'name': final String name,
          'input': final bool input,
          'output': final bool output,
        })
          PhoneAudioRoute(id, name, input, output),
    ];
    final active = reply?['active'];
    return AudioRoutesSnapshot(
      List.unmodifiable(routes),
      routes.where((route) => route.id == active).firstOrNull,
    );
  }
}

class AudioRoutesSnapshot {
  const AudioRoutesSnapshot(this.routes, this.active);
  final List<PhoneAudioRoute> routes;
  final PhoneAudioRoute? active;
}
