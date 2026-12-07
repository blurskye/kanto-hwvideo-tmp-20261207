import 'package:flutter/widgets.dart';
import 'package:flutter_svg/flutter_svg.dart';

/// The web app's icons, drawn from the same path data with the same viewBox,
/// stroke width and caps (`components/shared/icons.rs`, the attachment sheet and
/// the transcript icons), so each glyph matches the web.
class WebIcon extends StatelessWidget {
  const WebIcon.menu({super.key, this.size = 24})
    : _body = '<path d="M5 7h14"/><path d="M5 12h14"/><path d="M5 17h14"/>',
      _filled = false,
      _stroke = 2;

  const WebIcon.panel({super.key, this.size = 16})
    : _body =
          '<rect x="3" y="3" width="18" height="18" rx="2" ry="2"/>'
          '<line x1="9" y1="3" x2="9" y2="21"/>',
      _filled = false,
      _stroke = 2;

  const WebIcon.sidebarRight({super.key, this.size = 13})
    : _body =
          '<rect x="3" y="3" width="18" height="18" rx="2"/><path d="M15 3v18"/>',
      _filled = false,
      _stroke = 2;

  const WebIcon.phoneTerminal({super.key, this.size = 14})
    : _body = '<path d="m4 5 6 7-6 7m9 0h7"/>',
      _filled = false,
      _stroke = 1.5;

  const WebIcon.chevronDown({super.key, this.size = 12})
    : _body = '<path d="m6 9 6 6 6-6"/>',
      _filled = false,
      _stroke = 1.5;

  const WebIcon.code({super.key, this.size = 18})
    : _body = '<path d="m16 18 6-6-6-6M8 6l-6 6 6 6"/>',
      _filled = false,
      _stroke = 1.65;

  const WebIcon.plus({super.key, this.size = 20})
    : _body = '<path d="M12 5V19M5 12H19"/>',
      _filled = false,
      _stroke = 2;

  const WebIcon.loaderArc({super.key, this.size = 13})
    : _body = '<path d="M12 2a10 10 0 1 1-10 10"/>',
      _stroke = 2,
      _filled = false;

  const WebIcon.paperPlane({super.key, this.size = 20})
    : _body = '<path d="m22 2-7 20-4-9-9-4 20-7zM22 2 11 13"/>',
      _stroke = 1.7,
      _filled = false;

  const WebIcon.restore({super.key, this.size = 20})
    : _body = '<path d="M3 3v6h6M3 9a9 9 0 1 1 0 6"/>',
      _stroke = 1.7,
      _filled = false;

  const WebIcon.send({super.key, this.size = 20})
    : _body = '<path d="M12 4L12 20M12 4L6 10M12 4L18 10"/>',
      _filled = false,
      _stroke = 2;

  /// Stop while a run is active: a filled square.
  const WebIcon.stop({super.key, this.size = 18})
    : _body = '<rect x="7" y="7" width="10" height="10" rx="1.5"/>',
      _filled = true,
      _stroke = 0;

  const WebIcon.mic({super.key, this.size = 20})
    : _body =
          '<path d="M9 5a3 3 0 0 1 3-3h0a3 3 0 0 1 3 3v5a3 3 0 0 1-3 3h0a3 3 0 0 1-3-3z"/>'
          '<path d="M5 10a7 7 0 0 0 14 0M8 21h8m-4-4v4"/>',
      _filled = false,
      _stroke = 2;

  /// The chevron for a closed group.
  const WebIcon.chevronRight({super.key, this.size = 16})
    : _body = '<path d="m9 6 6 6-6 6"/>',
      _filled = false,
      _stroke = 2;

  /// A bot (never an agent: agents have no picture or icon of their own).
  const WebIcon.bot({super.key, this.size = 15})
    : _body =
          '<rect x="4" y="7" width="16" height="12" rx="3"/>'
          '<path d="M9 7V4h6v3"/>'
          '<circle cx="9" cy="13" r="1"/><circle cx="15" cy="13" r="1"/>'
          '<path d="M10 17h4"/>',
      _filled = false,
      _stroke = 2;

  /// Copy a message.
  const WebIcon.copy({super.key, this.size = 16})
    : _body =
          '<rect x="8" y="8" width="11" height="11" rx="2"/>'
          '<path d="M16 8V6a2 2 0 0 0-2-2H6a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2h2"/>',
      _filled = false,
      _stroke = 2;

  /// Tool icons by kind: a file being read, an edit, a command, a search.
  const WebIcon.checks({super.key, this.size = 15})
    : _body = '<path d="M18 6 7 17l-5-5"/><path d="m22 10-7.5 7.5L13 16"/>',
      _filled = false,
      _stroke = 2;

  const WebIcon.toolRead({super.key, this.size = 16})
    : _body =
          '<path d="M14 2H6a2 2 0 0 0-2 2v16h16V8z"/><path d="M14 2v6h6"/>'
          '<path d="M8 12h8"/><path d="M8 16h5"/>',
      _filled = false,
      _stroke = 2;

  const WebIcon.toolEdit({super.key, this.size = 16})
    : _body = '<path d="m16 3 5 5-12 12H4v-5z"/><path d="M13 6l5 5"/>',
      _filled = false,
      _stroke = 2;

  const WebIcon.toolCommand({super.key, this.size = 16})
    : _body = '<path d="m4 5 6 7-6 7"/><path d="M13 19h7"/>',
      _filled = false,
      _stroke = 2;

  const WebIcon.toolSearch({super.key, this.size = 16})
    : _body =
          '<path d="M21 21l-5-5"/>'
          '<path d="M18 10a8 8 0 1 1-16 0 8 8 0 0 1 16 0"/>',
      _filled = false,
      _stroke = 2;

  const WebIcon.search({super.key, this.size = 20})
    : _body = '<circle cx="11" cy="11" r="8"/><path d="M21 21l-4.35-4.35"/>',
      _filled = false,
      _stroke = 2;

  /// The folder glyph for projects.
  const WebIcon.folder({super.key, this.size = 17})
    : _body =
          '<path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z"/>',
      _filled = false,
      _stroke = 2;

  /// The speech bubble of the Chats tab.
  const WebIcon.chat({super.key, this.size = 17})
    : _body =
          '<path d="M20 12a7.5 7.5 0 0 1-10.9 6.7L5 20l1.3-4.1A7.5 7.5 0 1 1 20 12Z"/>',
      _filled = false,
      _stroke = 1.7;

  const WebIcon.back({super.key, this.size = 16})
    : _body = '<path d="M19 12H5m7 7-7-7 7-7"/>',
      _filled = false,
      _stroke = 1.65;

  const WebIcon.keyboard({super.key, this.size = 16})
    : _body =
          '<rect x="2" y="6" width="20" height="12" rx="2"/><path d="M6 10h.01M10 10h.01M14 10h.01M18 10h.01M8 14h8"/>',
      _filled = false,
      _stroke = 2;

  const WebIcon.file({super.key, this.size = 16})
    : _body =
          '<path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><path d="M14 2v6h6"/>',
      _filled = false,
      _stroke = 2;

  const WebIcon.fileText({super.key, this.size = 17})
    : _body =
          '<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/><path d="M10 9H8"/><path d="M16 13H8"/><path d="M16 17H8"/>',
      _filled = false,
      _stroke = 2;

  const WebIcon.arrowUpRight({super.key, this.size = 14})
    : _body = '<path d="M7 7h10v10"/><path d="M7 17 17 7"/>',
      _filled = false,
      _stroke = 2;

  const WebIcon.check({super.key, this.size = 16})
    : _body = '<path d="m5 12 4 4L19 6"/>',
      _filled = false,
      _stroke = 2;

  const WebIcon.close({super.key, this.size = 12})
    : _body = '<path d="m6 6 12 12M6 18 18 6"/>',
      _filled = false,
      _stroke = 1.5;

  const WebIcon.fileCode({super.key, this.size = 13})
    : _body =
          '<path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><path d="M14 2v6h6m-10 4-2 2 2 2m4-4 2 2-2 2"/>',
      _filled = false,
      _stroke = 1.65;

  const WebIcon.branch({super.key, this.size = 16})
    : _body =
          '<path d="M6 3v12m0-6c6 0 12 0 12-6"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="3" r="3"/>',
      _filled = false,
      _stroke = 2;

  final double size;
  final String _body;
  final bool _filled;
  final double _stroke;

  @override
  Widget build(BuildContext context) {
    final color =
        DefaultTextStyle.of(context).style.color ?? const Color(0xFF000000);
    final paint = _filled
        ? 'fill="currentColor" stroke="none"'
        : 'fill="none" stroke="currentColor" stroke-width="$_stroke" '
              'stroke-linecap="round" stroke-linejoin="round"';
    return SvgPicture.string(
      '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" $paint>$_body</svg>',
      width: size,
      height: size,
      theme: SvgTheme(currentColor: color),
    );
  }
}
