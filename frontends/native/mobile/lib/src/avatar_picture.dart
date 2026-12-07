import 'dart:convert';
import 'dart:io';
import 'dart:ui' as ui;

import 'package:file_picker/file_picker.dart';
import 'package:flutter/foundation.dart';
import 'package:image/image.dart' as image;

typedef AvatarImagePicker = Future<Uint8List?> Function();

const _maxInputBytes = 4 * 1024 * 1024;
const _maxPixels = 12 * 1024 * 1024;
const _maxEdge = 8192;
const _avatarSize = 128;

typedef _Pixels = ({int width, int height, ByteData rgba});

/// A cancelled selection leaves the editor unchanged. Only bounded raster data
/// crosses the bridge; the selected path never does.
Future<String?> pickAvatarPicture({AvatarImagePicker? picker}) async {
  final bytes = await (picker ?? _pickImage)();
  if (bytes == null) return null;
  if (bytes.isEmpty || bytes.length > _maxInputBytes) {
    throw const FormatException();
  }
  final pixels = await _readPixels(bytes);
  return pixels == null
      ? compute(_fallbackPicture, bytes)
      : compute(_jpegFromPixels, pixels);
}

Future<Uint8List?> _pickImage() async {
  final files = await FilePicker.pickFiles(type: FileType.image);
  if (files.isEmpty) return null;
  final path = files.first.path;
  if (path == null) throw const FormatException();
  final file = await File(path).open();
  try {
    return await file.read(_maxInputBytes + 1);
  } finally {
    await file.close();
  }
}

Future<_Pixels?> _readPixels(Uint8List bytes) async {
  ui.ImmutableBuffer? buffer;
  ui.ImageDescriptor? descriptor;
  ui.Codec? codec;
  ui.Image? decoded;
  try {
    buffer = await ui.ImmutableBuffer.fromUint8List(bytes);
    try {
      descriptor = await ui.ImageDescriptor.encoded(buffer);
    } catch (_) {
      return null;
    }
    if (!_validSize(descriptor.width, descriptor.height)) {
      throw const FormatException();
    }
    codec = await descriptor.instantiateCodec();
    if (codec.frameCount != 1) throw const FormatException();
    decoded = (await codec.getNextFrame()).image;
    final rgba = await decoded.toByteData(
      format: ui.ImageByteFormat.rawStraightRgba,
    );
    if (rgba == null) throw const FormatException();
    return (width: decoded.width, height: decoded.height, rgba: rgba);
  } catch (_) {
    throw const FormatException();
  } finally {
    decoded?.dispose();
    codec?.dispose();
    descriptor?.dispose();
    buffer?.dispose();
  }
}

bool _validSize(int width, int height) =>
    width > 0 &&
    height > 0 &&
    width <= _maxEdge &&
    height <= _maxEdge &&
    width * height <= _maxPixels;

String _fallbackPicture(Uint8List bytes) {
  try {
    final header = ByteData.sublistView(bytes);
    final endian = switch (header.getUint16(0)) {
      0x4949 => Endian.little,
      0x4d4d => Endian.big,
      _ => null,
    };
    if (endian != null && header.getUint16(2, endian) == 42) {
      return _jpegPicture(_readTiff(bytes, header, endian));
    }

    // Only use decoders whose headers can be read without decoding pixels.
    for (final decoder in [image.TgaDecoder(), image.PnmDecoder()]) {
      final info = decoder.startDecode(bytes);
      if (info == null) continue;
      if (!_validSize(info.width, info.height) || decoder.numFrames() != 1) {
        break;
      }
      final source = decoder.decodeFrame(0);
      if (source != null) return _jpegPicture(source);
      break;
    }
  } catch (_) {
    throw const FormatException();
  }
  throw const FormatException();
}

image.Image _readTiff(Uint8List bytes, ByteData header, Endian endian) {
  final directory = header.getUint32(4, endian);
  if (directory < 8) throw const FormatException();
  final firstEntry = directory + 2;
  final nextDirectory = firstEntry + 12 * header.getUint16(directory, endian);
  // Do not follow page or EXIF pointers. A cyclic directory can hang the
  // general TIFF decoder, and only a single image is needed for an avatar.
  if (header.getUint32(nextDirectory, endian) != 0) {
    throw const FormatException();
  }
  var remaining = bytes.length;
  for (var entry = firstEntry; entry < nextDirectory; entry += 12) {
    final type = header.getUint16(entry + 2, endian);
    final size = image.ifdValueTypeSize[type] * header.getUint32(entry + 4, endian);
    if (size <= 4) continue;
    final offset = header.getUint32(entry + 8, endian);
    remaining -= size;
    if (remaining < 0 || offset + size > bytes.length) {
      throw const FormatException();
    }
  }
  final input = image.InputBuffer(bytes, bigEndian: endian == Endian.big);
  final frame = image.TiffImage(
    image.InputBuffer.from(input, offset: directory),
  );
  if (!_validSize(frame.width, frame.height) ||
      !_validSize(frame.tileWidth, frame.tileHeight) ||
      frame.samplesPerPixel < 1 ||
      frame.samplesPerPixel > 5 ||
      frame.bitsPerSample < 1 ||
      frame.bitsPerSample > 32) {
    throw const FormatException();
  }
  final pixels = frame.tilesX * frame.tilesY * frame.tileWidth * frame.tileHeight;
  final stride = frame.samplesPerPixel * ((frame.bitsPerSample + 7) ~/ 8);
  if (pixels > _maxPixels || pixels * stride > _maxPixels * 4) {
    throw const FormatException();
  }
  return switch (frame.compression) {
    image.TiffCompression.none ||
    image.TiffCompression.lzw ||
    image.TiffCompression.packBits => frame.decode(input),
    image.TiffCompression.zip ||
    image.TiffCompression.deflate => _inflateTiff(frame, bytes, endian),
    // Embedded JPEG decoding can bypass the outer image bounds.
    _ => throw const FormatException(),
  };
}

image.Image _inflateTiff(image.TiffImage frame, Uint8List bytes, Endian endian) {
  final offsets = frame.tileOffsets;
  final counts = frame.tileByteCounts;
  final segments = frame.tilesX * frame.tilesY;
  if (offsets == null ||
      counts == null ||
      offsets.length != segments ||
      counts.length != segments ||
      (!frame.tiled && frame.tilesX != 1)) {
    throw const FormatException();
  }
  final rowBits = frame.tileWidth * frame.samplesPerPixel * frame.bitsPerSample;
  final rowBytes = (rowBits + 7) ~/ 8;
  final segmentBytes = rowBytes * frame.tileHeight;
  final raw = Uint8List(segmentBytes * segments);
  final decoder = ZLibDecoder();
  var remaining = bytes.length;
  for (var i = 0; i < segments; i++) {
    final offset = offsets[i];
    final count = counts[i];
    remaining -= count;
    if (offset < 8 ||
        count <= 0 ||
        offset + count > bytes.length ||
        remaining < 0) {
      throw const FormatException();
    }
    final start = i * segmentBytes;
    final sink = _TiffInflateSink(raw, start, start + segmentBytes);
    decoder
        .startChunkedConversion(sink)
        .addSlice(bytes, offset, offset + count, true);
    final rows = frame.tiled || i < segments - 1
        ? frame.tileHeight
        : frame.height - i * frame.tileHeight;
    if (sink.offset - start < rows * rowBytes) throw const FormatException();
    offsets[i] = start;
    counts[i] = sink.offset - start;
  }

  // Reuse image's pixel unpacking, not its unbounded inflate.
  frame.compression = image.TiffCompression.none;
  return frame.decode(image.InputBuffer(raw, bigEndian: endian == Endian.big));
}

class _TiffInflateSink implements Sink<List<int>> {
  _TiffInflateSink(this.bytes, this.offset, this.limit);
  final Uint8List bytes;
  final int limit;
  int offset;

  @override
  void add(List<int> chunk) {
    final end = offset + chunk.length;
    if (end > limit) throw const FormatException();
    bytes.setRange(offset, end, chunk);
    offset = end;
  }

  @override
  void close() {}
}

String _jpegFromPixels(_Pixels pixels) => _jpegPicture(
  image.Image.fromBytes(
    width: pixels.width,
    height: pixels.height,
    bytes: pixels.rgba.buffer,
    bytesOffset: pixels.rgba.offsetInBytes,
    numChannels: 4,
  ),
);

String _jpegPicture(image.Image source) {
  final side = source.width < source.height ? source.width : source.height;
  final square = image.copyCrop(
    source,
    x: (source.width - side) ~/ 2,
    y: (source.height - side) ~/ 2,
    width: side,
    height: side,
  );
  final resized = image.copyResize(
    square,
    width: _avatarSize,
    height: _avatarSize,
    interpolation: image.Interpolation.average,
  );
  final background = image.Image(width: _avatarSize, height: _avatarSize);
  image.fill(background, color: image.ColorRgb8(238, 238, 238));
  image.compositeImage(background, resized);
  for (final quality in [75, 50, 30]) {
    final value =
        'data:image/jpeg;base64,${base64Encode(image.encodeJpg(background, quality: quality))}';
    if (value.length <= 16 * 1024) return value;
  }
  throw const FormatException();
}
