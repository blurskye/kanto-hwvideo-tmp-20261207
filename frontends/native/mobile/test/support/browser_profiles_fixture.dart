import 'dart:async';
import 'dart:convert';

import 'fake_bridge.dart';

class BrowserProfilesFixture extends FakeBridge {
  int revision = 5;
  String defaultId = 'personal';
  String? agent;
  final profiles = {'personal': 'Personal', 'work': 'Work'};
  Completer<void> reply = Completer<void>();
  final writes = <Map<String, dynamic>>[];
  Completer<void>? refreshGate;

  @override
  Future<String> phoneBrowserProfiles(String machineId) async {
    await refreshGate?.future;
    return jsonEncode({
      'revision': revision,
      'default_profile': defaultId,
      'agent_profile': agent,
      'profiles': [
        for (final profile in profiles.entries)
          {'id': profile.key, 'name': profile.value},
      ],
    });
  }

  @override
  Future<String> phoneChangeBrowserProfiles(String machineId, String requestJson) async {
    final request = jsonDecode(requestJson) as Map<String, dynamic>;
    writes.add(request);
    await reply.future;
    if (request['expected_revision'] != revision) {
      throw StateError('The roster changed');
    }
    final change = request['change'] as Map<String, dynamic>;
    final id = change['id'] as String?;
    switch (change['action']) {
      case 'create': profiles['new'] = change['name'] as String;
      case 'rename': profiles[id!] = change['name'] as String;
      case 'set_default': defaultId = id!;
      case 'set_agent': agent = id;
      case 'delete': profiles.remove(id);
    }
    revision++;
    return phoneBrowserProfiles(machineId);
  }
}
