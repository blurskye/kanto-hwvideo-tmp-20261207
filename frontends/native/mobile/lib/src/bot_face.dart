/// A bot's generated face: which silhouette, eyes and colour a seed draws.
/// A Dart port of `frontends/shared/src/presentation/bot_face.rs`; the same
/// `bot_face/vectors.json` pins both, so a seed draws one face everywhere.
library;

/// The body silhouette.
enum FaceShape { squircle, diamond, cloud, blob }

/// The eyes carry the character. Every style is open at rest.
enum EyeStyle { curious, friendly, focused, quirky, calm, chill }

/// One bot's face.
class Face {
  const Face({
    required this.shape,
    required this.color,
    required this.light,
    required this.eyes,
    required this.blinkDelay,
  });

  final FaceShape shape;

  /// Body colour as `0xRRGGBB`.
  final int color;

  /// Light bodies get dark eyes.
  final bool light;
  final EyeStyle eyes;

  /// Seconds before the first blink, so blinks across a list do not line up.
  final double blinkDelay;
}

/// Body and eye pairings that look wrong together; seeds never pick them.
const _leftOut = [
  (FaceShape.diamond, EyeStyle.friendly),
  (FaceShape.diamond, EyeStyle.quirky),
  (FaceShape.cloud, EyeStyle.focused),
];

/// Shape by eye style, minus the left-out pairs, in the mock's order.
final List<(FaceShape, EyeStyle)> looks = [
  for (final shape in FaceShape.values)
    for (final eyes in EyeStyle.values)
      if (!_leftOut.contains((shape, eyes))) (shape, eyes),
];

/// Bright, saturated body colours, in the mock's order: colour and whether it is light.
const palette = <(int, bool)>[
  (0xf7891f, false), // orange
  (0x22c983, false), // emerald
  (0x2f74f0, false), // royal blue
  (0x8b5cf6, false), // violet
  (0xef4f9a, false), // pink
  (0x12b5c4, false), // teal
  (0xf25c4a, false), // coral
  (0xf6c234, true), // sunflower
  (0x8fd448, true), // lime
  (0x5cc8fa, true), // sky
];

/// Mixed into every trait hash. Part of the face format.
const _salt = '/7pz/';

/// `a * b` modulo 2^32, exact without relying on 64-bit wrapping.
int _mul32(int a, int b) {
  final low = a * (b & 0xffff);
  final high = (a * (b >> 16)) & 0xffff;
  return (low + (high << 16)) & 0xffffffff;
}

/// A stable 32-bit hash: FNV-1a over UTF-16 code units, then mixed.
int faceHash(String seed) {
  var value = 0x811c9dc5;
  for (final unit in seed.codeUnits) {
    value ^= unit;
    value = _mul32(value, 0x01000193);
  }
  value ^= value >> 16;
  value = _mul32(value, 0x85ebca6b);
  value ^= value >> 13;
  value = _mul32(value, 0xc2b2ae35);
  return value ^ (value >> 16);
}

/// The face a seed draws. Each trait hashes on its own.
Face botFace(String seed) {
  final base = seed.isEmpty ? 'bot' : seed;
  int pick(String trait, int count) => faceHash('$base$_salt$trait') % count;
  final (shape, eyes) = looks[pick('look', looks.length)];
  final (color, light) = palette[pick('color', palette.length)];
  return Face(
    shape: shape,
    color: color,
    light: light,
    eyes: eyes,
    blinkDelay: pick('blink', 50) / 10,
  );
}

/// Where an idle bot looks, as a fraction of full eye travel.
const glances = <(double, double)>[
  (-0.7, 0.6),
  (0.65, 0.6),
  (0.7, -0.6),
  (-0.6, -0.6),
  (-0.9, 0.05),
  (0.9, 0.0),
];

/// A working bot's one glance: up and aside, thinking it over.
const busyGlance = (0.45, -0.55);

/// Where a bot looks on its own: the busy glance while it works, else one of
/// the six, picked from its seed and moved on by [wander].
(double, double) idleGlance(String look, int wander, bool working) {
  if (working) return busyGlance;
  return glances[(faceHash('$look/glance') + wander) % glances.length];
}

/// How long one bot waits before its next glance: its own 3 to 7 seconds.
Duration glanceWait(String look, int step) {
  final start = faceHash('$look/wander');
  return Duration(milliseconds: 3000 + (start + step * 7919) % 4000);
}

/// How far the next glance moves along the six, never back to the same one.
int glanceJump(String look, int step) =>
    1 + faceHash('$look/$step') % (glances.length - 1);
