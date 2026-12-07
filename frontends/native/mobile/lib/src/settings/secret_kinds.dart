import 'dart:convert';

import '../rust/api.dart' as api;

/// What kind of secret a saved row is. Records saved before kinds are tokens.
enum SecretKind { token, account, ssh }

/// The kinds in the New secret choice, in the mock's order and words.
const secretKinds = [
  (SecretKind.token, 'Token'),
  (SecretKind.account, 'Account login'),
  (SecretKind.ssh, 'SSH key'),
];

/// The row's safe definition. A row that can't be read is an empty one.
Map<String, dynamic> secretDefinition(api.SecretRow secret) {
  try {
    final definition = jsonDecode(secret.definition);
    if (definition is Map<String, dynamic>) return definition;
  } on FormatException {
    // An unreadable definition is shown with defaults.
  }
  return const {};
}

/// The kind, an account's login and its note, read from the row's metadata.
({SecretKind kind, String username, String note}) secretKind(
  api.SecretRow secret,
) {
  final metadata = secretDefinition(secret)['metadata'];
  if (metadata is Map) {
    final username = metadata['username'];
    final note = metadata['note'];
    final kind = switch (metadata['kind']) {
      'account' => SecretKind.account,
      'ssh' => SecretKind.ssh,
      _ => SecretKind.token,
    };
    return (
      kind: kind,
      username: username is String ? username : '',
      note: note is String ? note : '',
    );
  }
  return (kind: SecretKind.token, username: '', note: '');
}

/// The metadata a save sends for a kind. The value itself is never in it.
Map<String, dynamic> secretMetadata(
  SecretKind kind, {
  String username = '',
  String note = '',
}) => switch (kind) {
  SecretKind.account => {
    'kind': 'account',
    'username': username.trim(),
    'note': note.trim(),
  },
  SecretKind.ssh => {'kind': 'ssh'},
  SecretKind.token => {'kind': 'token'},
};

/// What a kind is called in a row.
String kindLabel(SecretKind kind) => switch (kind) {
  SecretKind.account => 'Account',
  SecretKind.ssh => 'SSH key',
  SecretKind.token => 'Token',
};

/// What a kind's hidden value is called.
String valueLabel(SecretKind kind) => switch (kind) {
  SecretKind.account => 'Password',
  SecretKind.ssh => 'Key',
  SecretKind.token => 'Token',
};

/// A row's second line: the kind, and an account's login.
String secretLine(api.SecretRow secret) {
  final (:kind, :username, note: _) = secretKind(secret);
  if (kind == SecretKind.account && username.isNotEmpty) {
    return 'Account · $username';
  }
  return kindLabel(kind);
}

/// The row's icon: people for an account login, a key otherwise.
String secretIcon(api.SecretRow secret) =>
    secretKind(secret).kind == SecretKind.account ? 'users' : 'key';

/// The namespace that owns a secret.
class SecretPlace {
  const SecretPlace._(this.kind, this.id);
  const SecretPlace.yours() : this._('you', null);
  const SecretPlace.project(String id) : this._('project', id);
  const SecretPlace.bot(String id) : this._('bot', id);
  const SecretPlace.space(String id) : this._('space', id);

  final String kind;
  final String? id;

  /// A project's registered directory ID.
  String? get projectId => kind == 'project' ? id : null;
  String? get botId => kind == 'bot' ? id : null;
  String? get spaceId => kind == 'space' ? id : null;
  bool get isYours => kind == 'you';

  /// One string per place for menus.
  String get key => id == null ? kind : '$kind:$id';

  Map<String, dynamic> toJson() => {'kind': kind, if (id != null) 'id': id};

  static SecretPlace fromKey(String key) {
    if (key.startsWith('project:')) {
      return SecretPlace.project(key.substring(8));
    }
    if (key.startsWith('bot:')) return SecretPlace.bot(key.substring(4));
    if (key.startsWith('space:')) return SecretPlace.space(key.substring(6));
    return const SecretPlace.yours();
  }

  @override
  bool operator ==(Object other) => other is SecretPlace && other.key == key;

  @override
  int get hashCode => key.hashCode;
}

SecretPlace secretPlace(api.SecretRow secret) {
  return switch (secretDefinition(secret)['owner']) {
    {'kind': 'bot', 'id': final String id} => SecretPlace.bot(id),
    {'kind': 'project', 'id': final String id} => SecretPlace.project(id),
    {'kind': 'space', 'id': final String id} => SecretPlace.space(id),
    _ => const SecretPlace.yours(),
  };
}

/// The place's name as people read it: Yours, the project's or the bot's.
String placeName(
  SecretPlace place,
  List<api.ProjectChoice> projects,
  List<api.BotInfo> bots,
) {
  if (place.botId case final id?) {
    for (final bot in bots) {
      if (bot.id == id) return bot.name;
    }
    return 'A removed bot';
  }
  if (place.projectId case final id?) {
    for (final project in projects) {
      if (project.directoryId == id) return project.label;
    }
    return 'A removed project';
  }
  return place.spaceId ?? 'Yours';
}

/// Every place a secret can belong to: yours, each project, each bot.
List<({SecretPlace place, String label, String detail})> secretPlaces(
  List<api.ProjectChoice> projects,
  List<api.BotInfo> bots,
) => [
  (
    place: const SecretPlace.yours(),
    label: 'Yours',
    detail: 'Given to chats and bots',
  ),
  for (final project in projects)
    if (project.directoryId case final id?)
      (place: SecretPlace.project(id), label: project.label, detail: 'Project'),
  for (final bot in bots)
    (place: SecretPlace.bot(bot.id), label: bot.name, detail: 'Bot'),
];

/// True when another live secret in the same place has this name, ignoring
/// case. Other places may share it.
bool secretNameTaken(
  String name,
  SecretPlace place,
  Iterable<api.SecretRow> existing, {
  String? self,
}) {
  final wanted = name.trim().toLowerCase();
  return existing.any(
    (secret) =>
        secret.id != self &&
        secret.state != 'Revoked' &&
        secretPlace(secret) == place &&
        secret.name.trim().toLowerCase() == wanted,
  );
}

const _narrow = {'bot': 0, 'project': 1, 'you': 2, 'space': 2};

int _rank(SecretPlace place) => _narrow[place.kind]!;

/// "Overrides yours" or "Overrides `<project>`'s" when a narrower secret hides a
/// wider one of the same name; otherwise empty.
String overrideHint(
  api.SecretRow secret,
  Iterable<api.SecretRow> all,
  List<api.ProjectChoice> projects,
) {
  final place = secretPlace(secret);
  if (place.isYours || place.spaceId != null) return '';
  final wider = [
    for (final other in all)
      if (other.id != secret.id &&
          other.state != 'Revoked' &&
          other.name == secret.name &&
          _rank(secretPlace(other)) > _rank(place))
        secretPlace(other),
  ];
  if (wider.any((other) => other.isYours)) return 'Overrides yours';
  for (final other in wider) {
    if (other.projectId != null) {
      return "Overrides ${placeName(other, projects, const [])}'s";
    }
  }
  return '';
}

/// The consumer that lets shell commands read a secret under its name.
const shellConsumer = {
  'kind': 'tool_environment',
  'id': 'command_run',
  'slot': 'ENVIRONMENT',
};

bool isShellConsumer(Object? consumer) =>
    consumer is Map &&
    shellConsumer.entries.every((entry) => consumer[entry.key] == entry.value);

final _environmentName = RegExp(r'^[A-Z_][A-Z0-9_]{0,63}$');

// Mirrors valid_command_environment_slot in the Rust contract.
final _reservedEnvironmentName = RegExp(
  r'^(?:LD_|DYLD_|GIT_|DBUS_|XDG_|SYSTEMD_|CARGO_|RUSTUP_|CREDENTIALS_|'
  r'LISTEN_|NOTIFY_|WATCHDOG_|LC_|MALLOC_|GLIBC_)'
  r'|^(?:PATH|HOME|SHELL|ENV|BASH_ENV|IFS|CDPATH|PYTHONPATH|PYTHONHOME|'
  r'PERL5OPT|PERL5LIB|RUBYOPT|NODE_OPTIONS|RUSTC_WRAPPER|RUSTC|RUSTFLAGS|'
  r'TMPDIR|TMP|TEMP|SSL_CERT_FILE|SSL_CERT_DIR|REQUESTS_CA_BUNDLE|'
  r'CURL_CA_BUNDLE|HTTP_PROXY|HTTPS_PROXY|ALL_PROXY|NO_PROXY|LANG|LANGUAGE|'
  r'TZ|LOCPATH|GCONV_PATH|PAGER|PYTHONSTARTUP|PYTHONINSPECT|PYTHONWARNINGS|'
  r'PERLIO|RUBYLIB|BASHOPTS|SHELLOPTS)$',
);

/// Whether shell commands can read a secret saved under this name.
bool validShellName(String name) =>
    _environmentName.hasMatch(name) && !_reservedEnvironmentName.hasMatch(name);
