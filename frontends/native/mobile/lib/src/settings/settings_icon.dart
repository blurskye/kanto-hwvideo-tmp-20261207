import 'package:flutter/material.dart';
import 'package:flutter_svg/flutter_svg.dart';

/// Path data from the web phone index and SettingsMenuIcon.
class SettingsIcon extends StatelessWidget {
  const SettingsIcon(this.name, {super.key, this.size = 16});
  final String name;
  final double size;

  static const paths = <String, String>{
    'General':
        'M9.7 4.3a2.3 2.3 0 0 1 4.6 0l.2.8.8.5.8-.2a2.3 2.3 0 0 1 2.3 4l-.6.6v1l.6.6a2.3 2.3 0 0 1-2.3 4l-.8-.2-.8.5-.2.8a2.3 2.3 0 0 1-4.6 0l-.2-.8-.8-.5-.8.2a2.3 2.3 0 0 1-2.3-4l.6-.6v-1l-.6-.6a2.3 2.3 0 0 1 2.3-4l.8.2.8-.5.2-.8ZM15 10.5a3 3 0 1 1-6 0 3 3 0 0 1 6 0Z',
    'Appearance':
        'M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2Zm4 0v18',
    'Notifications': 'M18 8a6 6 0 0 0-12 0c0 7-3 7-3 9h18c0-2-3-2-3-9ZM10 21h4',
    'Keyboard shortcuts':
        'M3 6h18v12H3V6Zm4 4h.01M11 10h.01M15 10h.01M19 10h.01M7 14h10',
    'Quota & usage': 'M3 3v18h18M7 16v-4m5 4V9m5 7v-5M7 8l5-4 5 3 4-5',
    'Providers & accounts': 'M8 2v6m8-6v6M5 8h14v4a7 7 0 0 1-14 0V8Zm7 11v3',
    'Pools & models':
        'm12 3 10 5-10 5L2 8l10-5Zm-10 9 10 5 10-5M2 16l10 5 10-5',
    'Model overrides': 'm8 5-7 7 7 7m8-14 7 7-7 7',
    'Agents':
        'M12 20v2M12 2v2M17 20v2M17 2v2M2 12h2M2 17h2M2 7h2M20 12h2M20 17h2M20 7h2M7 20v2M7 2v2M6 4h12a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2ZM9 8h6a1 1 0 0 1 1 1v6a1 1 0 0 1-1 1H9a1 1 0 0 1-1-1V9a1 1 0 0 1 1-1Z',
    'Context & memory':
        'M9 3a3 3 0 0 0-3 3v1a4 4 0 0 0-2 7 4 4 0 0 0 5 6h1V3H9Zm6 0a3 3 0 0 1 3 3v1a4 4 0 0 1 2 7 4 4 0 0 1-5 6h-1V3h1ZM6 7l2 2m-4 5 4-1m10-6-2 2m4 5-4-1',
    'Media & voice': 'M3 3h18v18H3V3Zm4 4h.01M3 16l5-5 4 4 4-6 5 7',
    'Tools & permissions':
        'M14.7 6.3a4 4 0 0 0-5 5L4 17l3 3 5.7-5.7a4 4 0 0 0 5-5l-2.4 2.4-3-3 2.4-2.4Z',
    'Editor & terminal': 'm4 5 6 6-6 6m8 0h8',
    'Extensions & MCP': 'M4 4h6V2h4v2h6v6h2v4h-2v6h-6v2h-4v-2H4v-6H2v-4h2V4Z',
    'Connectors': 'M8 2v6m8-6v6M5 8h14v4a7 7 0 0 1-14 0V8Zm7 11v3',
    'Hooks': 'm13 2-10 12h8l-1 8L21 9h-8l1-7Z',
    'Connected machines': 'M3 3h18v14H3V3Zm9 14v4m-4 0h8',
    'Secrets': 'M14 4a5 5 0 1 1-4 8L3 19v3h3v-3h3v-3l3-3M17 7h.01',
    'Storage & data': 'M4 5h16v6H4V5Zm0 10h16v4H4v-4ZM7 8h.01M7 17h.01',
    'Import & export': 'M12 3v12m-5-5 5 5 5-5M3 15v6h18v-6',
    'About & updates': 'M12 8h.01M11 12h1v5m9-5a9 9 0 1 1-18 0 9 9 0 0 1 18 0Z',
    'file':
        'M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8Zm0 0v6h6M8 13h8M8 17h6',
    'memory':
        'M12 3a4 4 0 0 0-4 4v1a4 4 0 0 0-2 7.5A4 4 0 0 0 10 21h2V3Zm0 5h3a3 3 0 0 1 1 5.8V16a3 3 0 0 1-3 3h-1',
    'database':
        'M4 5c0-4 16-4 16 0v14c0 4-16 4-16 0V5Zm0 0c0 4 16 4 16 0M4 12c0 4 16 4 16 0',
    'play': 'm8 4 12 8-12 8V4Z',
    'send': 'm22 2-7 20-4-9L2 9l20-7Zm0 0L11 13',
    'mic':
        'M12 2a3 3 0 0 0-3 3v7a3 3 0 0 0 6 0V5a3 3 0 0 0-3-3ZM5 10v2a7 7 0 0 0 14 0v-2M12 19v3M8 22h8',
  };

  @override
  Widget build(BuildContext context) => SvgPicture.string(
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="${paths[name] ?? paths['General']}"/></svg>',
    width: size,
    height: size,
    colorFilter: ColorFilter.mode(
      IconTheme.of(context).color ?? Colors.white,
      BlendMode.srcIn,
    ),
  );
}
