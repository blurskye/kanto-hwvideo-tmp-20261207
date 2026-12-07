import 'dart:async';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../bridge.dart';
import '../phone_banner.dart';
import '../rust/api.dart' as api;

/// Download to a private temporary file, then let Android own playback and audio.
/// Closing the loading view cancels the download after the current chunk.
class VideoPreview extends StatefulWidget {
  const VideoPreview({
    super.key,
    required this.bridge,
    required this.machineId,
    required this.file,
  });

  final KantoBridge bridge;
  final String machineId;
  final api.AttachmentInfo file;

  @override
  State<VideoPreview> createState() => _VideoPreviewState();
}

class _VideoPreviewState extends State<VideoPreview> {
  static const _channel = MethodChannel('bot.kanto.flutter/media');
  static final _cacheBudget = BigInt.from(128 * 1024 * 1024);
  static bool _cacheInUse = false;
  bool _failed = false;
  double _progress = 0;
  bool _playing = false;

  bool get _canPreview =>
      widget.file.size > BigInt.zero && widget.file.size <= _cacheBudget;

  @override
  void initState() {
    super.initState();
    if (_canPreview) unawaited(_play());
  }

  Future<void> _play() async {
    if (_cacheInUse) {
      setState(() => _failed = true);
      return;
    }
    _cacheInUse = true;
    setState(() {
      _failed = false;
      _progress = 0;
    });
    String? cache;
    Directory? directory;
    RandomAccessFile? output;
    try {
      cache = await _channel.invokeMethod<String>('cacheDir');
      if (!mounted) return;
      if (cache == null) throw StateError('Video cache unavailable');
      directory = await Directory(cache).createTemp('video-');
      final file = File('${directory.path}/video');
      output = await file.open(mode: FileMode.write);
      final directoryId = await widget.bridge.attachmentDirectory(
        widget.machineId,
        widget.file.id,
      );
      var offset = BigInt.zero;
      while (mounted && offset < widget.file.size) {
        final chunk = await widget.bridge.savedFileChunk(
          widget.machineId,
          directoryId,
          widget.file.id,
          offset,
        );
        if (!mounted) return;
        if (chunk.total != widget.file.size ||
            chunk.bytes.isEmpty ||
            offset + BigInt.from(chunk.bytes.length) > chunk.total) {
          throw StateError('The attachment download was incomplete.');
        }
        await output.writeFrom(chunk.bytes);
        offset += BigInt.from(chunk.bytes.length);
        if (mounted) {
          setState(
            () => _progress = offset.toDouble() / widget.file.size.toDouble(),
          );
        }
      }
      await output.close();
      output = null;
      if (!mounted) return;
      if (ModalRoute.of(context)?.isCurrent != true) {
        setState(() => _failed = true);
        return;
      }
      _playing = true;
      await _channel.invokeMethod<void>('playVideo', {
        'path': file.path,
        'name': widget.file.name,
      });
      _playing = false;
      if (mounted) {
        if (ModalRoute.of(context)?.isCurrent == true) {
          Navigator.pop(context);
        } else {
          setState(() => _failed = true);
        }
      }
    } catch (_) {
      _playing = false;
      _showFailure("Couldn't play the video.");
    } finally {
      try {
        await output?.close();
      } on FileSystemException {
        // Cleanup does not change the playback result.
      }
      try {
        await directory?.delete(recursive: true);
      } on FileSystemException {
        // The temporary directory may already be gone.
      } finally {
        try {
          if (cache != null) {
            await _channel.invokeMethod<void>('releaseCacheDir');
          }
        } catch (_) {
          // The host also releases the cache when it tears down the engine.
        } finally {
          _cacheInUse = false;
        }
      }
    }
  }

  void _showFailure(String message) {
    if (!mounted) return;
    setState(() => _failed = true);
    if (ModalRoute.of(context)?.isCurrent == true) {
      showPhoneBanner(context, message);
    }
  }

  @override
  void dispose() {
    if (_playing) {
      unawaited(
        _channel.invokeMethod<void>('closeVideo').catchError((Object _) {}),
      );
    }
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => Scaffold(
    appBar: AppBar(title: Text(widget.file.name)),
    body: Center(
      child: Padding(
        padding: const EdgeInsets.all(24),
        child: !_canPreview
            ? Text(
                widget.file.size > _cacheBudget
                    ? 'This video is too large to preview.'
                    : 'This video is empty.',
              )
            : _failed
            ? TextButton(
                onPressed: () {
                  if (_failed) unawaited(_play());
                },
                child: const Text('Retry'),
              )
            : CircularProgressIndicator(value: _progress),
      ),
    ),
  );
}
