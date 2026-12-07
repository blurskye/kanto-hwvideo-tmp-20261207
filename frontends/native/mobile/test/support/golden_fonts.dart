import 'dart:io';

import 'package:flutter/services.dart';

/// Loads the app's own fonts (Inter as Phone Sans, JetBrains Mono as Phone
/// Mono, with their weights) and MaterialIcons for goldens.
Future<void> loadPhoneFonts() async {
  for (final (family, files) in [
    (
      'Phone Sans',
      ['Inter-Regular', 'Inter-Italic', 'Inter-Medium', 'Inter-SemiBold'],
    ),
    (
      'Phone Mono',
      ['JetBrainsMono-Regular', 'JetBrainsMono-Italic', 'JetBrainsMono-Medium'],
    ),
  ]) {
    final loader = FontLoader(family);
    for (final file in files) {
      final bytes = File('assets/fonts/$file.ttf').readAsBytesSync();
      loader.addFont(Future.value(ByteData.sublistView(bytes)));
    }
    await loader.load();
  }
  final icons = FontLoader('MaterialIcons')
    ..addFont(
      Future.value(
        ByteData.sublistView(
          File('test/fonts/MaterialIcons-Regular.otf').readAsBytesSync(),
        ),
      ),
    );
  await icons.load();
}
