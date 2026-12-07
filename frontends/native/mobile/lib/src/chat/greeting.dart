import 'package:flutter/material.dart';

import '../bot_avatar.dart';
import '../color_tokens.dart';
import '../rust/api.dart' as api;

/// Ways to start a bot's own chat, as the mock offers them.
const botStarters = [
  'What can you do for me?',
  'What do you know about me?',
  'Check in with me every morning',
];

/// What a bot does in a line: its tag, else its instructions' first line.
String botTagline(api.BotInfo bot) {
  final tag = bot.tag.trim();
  if (tag.isNotEmpty) return tag;
  final first = bot.instructions.split('\n').first.trim();
  return first.isEmpty ? 'Your bot' : first;
}

/// The empty chat, centred in the chat layer. A bot's own chat shows its face,
/// name and what it does, then a few ways to start; any other chat asks what's
/// next in its project. When the space is shorter than the greeting, as with
/// the keyboard open, it scrolls instead of overflowing.
class Greeting extends StatelessWidget {
  const Greeting({
    super.key,
    this.hint,
    this.project,
    this.bot,
    this.onStart,
    this.onSkipProject,
  });

  /// A line under the heading when something is missing, such as a connected
  /// model provider.
  final String? hint;

  /// The chat's project, named in the heading.
  final String? project;

  /// The bot of a bot's own chat.
  final api.BotInfo? bot;

  /// Puts a starter in the composer.
  final ValueChanged<String>? onStart;

  /// Starts without the project. Null while the project can't change.
  final VoidCallback? onSkipProject;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    final bot = this.bot;
    final project = this.project;
    final heading = bot != null
        ? _BotIntro(bot: bot, onStart: onStart)
        : Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              Text.rich(
                TextSpan(
                  children: project == null
                      ? const [TextSpan(text: 'What’s on your mind?')]
                      : [
                          const TextSpan(text: 'What’s next in '),
                          TextSpan(
                            text: project,
                            style: const TextStyle(
                              fontWeight: FontWeight.w600,
                            ),
                          ),
                          const TextSpan(text: '?'),
                        ],
                ),
                textAlign: TextAlign.center,
                style: TextStyle(
                  color: colors.textPrimary,
                  fontSize: 25,
                  height: 1.12,
                  letterSpacing: -0.625,
                  fontWeight: FontWeight.w500,
                ),
              ),
              if (project != null) ...[
                const SizedBox(height: 12),
                TextButton(
                  onPressed: onSkipProject,
                  style: TextButton.styleFrom(
                    minimumSize: const Size(0, 44),
                    padding: const EdgeInsets.symmetric(horizontal: 16),
                    shape: const StadiumBorder(),
                    backgroundColor: colors.textPrimary.withValues(alpha: .06),
                    foregroundColor: colors.textSecondary,
                    disabledForegroundColor: colors.textMuted,
                    textStyle: const TextStyle(
                      fontFamily: 'Phone Sans',
                      fontSize: 14,
                    ),
                  ),
                  child: const Text('or start without a project'),
                ),
              ],
            ],
          );
    return LayoutBuilder(
      builder: (context, constraints) => SingleChildScrollView(
        child: ConstrainedBox(
          constraints: BoxConstraints(minHeight: constraints.maxHeight),
          child: Center(
            child: Padding(
              padding: const EdgeInsets.symmetric(horizontal: 24, vertical: 32),
              child: ConstrainedBox(
                constraints: const BoxConstraints(maxWidth: 340),
                child: Column(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    heading,
                    if (hint != null) ...[
                      const SizedBox(height: 12),
                      ConstrainedBox(
                        constraints: const BoxConstraints(maxWidth: 275),
                        child: Text(
                          hint!,
                          textAlign: TextAlign.center,
                          style: TextStyle(
                            color: colors.textMuted,
                            fontSize: 13,
                            height: 20 / 13,
                          ),
                        ),
                      ),
                    ],
                  ],
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
}

class _BotIntro extends StatelessWidget {
  const _BotIntro({required this.bot, required this.onStart});

  final api.BotInfo bot;
  final ValueChanged<String>? onStart;

  @override
  Widget build(BuildContext context) {
    final colors = KantoColors.of(context);
    return Column(
      mainAxisSize: MainAxisSize.min,
      children: [
        BotAvatar(seed: faceSeed(bot), picture: bot.icon, size: 64),
        const SizedBox(height: 12),
        Text(
          bot.name,
          textAlign: TextAlign.center,
          style: TextStyle(
            color: colors.textPrimary,
            fontSize: 22,
            fontWeight: FontWeight.w600,
            letterSpacing: -0.44,
          ),
        ),
        const SizedBox(height: 6),
        Text(
          botTagline(bot),
          textAlign: TextAlign.center,
          style: TextStyle(color: colors.textMuted, fontSize: 14),
        ),
        const SizedBox(height: 20),
        Wrap(
          alignment: WrapAlignment.center,
          spacing: 8,
          runSpacing: 8,
          children: [
            for (final text in botStarters)
              OutlinedButton(
                onPressed: onStart == null ? null : () => onStart!(text),
                style: OutlinedButton.styleFrom(
                  minimumSize: const Size(0, 44),
                  padding: const EdgeInsets.symmetric(horizontal: 14),
                  shape: const StadiumBorder(),
                  side: BorderSide(color: colors.border),
                  backgroundColor: colors.raised,
                  foregroundColor: colors.textSecondary,
                  textStyle: const TextStyle(
                    fontFamily: 'Phone Sans',
                    fontSize: 13,
                  ),
                ),
                child: Text(text),
              ),
          ],
        ),
      ],
    );
  }
}
