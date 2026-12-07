import 'package:flutter/widgets.dart';

import 'sidebar/sidebar_parts.dart' show RunningSpinner;

/// Content on its way, as the web's `Loading`: the one working ring (the
/// mock's spinner.css, [RunningSpinner]) centred where its words would be.
/// [label] is the words it stands for; screen readers hear it as a live status.
class LoadingSpinner extends StatelessWidget {
  const LoadingSpinner(this.label, {super.key, this.inline = false});

  final String label;

  /// Where a value or one line's text goes: the ring alone, no centring box.
  final bool inline;

  @override
  Widget build(BuildContext context) {
    final ring = Semantics(
      container: true,
      liveRegion: true,
      label: label,
      child: const ExcludeSemantics(child: RunningSpinner()),
    );
    if (inline) return ring;
    return ConstrainedBox(
      constraints: const BoxConstraints(minHeight: 44),
      child: Center(child: ring),
    );
  }
}
