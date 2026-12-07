import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:image/image.dart' as image;
import 'package:kanto/src/avatar_picture.dart';

// One 24×16 RGB page with three zlib-compressed strips (7, 7 and 2 rows).
const _zipTiff =
    'SUkqAAgAAAAKAAABBAABAAAAGAAAAAEBBAABAAAAEAAAAAIBAwADAAAAhgAAAAMBAwABAAAA'
    'CAAAAAYBAwABAAAAAgAAABEBBAADAAAAjAAAABUBAwABAAAAAwAAABYBBAABAAAABwAAABcB'
    'BAADAAAAmAAAABwBAwABAAAAAQAAAAAAAAAIAAgACACkAAAA6gAAADABAABGAAAARgAAAEMA'
    'AAB4nO3MIRJAQAAAwOu6ruu6fl23WfcAXdf167quX7/uAbzDjH3ABipqGlo6eiIDIxMzCysb'
    'O4mDk4tM4eYh/M+nnhe7INageJztzCESQEAAAMDruq7run5dt1n3AF3X9eu6rl+/7gG8w4x9'
    'wAYqahpaOnoiAyMTMwsrGzuJg5OLTOHmIfzPp54XuyDWoHicrcwRAoAwAADA+Tyf53me5x3n'
    'PSDP53mez+d53gPqE90DLhBpSLR09AyMTMwsrGxkdg5OCpWLm4eX8NPzATnaPVM=';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  test(
    'PNG and TIFF photos become centre-cropped 128px JPEGs under 16 KB',
    () async {
      final photo = image.Image(width: 600, height: 400);
      for (final pixel in photo) {
        pixel.setRgb(pixel.x * 255 ~/ 600, pixel.y * 255 ~/ 400, 100);
      }
      for (final bytes in [
        image.encodePng(photo),
        image.encodeTiff(photo),
        base64Decode(_zipTiff),
      ]) {
        final value = (await pickAvatarPicture(picker: () async => bytes))!;
        expect(value, startsWith('data:image/jpeg;base64,'));
        expect(value.length, lessThanOrEqualTo(16 * 1024));
        final result = image.decodeJpg(base64Decode(value.split(',').last))!;
        expect((result.width, result.height), (128, 128));
        expect(result.getPixel(0, 0).r, closeTo(43, 5));
        expect(result.getPixel(127, 127).r, closeTo(211, 5));
      }
    },
  );

  test('cancelling the picker leaves the picture alone', () async {
    expect(await pickAvatarPicture(picker: () async => null), isNull);
  });

  test('non-images are rejected', () async {
    await expectLater(
      pickAvatarPicture(picker: () async => Uint8List.fromList([1, 2, 3])),
      throwsFormatException,
    );
  });
}
