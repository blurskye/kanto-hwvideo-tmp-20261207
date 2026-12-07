import 'dart:async';
import 'dart:ui' as ui;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../bridge.dart';
import '../color_tokens.dart';
import '../loading_spinner.dart';
import '../phone_banner.dart';
import '../rust/api.dart' as api;
import 'video_preview.dart';

/// Retained uploads stay in the draft until the matching send succeeds.
class AttachedFiles extends StatelessWidget {
  const AttachedFiles({
    super.key,
    required this.files,
    required this.onRemove,
    this.bridge,
    this.machineId,
    this.chatId,
  });

  final List<api.AttachmentInfo> files;
  final void Function(String id) onRemove;
  final KantoBridge? bridge;
  final String? machineId;
  final int? chatId;

  @override
  Widget build(BuildContext context) => SizedBox(
    height: 116,
    child: ListView.separated(
      scrollDirection: Axis.horizontal,
      padding: const EdgeInsets.only(bottom: 12),
      itemCount: files.length,
      separatorBuilder: (_, _) => const SizedBox(width: 8),
      itemBuilder: (_, index) => _AttachmentTile(
        key: ValueKey((machineId, chatId, files[index].id)),
        file: files[index],
        bridge: bridge,
        machineId: machineId,
        chatId: chatId,
        onRemove: () => onRemove(files[index].id),
      ),
    ),
  );
}

/// Restored message files wrap at phone width and cannot be removed.
class SentAttachments extends StatelessWidget {
  const SentAttachments({
    super.key,
    required this.files,
    required this.bridge,
    required this.machineId,
    required this.chatId,
  });

  final List<api.AttachmentInfo> files;
  final KantoBridge bridge;
  final String machineId;
  final int chatId;

  @override
  Widget build(BuildContext context) => Align(
    alignment: Alignment.centerRight,
    child: Wrap(
      alignment: WrapAlignment.end,
      spacing: 8,
      runSpacing: 8,
      children: [
        for (final file in files)
          _AttachmentTile(
            key: ValueKey((machineId, chatId, file.id)),
            file: file,
            bridge: bridge,
            machineId: machineId,
            chatId: chatId,
            onRemove: null,
          ),
      ],
    ),
  );
}

class _AttachmentTile extends StatefulWidget {
  const _AttachmentTile({
    super.key,
    required this.file,
    required this.bridge,
    required this.machineId,
    required this.chatId,
    required this.onRemove,
  });
  final api.AttachmentInfo file;
  final KantoBridge? bridge;
  final String? machineId;
  final int? chatId;
  final VoidCallback? onRemove;

  @override
  State<_AttachmentTile> createState() => _AttachmentTileState();
}

class _AttachmentTileState extends State<_AttachmentTile> {
  ui.Image? _thumbnail;
  Timer? _retry;
  int _generation = 0;
  bool _loading = false;
  bool get _video => widget.file.contentType.startsWith('video/');
  bool get _media => _video || widget.file.contentType.startsWith('image/');
  bool get _canPreview =>
      _media &&
      widget.bridge != null &&
      widget.machineId != null &&
      widget.chatId != null;

  @override
  void initState() {
    super.initState();
    _startThumbnail();
  }

  @override
  void didUpdateWidget(covariant _AttachmentTile oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.bridge != oldWidget.bridge ||
        widget.machineId != oldWidget.machineId ||
        widget.chatId != oldWidget.chatId ||
        widget.file.id != oldWidget.file.id ||
        widget.file.contentType != oldWidget.file.contentType) {
      _thumbnail?.dispose();
      _thumbnail = null;
      _startThumbnail();
    } else if (widget.file.size != oldWidget.file.size) {
      _startThumbnail();
    }
  }

  void _startThumbnail() {
    _retry?.cancel();
    final generation = ++_generation;
    _loading = _canPreview && _thumbnail == null;
    if (_canPreview) unawaited(_load(generation, 0));
  }

  @override
  void dispose() {
    _retry?.cancel();
    _thumbnail?.dispose();
    super.dispose();
  }

  Future<void> _load(int generation, int attempt) async {
    ui.Image? image;
    try {
      image = await _readPreview(
        widget.bridge!,
        widget.machineId!,
        widget.file.id,
        expanded: false,
      );
    } catch (_) {
      // Thumbnails are optional. Leave the last image or the file icon alone.
    }
    if (!mounted || generation != _generation) {
      image?.dispose();
      return;
    }
    if (_loading || image != null) {
      setState(() {
        _loading = false;
        if (image != null) {
          _thumbnail?.dispose();
          _thumbnail = image;
        }
      });
    }
    if (image == null && attempt < 3) {
      _retry = Timer(
        Duration(seconds: 1 << attempt),
        () => unawaited(_load(generation, attempt + 1)),
      );
    }
  }

  Future<void> _preview() async {
    final bridge = widget.bridge!;
    final machineId = widget.machineId!;
    final file = widget.file;
    if (_video) {
      await Navigator.of(context).push<void>(
        MaterialPageRoute(
          fullscreenDialog: true,
          builder: (_) => VideoPreview(
            bridge: bridge,
            machineId: machineId,
            file: file,
          ),
        ),
      );
      return;
    }
    final colors = KantoColors.of(context);
    await showDialog<void>(
      context: context,
      builder: (_) => Dialog.fullscreen(
        backgroundColor: colors.chatCanvas,
        child: _ImagePreview(
          name: file.name,
          read: () => _readPreview(bridge, machineId, file.id),
        ),
      ),
    );
  }

  Icon _mediaIcon(KantoColors colors) => Icon(
    _video ? Icons.play_circle_outline : Icons.insert_drive_file_outlined,
    size: 24,
    color: colors.textSecondary,
  );

  Widget _draftFallback(KantoColors colors) => Padding(
    padding: const EdgeInsets.fromLTRB(10, 22, 10, 8),
    child: Column(
      mainAxisAlignment: MainAxisAlignment.center,
      children: [
        _mediaIcon(colors),
        const SizedBox(height: 6),
        Text(
          widget.file.name,
          maxLines: 2,
          overflow: TextOverflow.ellipsis,
          style: TextStyle(color: colors.textPrimary, fontSize: 11),
        ),
      ],
    ),
  );

  Widget _sent(KantoColors colors) {
    final contents = Container(
      width: 116,
      constraints: const BoxConstraints(minHeight: 92),
      padding: const EdgeInsets.all(8),
      decoration: BoxDecoration(
        color: colors.panel,
        border: Border.all(color: colors.border),
        borderRadius: BorderRadius.circular(12),
      ),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        mainAxisAlignment: MainAxisAlignment.center,
        children: [
          if (_thumbnail != null)
            ClipRRect(
              borderRadius: BorderRadius.circular(6),
              child: Semantics(
                image: true,
                child: RawImage(
                  image: _thumbnail,
                  width: 100,
                  height: 88,
                  fit: BoxFit.cover,
                ),
              ),
            )
          else if (_loading)
            const SizedBox.square(
              dimension: 24,
              child: CircularProgressIndicator(strokeWidth: 2),
            )
          else
            _mediaIcon(colors),
          const SizedBox(height: 6),
          Text(
            widget.file.name,
            style: TextStyle(
              color: colors.textPrimary,
              fontSize: 11,
              height: 1.4,
            ),
          ),
        ],
      ),
    );
    return _canPreview
        ? Semantics(
            label: 'Preview ${widget.file.name}',
            button: true,
            child: InkWell(
              borderRadius: BorderRadius.circular(12),
              onTap: _preview,
              child: contents,
            ),
          )
        : contents;
  }

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    if (widget.onRemove == null) return _sent(colors);
    return Container(
      width: _media ? 128 : 224,
      height: 104,
      clipBehavior: Clip.antiAlias,
      decoration: BoxDecoration(
        color: colors.raised,
        borderRadius: BorderRadius.circular(12),
      ),
      child: Stack(
        children: [
          Positioned.fill(
            child: _media
                ? InkWell(
                    onTap: _canPreview ? _preview : null,
                    child: Semantics(
                      label: 'Preview ${widget.file.name}',
                      button: _canPreview,
                      child: _thumbnail != null
                          ? Semantics(
                              image: true,
                              child: RawImage(
                                image: _thumbnail,
                                fit: BoxFit.cover,
                              ),
                            )
                          : _loading
                          ? const Center(
                              child: SizedBox.square(
                                dimension: 20,
                                child: CircularProgressIndicator(
                                  strokeWidth: 2,
                                ),
                              ),
                            )
                          : _draftFallback(colors),
                    ),
                  )
                : Padding(
                    padding: const EdgeInsets.fromLTRB(12, 14, 32, 14),
                    child: Row(
                      children: [
                        Icon(
                          Icons.insert_drive_file_outlined,
                          size: 24,
                          color: colors.textSecondary,
                        ),
                        const SizedBox(width: 10),
                        Expanded(
                          child: Column(
                            mainAxisAlignment: MainAxisAlignment.center,
                            crossAxisAlignment: CrossAxisAlignment.start,
                            children: [
                              Text(
                                widget.file.name,
                                maxLines: 2,
                                overflow: TextOverflow.ellipsis,
                                style: TextStyle(
                                  color: colors.textPrimary,
                                  fontSize: 13,
                                  height: 18 / 13,
                                ),
                              ),
                              const SizedBox(height: 4),
                              Text(
                                widget.file.sizeLabel,
                                style: TextStyle(
                                  color: colors.textMuted,
                                  fontSize: 11,
                                ),
                              ),
                            ],
                          ),
                        ),
                      ],
                    ),
                  ),
          ),
          if (_video && _thumbnail != null)
            const Positioned.fill(
              child: IgnorePointer(
                child: Center(
                  child: Icon(
                    Icons.play_circle_outline,
                    color: Colors.white,
                    size: 32,
                  ),
                ),
              ),
            ),
          Positioned(
            top: 0,
            right: 0,
            child: IconButton(
              tooltip: 'Remove ${widget.file.name}',
              onPressed: widget.onRemove,
              icon: Container(
                width: 22,
                height: 22,
                decoration: BoxDecoration(
                  color: colors.panel,
                  shape: BoxShape.circle,
                ),
                child: Icon(Icons.close, size: 13, color: colors.textPrimary),
              ),
            ),
          ),
        ],
      ),
    );
  }
}

Future<ui.Image?> _readPreview(
  KantoBridge bridge,
  String machineId,
  String id, {
  bool expanded = true,
}) async {
  final bytes = await bridge.attachmentPreview(machineId, id, expanded);
  if (bytes == null || bytes.isEmpty) return null;
  // The daemon sends a bounded PNG. Display this frame directly so a failed
  // replacement can leave the previous thumbnail intact.
  final codec = await ui.instantiateImageCodec(bytes);
  try {
    return (await codec.getNextFrame()).image;
  } finally {
    codec.dispose();
  }
}

class _ImagePreview extends StatefulWidget {
  const _ImagePreview({required this.name, required this.read});

  final String name;
  final Future<ui.Image?> Function() read;

  @override
  State<_ImagePreview> createState() => _ImagePreviewState();
}

class _ImagePreviewState extends State<_ImagePreview> {
  ui.Image? _image;
  bool _loading = true;

  @override
  void initState() {
    super.initState();
    unawaited(_load());
  }

  Future<void> _load() async {
    ui.Image? image;
    try {
      image = await widget.read();
    } catch (_) {
      // A full preview is user-initiated: offer a retry without raw details.
    }
    if (!mounted) {
      image?.dispose();
      return;
    }
    setState(() {
      _image = image;
      _loading = false;
    });
    if (image == null && ModalRoute.of(context)?.isCurrent == true) {
      showPhoneBanner(context, "Couldn't open the preview.");
    }
  }

  @override
  void dispose() {
    _image?.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => Scaffold(
    appBar: AppBar(
      title: Text(widget.name),
      leading: IconButton(
        tooltip: 'Close preview',
        onPressed: () => Navigator.pop(context),
        icon: const Icon(Icons.close),
      ),
    ),
    body: _loading
        ? const LoadingSpinner('Loading preview')
        : _image == null
        ? Center(
            child: TextButton(
              onPressed: () {
                if (_loading) return;
                setState(() => _loading = true);
                unawaited(_load());
              },
              child: const Text('Retry'),
            ),
          )
        : InteractiveViewer(
            minScale: 0.5,
            maxScale: 8,
            child: Center(
              child: Semantics(
                image: true,
                child: RawImage(image: _image, fit: BoxFit.contain),
              ),
            ),
          ),
  );
}

/// Local bytes for an explicitly pasted Android content URI.
typedef ClipboardFile = ({String name, String mime, Uint8List bytes});
typedef ClipboardFilePaste = ({
  String? text,
  List<ClipboardFile> files,
  String? fileError,
});

Future<ClipboardFilePaste?> readClipboardFiles() async {
  const channel = MethodChannel('bot.kanto.flutter/clipboard_files');
  try {
    final reply = await channel
        .invokeMapMethod<String, Object?>('paste')
        .timeout(const Duration(seconds: 6));
    if (reply == null) return null;
    final files = reply['files'] as List<Object?>? ?? const [];
    return (
      text: reply['text'] as String?,
      fileError: reply['fileError'] as String?,
      files: [
        for (final file in files)
          if (file case {'name': final String name, 'mime': final String mime, 'bytes': final Uint8List bytes})
            (name: name, mime: mime, bytes: bytes),
      ],
    );
  } on MissingPluginException {
    return null;
  } on TimeoutException {
    return null;
  }
}
