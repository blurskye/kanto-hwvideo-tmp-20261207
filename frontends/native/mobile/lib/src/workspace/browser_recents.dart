import 'dart:convert';
import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

import '../bridge.dart';

/// A device-local list, separate for each machine and browser profile.
class BrowserRecents extends ChangeNotifier {
  BrowserRecents._(String machine, String profile)
    : _file = _open(machine, profile) {
    _ready = _load();
  }

  static const _limit = 6;
  static const _urlBytes = 1024;
  static const _fileBytes = 8 * 1024;
  static const _files = MethodChannel('bot.kanto.flutter/files');
  static final _profileName = RegExp(r'^[a-z0-9][a-z0-9-]{0,31}$');
  static final _stores = Expando<Map<(String, String), BrowserRecents>>();

  static BrowserRecents of(KantoBridge bridge, String machine, String profile) {
    final stores = _stores[bridge] ??= {};
    return stores.putIfAbsent(
      (machine, profile),
      () => BrowserRecents._(machine, profile),
    );
  }

  /// Deletes old, backup-eligible history without importing its full URLs.
  static Future<void> purgeOldHistory() async {
    try {
      final path = await _files.invokeMethod<String>('filesDir');
      if (path == null || path.isEmpty) return;
      final name = RegExp(
        r'^browser-recent-[A-Za-z0-9_-]*={0,2}-(?:[a-z0-9][a-z0-9-]{0,31})?\.json(?:\.tmp)?$',
      );
      await for (final entry in Directory(path).list(followLinks: false)) {
        if (entry is File && name.hasMatch(entry.uri.pathSegments.last)) {
          try {
            await entry.delete();
          } on FileSystemException {
            // Continue with the other files even if one cannot be removed.
          }
        }
      }
    } catch (_) {
      // Private app storage may be unavailable.
    }
  }

  final Future<File?> _file;
  late final Future<void> _ready;
  Future<void> _writes = Future.value();
  List<String> _urls = const [];
  List<String> get urls => _urls;

  static Future<File?> _open(String machine, String profile) async {
    if (!_profileName.hasMatch(profile)) return null;
    try {
      final directory = await _files.invokeMethod<String>('noBackupFilesDir');
      if (directory == null || directory.isEmpty) return null;
      final key = base64Url.encode(utf8.encode(machine));
      return File('$directory/browser-recent-$key-$profile.json');
    } catch (_) {
      return null;
    }
  }

  // Paths as well as queries and fragments can contain private IDs or secrets.
  static String? _historyAddress(String url) {
    if (url.length > _urlBytes || utf8.encode(url).length > _urlBytes) {
      return null;
    }
    final uri = Uri.tryParse(url);
    if (uri == null ||
        (uri.scheme != 'http' && uri.scheme != 'https') ||
        uri.host.isEmpty ||
        uri.userInfo.isNotEmpty) {
      return null;
    }
    final origin = uri.origin;
    return utf8.encode(origin).length <= _urlBytes ? origin : null;
  }

  Future<void> _load() async {
    try {
      final file = await _file;
      if (file == null) return;
      final input = await file.open();
      final List<int> bytes;
      try {
        bytes = await input.read(_fileBytes + 1);
      } finally {
        await input.close();
      }
      if (bytes.length > _fileBytes) return;
      final saved = jsonDecode(utf8.decode(bytes));
      if (saved is! List) return;
      final urls = {..._urls};
      for (final entry in saved) {
        if (urls.length >= _limit) break;
        if (entry is! String) continue;
        final url = _historyAddress(entry);
        if (url != null) urls.add(url);
      }
      _urls = urls.toList(growable: false);
      notifyListeners();
    } catch (_) {
      // No recents file yet, or it could not be read.
    }
  }

  void visit(String url, {bool notify = true}) {
    final address = _historyAddress(url);
    if (address == null || _urls.firstOrNull == address) return;
    _urls = [address, ..._urls.where((other) => other != address)]
        .take(_limit)
        .toList(growable: false);
    if (notify) notifyListeners();
    _writes = _writes.then((_) async {
      try {
        await _ready;
        final file = await _file;
        if (file == null) return;
        final bytes = utf8.encode(jsonEncode(_urls));
        if (bytes.length > _fileBytes) return;
        final temp = await File('${file.path}.tmp').writeAsBytes(bytes);
        await temp.rename(file.path);
      } catch (_) {
        // Keep the list for this app session even if it cannot be saved.
      }
    });
  }
}
