import 'package:flutter/widgets.dart';
import 'package:flutter_svg/flutter_svg.dart';

/// The drawer's outline icons: Lucide, as the design mock and the web phone
/// drawer draw them (`components/desktop/sidebar/icons.rs`), at stroke 1.65.
enum SidebarGlyph {
  edit(
    '<path d="M21.174 6.812a1 1 0 0 0-3.986-3.987L3.842 16.174a2 2 0 0 0-.5.83l-1.321 4.352a.5.5 0 0 0 .623.622l4.353-1.32a2 2 0 0 0 .83-.497z"/>'
    '<path d="m15 5 4 4"/>',
  ),
  search('<path d="m21 21-4.34-4.34"/><circle cx="11" cy="11" r="8"/>'),
  calendar(
    '<path d="M8 2v4"/><path d="M16 2v4"/>'
    '<rect width="18" height="18" x="3" y="4" rx="2"/><path d="M3 10h18"/>',
  ),
  folder(
    '<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>',
  ),
  plus('<path d="M5 12h14"/><path d="M12 5v14"/>'),
  settings(
    '<path d="M9.671 4.136a2.34 2.34 0 0 1 4.659 0 2.34 2.34 0 0 0 3.319 1.915 2.34 2.34 0 0 1 2.33 4.033 2.34 2.34 0 0 0 0 3.831 2.34 2.34 0 0 1-2.33 4.033 2.34 2.34 0 0 0-3.319 1.915 2.34 2.34 0 0 1-4.659 0 2.34 2.34 0 0 0-3.32-1.915 2.34 2.34 0 0 1-2.33-4.033 2.34 2.34 0 0 0 0-3.831A2.34 2.34 0 0 1 6.35 6.051a2.34 2.34 0 0 0 3.319-1.915"/>'
    '<circle cx="12" cy="12" r="3"/>',
  ),
  x('<path d="M18 6 6 18"/><path d="m6 6 12 12"/>'),
  back('<path d="m12 19-7-7 7-7"/><path d="M19 12H5"/>'),
  machine(
    '<path d="M18 5a2 2 0 0 1 2 2v8.526a2 2 0 0 0 .212.897l1.068 2.127a1 1 0 0 1-.9 1.45H3.62a1 1 0 0 1-.9-1.45l1.068-2.127A2 2 0 0 0 4 15.526V7a2 2 0 0 1 2-2z"/>'
    '<path d="M20.054 15.987H3.946"/>',
  ),
  updown('<path d="m7 15 5 5 5-5"/><path d="m7 9 5-5 5 5"/>'),
  right('<path d="m9 18 6-6-6-6"/>'),
  chevron('<path d="m6 9 6 6 6-6"/>'),
  error(
    '<circle cx="12" cy="12" r="10"/><path d="M12 8v4"/><path d="M12 16h.01"/>',
  ),
  dashboard(
    '<rect width="7" height="9" x="3" y="3" rx="1"/><rect width="7" height="5" x="14" y="3" rx="1"/>'
    '<rect width="7" height="9" x="14" y="12" rx="1"/><rect width="7" height="5" x="3" y="16" rx="1"/>',
  ),
  usage('<path d="M5 21v-6"/><path d="M12 21V3"/><path d="M19 21V9"/>'),
  trash(
    '<path d="M3 6h18M9 6V4a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v2M5 6l1 14a1 1 0 0 0 1 1h10a1 1 0 0 0 1-1l1-14M10 10v7M14 10v7"/>',
  );

  const SidebarGlyph(this.body);
  final String body;
}

/// One drawer icon, in the surrounding text colour unless [color] is given.
class SidebarIcon extends StatelessWidget {
  const SidebarIcon(this.glyph, {super.key, this.size = 19.8, this.color});

  final SidebarGlyph glyph;
  final double size;
  final Color? color;

  @override
  Widget build(BuildContext context) {
    final ink =
        color ??
        DefaultTextStyle.of(context).style.color ??
        const Color(0xFF000000);
    return SvgPicture.string(
      '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" '
      'stroke="currentColor" stroke-width="1.65" stroke-linecap="round" '
      'stroke-linejoin="round">${glyph.body}</svg>',
      width: size,
      height: size,
      theme: SvgTheme(currentColor: ink),
    );
  }
}
