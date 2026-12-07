import 'dart:typed_data';

import 'package:file_picker/file_picker.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/bridge.dart';
import 'package:kanto/src/rust/api.dart';

void main() {
  test('dismissed save does not return a saved file', () async {
    final picker = FilePickerPlatform.instance;
    addTearDown(() => FilePickerPlatform.instance = picker);
    FilePickerPlatform.instance = _DismissedPicker();

    final result = await saveUsageExport(
      PhoneUsageExport(
        name: 'kanto-usage.csv',
        mimeType: 'text/csv',
        bytes: Uint8List.fromList([42]),
      ),
    );
    expect(result, isNull);
  });
}

class _DismissedPicker extends FilePickerPlatform {
  @override
  Future<Uri?> saveFile({
    required String fileName,
    required Uint8List bytes,
    required String mimeType,
    String? dialogTitle,
    String? initialDirectory,
    void Function(FilePickerStatus)? onFileSaving,
    WindowsOptions windowsOptions = const WindowsOptions(),
    LinuxOptions linuxOptions = const LinuxOptions(),
    WebOptions webOptions = const WebOptions(),
  }) async {
    expect(fileName, 'kanto-usage.csv');
    expect(mimeType, 'text/csv');
    expect(bytes, [42]);
    return null;
  }
}
