import 'dart:convert';

typedef SavedBrowserProfile = ({String id, String name});

class BrowserProfiles {
  BrowserProfiles.decode(String json) : this._(jsonDecode(json) as Map<String, dynamic>);

  BrowserProfiles._(Map<String, dynamic> json)
      : revision = json['revision'] as int,
        defaultProfile = json['default_profile'] as String,
        agentProfile = json['agent_profile'] as String?,
        profiles = [
          for (final entry in json['profiles'] as List<dynamic>)
            (id: entry['id'] as String, name: entry['name'] as String),
        ];

  final int revision;
  final String defaultProfile;
  final String? agentProfile;
  final List<SavedBrowserProfile> profiles;

  String change(String action, Map<String, Object?> fields) => jsonEncode({
    'expected_revision': revision,
    'change': {'action': action, ...fields},
  });
}
