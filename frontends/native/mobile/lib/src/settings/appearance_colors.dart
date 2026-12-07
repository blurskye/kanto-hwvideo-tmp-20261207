import 'dart:math' as math;

import 'package:flutter/material.dart';

const paletteNames = ['Kanto', 'Ocean', 'Grove', 'Ember', 'Iris', 'Rose'];
const paletteLight = [
  0x2f80ed,
  0x0a84c6,
  0x1f8a5b,
  0xc8571f,
  0x7a4fd6,
  0xc9356f,
];
const paletteDark = [
  0x2f80ed,
  0x4db7e8,
  0x4cc38a,
  0xf08a4b,
  0xa98bf0,
  0xef6fa0,
];
Color paletteAccent(int? palette, bool dark) =>
    Color(0xff000000 | (dark ? paletteDark : paletteLight)[palette ?? 0]);

/// The web's OKLCH surface tints converted to sRGB for Flutter.
Color paletteSurface(int palette, double lightness) {
  final hue = [0, 235, 160, 45, 295, 355][palette] * math.pi / 180;
  final chroma = [0.0, .025, .02, .02, .025, .025][palette];
  final a = chroma * math.cos(hue);
  final b = chroma * math.sin(hue);
  double cube(double v) => v * v * v;
  final l = cube(lightness + .3963377774 * a + .2158037573 * b);
  final m = cube(lightness - .1055613458 * a - .0638541728 * b);
  final s = cube(lightness - .0894841775 * a - 1.291485548 * b);
  int channel(double v) =>
      ((v <= .0031308 ? 12.92 * v : 1.055 * math.pow(v, 1 / 2.4) - .055) * 255)
          .round()
          .clamp(0, 255);
  return Color.fromARGB(
    255,
    channel(4.0767416621 * l - 3.3077115913 * m + .2309699292 * s),
    channel(-1.2684380046 * l + 2.6097574011 * m - .3413193965 * s),
    channel(-.0041960863 * l - .7034186147 * m + 1.707614701 * s),
  );
}
