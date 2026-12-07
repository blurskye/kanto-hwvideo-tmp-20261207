import 'package:flutter/material.dart';
import 'package:flutter_svg/flutter_svg.dart';

import '../color_tokens.dart';
import '../mock_icons.dart';

/// A provider's mark in a row's icon tile, drawn in the tile's ink. Without
/// a mark it is a plain line icon, never a letter.
class ProviderLogo extends StatelessWidget {
  const ProviderLogo(
    this.svg, {
    super.key,
    this.size = 14.4,
    this.fallback = 'plug',
  });

  final String? svg;
  final double size;

  /// The MockIcon shown when there is no mark.
  final String fallback;

  @override
  Widget build(BuildContext context) {
    final color =
        IconTheme.of(context).color ?? KantoColors.of(context).textSecondary;
    final logo = svg;
    return logo == null
        ? MockIcon(fallback, size: size, color: color)
        : SvgPicture.string(
            logo,
            width: size,
            height: size,
            theme: SvgTheme(currentColor: color),
          );
  }
}
