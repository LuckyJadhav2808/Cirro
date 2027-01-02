import 'dart:async';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:open_filex/open_filex.dart';

import '../core/core.dart';
import '../l10n.dart';
import '../state.dart';

extension Tr on BuildContext {
  String tr(String key) =>
      translate(Localizations.localeOf(this).languageCode, key);
}

String formatBytes(num bytes) {
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  var value = bytes.toDouble();
  var unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit++;
  }
  return '${value.toStringAsFixed(unit == 0 || value >= 100 ? 0 : 1)} ${units[unit]}';
}

String formatDate(num seconds) {
  final d = DateTime.fromMillisecondsSinceEpoch(seconds.toInt() * 1000);
  String two(int n) => n.toString().padLeft(2, '0');
  return '${d.year}-${two(d.month)}-${two(d.day)} ${two(d.hour)}:${two(d.minute)}';
}

String formatEta(int seconds) {
  if (seconds >= 3600) return '${seconds ~/ 3600}h ${(seconds % 3600) ~/ 60}m';
  if (seconds >= 60) return '${seconds ~/ 60}m ${seconds % 60}s';
  return '${seconds}s';
}

String errorText(BuildContext context, Object error) {
  if (error is CoreException) {
    final key = 'e_${error.code}';
    if (strings.containsKey(key)) {
      final wait = error.retryAfter == null
          ? ''
          : ' (${formatEta(error.retryAfter!)})';
      return '${context.tr(key)}$wait';
    }
    return error.message;
  }
  return error.toString();
}

void toast(BuildContext context, String message, {SnackBarAction? action}) {
  ScaffoldMessenger.of(context)
    ..hideCurrentSnackBar()
    ..showSnackBar(SnackBar(content: Text(message), action: action));
}

/// Run an action and show any failure in plain words.
Future<bool> guard(BuildContext context, Future<void> Function() action) async {
  try {
    await action();
    return true;
  } catch (error) {
    if (context.mounted) toast(context, errorText(context, error));
    return false;
  }
}

Future<bool> confirm(BuildContext context, String title, String body) async {
  return await showDialog<bool>(
        context: context,
        builder: (context) => AlertDialog(
          title: Text(title),
          content: Text(body),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(context, false),
              child: Text(context.tr('cancel')),
            ),
            FilledButton(
              onPressed: () => Navigator.pop(context, true),
              child: Text(context.tr('ok')),
            ),
          ],
        ),
      ) ??
      false;
}

Future<String?> prompt(
  BuildContext context,
  String title, {
  String initial = '',
  String? body,
  bool secret = false,
}) {
  return showDialog<String>(
    context: context,
    builder: (_) =>
        _Prompt(title: title, initial: initial, body: body, secret: secret),
  );
}

class _Prompt extends StatefulWidget {
  const _Prompt({
    required this.title,
    required this.initial,
    this.body,
    required this.secret,
  });

  final String title;
  final String initial;
  final String? body;
  final bool secret;

  @override
  State<_Prompt> createState() => _PromptState();
}

class _PromptState extends State<_Prompt> {
  late final controller = TextEditingController(text: widget.initial);

  @override
  void dispose() {
    controller.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => AlertDialog(
    title: Text(widget.title),
    content: Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        if (widget.body != null) ...[
          Text(widget.body!),
          const SizedBox(height: 12),
        ],
        TextField(
          controller: controller,
          autofocus: true,
          obscureText: widget.secret,
          onSubmitted: (v) => Navigator.pop(context, v),
        ),
      ],
    ),
    actions: [
      TextButton(
        onPressed: () => Navigator.pop(context),
        child: Text(context.tr('cancel')),
      ),
      FilledButton(
        onPressed: () => Navigator.pop(context, controller.text),
        child: Text(context.tr('ok')),
      ),
    ],
  );
}

IconData iconFor(Map<String, dynamic> item) {
  if (item['dir'] == true) return Icons.folder_rounded;
  final ext = (item['name'] as String).split('.').last.toLowerCase();
  return switch (ext) {
    'jpg' ||
    'jpeg' ||
    'png' ||
    'gif' ||
    'webp' ||
    'heic' ||
    'bmp' ||
    'svg' => Icons.image_outlined,
    'mp4' || 'mkv' || 'mov' || 'avi' || 'webm' || 'm4v' => Icons.movie_outlined,
    'mp3' ||
    'm4a' ||
    'flac' ||
    'wav' ||
    'ogg' ||
    'opus' ||
    'aac' => Icons.music_note_outlined,
    'pdf' => Icons.picture_as_pdf_outlined,
    'zip' || 'rar' || '7z' || 'tar' || 'gz' => Icons.folder_zip_outlined,
    'doc' ||
    'docx' ||
    'odt' ||
    'txt' ||
    'md' ||
    'epub' => Icons.description_outlined,
    'xls' || 'xlsx' || 'ods' || 'csv' => Icons.table_chart_outlined,
    _ => Icons.insert_drive_file_outlined,
  };
}

/// Centered narrow column used by onboarding and sign-in.
class Panel extends StatelessWidget {
  const Panel({super.key, required this.children});

  final List<Widget> children;

  @override
  Widget build(BuildContext context) => Center(
    child: SingleChildScrollView(
      padding: const EdgeInsets.all(24),
      child: ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 420),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: children,
        ),
      ),
    ),
  );
}

/// Crisp geometric Cirro brand mark matching `public/logo.svg`.
class CirroMark extends StatelessWidget {
  const CirroMark({super.key, this.size = 64});

  final double size;

  @override
  Widget build(BuildContext context) => SizedBox(
    width: size,
    height: size,
    child: CustomPaint(painter: _CirroMarkPainter()),
  );
}

class _CirroMarkPainter extends CustomPainter {
  @override
  void paint(Canvas canvas, Size size) {
    final s = size.width / 64.0;
    final bgRect = RRect.fromRectAndRadius(
      Rect.fromLTWH(2 * s, 2 * s, 60 * s, 60 * s),
      Radius.circular(15 * s),
    );
    final bgPaint = Paint()
      ..shader = const LinearGradient(
        begin: Alignment.topLeft,
        end: Alignment.bottomRight,
        colors: [Color(0xFF1D4ED8), Color(0xFF2563EB), Color(0xFF3B82F6)],
      ).createShader(Rect.fromLTWH(0, 0, size.width, size.height));
    canvas.drawRRect(bgRect, bgPaint);

    // Top strata capsule (ice white)
    canvas.drawRRect(
      RRect.fromRectAndRadius(
        Rect.fromLTWH(14 * s, 16 * s, 26 * s, 9 * s),
        Radius.circular(4.5 * s),
      ),
      Paint()..color = const Color(0xF2EFF6FF),
    );
    // Middle strata capsule (crisp white)
    canvas.drawRRect(
      RRect.fromRectAndRadius(
        Rect.fromLTWH(14 * s, 28.5 * s, 36 * s, 9 * s),
        Radius.circular(4.5 * s),
      ),
      Paint()..color = Colors.white,
    );
    // Amber vault indicator dot
    canvas.drawCircle(
      Offset(44 * s, 33 * s),
      2.6 * s,
      Paint()..color = const Color(0xFFF59E0B),
    );
    // Bottom strata capsule (soft sky)
    canvas.drawRRect(
      RRect.fromRectAndRadius(
        Rect.fromLTWH(21 * s, 41 * s, 29 * s, 9 * s),
        Radius.circular(4.5 * s),
      ),
      Paint()..color = const Color(0xEBDBEAFE),
    );
  }

  @override
  bool shouldRepaint(covariant CustomPainter oldDelegate) => false;
}

/// Injected at build time by CI (`--dart-define=APP_VERSION=...`).
const appVersion = String.fromEnvironment('APP_VERSION', defaultValue: '1.0.0');

bool _updateCheckedThisLaunch = false;

/// Run a quiet, one-time startup update check using a [BuildContext] inside MaterialApp.
void scheduleStartupUpdateCheck(BuildContext context, AppState state) {
  if (_updateCheckedThisLaunch || !state.device) return;
  _updateCheckedThisLaunch = true;
  WidgetsBinding.instance.addPostFrameCallback((_) {
    if (context.mounted) {
      checkForAppUpdate(context, state, silent: true);
    }
  });
}

/// Check GitHub Releases for a newer version without requiring sign-in.
/// When [silent] is true, only prompts if a newer stable release exists.
Future<void> checkForAppUpdate(
  BuildContext context,
  AppState state, {
  bool silent = false,
}) async {
  Future<void> run() async {
    final result = await state.core.call('app.checkUpdate', {
      'version': appVersion,
      'platform': Platform.operatingSystem,
    }) as Json;
    if (!context.mounted) return;
    if (result['updateAvailable'] != true) {
      if (silent) return;
      final reason = result['reason'] as String?;
      final key = reason == 'no_releases' || reason == 'no_stable_release'
          ? 'noReleases'
          : 'upToDate';
      toast(context, context.tr(key));
      return;
    }
    final latest = result['latestVersion'] as String? ?? '';
    final assetName = result['assetName'] as String?;
    final downloadUrl = result['downloadUrl'] as String?;
    final url =
        (downloadUrl ?? result['releaseUrl']) as String? ?? '';
    final sha = result['sha256'] as String?;
    final notes = result['notes'] as String?;
    var busy = false;
    var dlBytes = 0;
    var dlTotal = 0;
    double dlSpeedBps = 0;
    DateTime? dlStartedAt;
    Timer? pollTimer;
    String? savedPath;
    String? dlError;
    await showDialog<void>(
      context: context,
      barrierDismissible: false,
      builder: (context) => StatefulBuilder(
        builder: (context, set) => AlertDialog(
          title: Text(
            '${context.tr('updateAvailable')}: v$appVersion → $latest',
          ),
          content: SingleChildScrollView(
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                if (notes != null && notes.isNotEmpty) ...[
                  Text(notes),
                  const SizedBox(height: 12),
                ],
                if (savedPath != null) ...[
                  Text(
                    context.tr(
                      Platform.isLinux ? 'extractHint' : 'updateReady',
                    ),
                    style: const TextStyle(fontWeight: FontWeight.w600),
                  ),
                  const SizedBox(height: 4),
                  SelectableText(
                    savedPath!,
                    style: const TextStyle(fontFamily: 'monospace', fontSize: 12),
                  ),
                ] else if (url.isNotEmpty)
                  SelectableText(url),
                if (sha != null) ...[
                  const SizedBox(height: 8),
                  SelectableText(
                    'SHA-256: $sha',
                    style: const TextStyle(fontFamily: 'monospace', fontSize: 12),
                  ),
                ],
                if (busy) ...[
                  const SizedBox(height: 12),
                  LinearProgressIndicator(
                    value: dlTotal > 0 ? (dlBytes / dlTotal).clamp(0.0, 1.0) : null,
                  ),
                  const SizedBox(height: 6),
                  Text(
                    dlTotal > 0
                        ? '${formatBytes(dlBytes)} / ${formatBytes(dlTotal)} (${((dlBytes / dlTotal) * 100).clamp(0, 100).toStringAsFixed(0)}%)${dlSpeedBps > 0 ? ' • ${formatBytes(dlSpeedBps)}/s' : ''}'
                        : dlBytes > 0
                        ? '${formatBytes(dlBytes)}${dlSpeedBps > 0 ? ' • ${formatBytes(dlSpeedBps)}/s' : ''}'
                        : context.tr('downloadingUpdate'),
                    style: const TextStyle(
                      fontFeatures: [FontFeature.tabularFigures()],
                    ),
                  ),
                ],
                if (dlError != null) ...[
                  const SizedBox(height: 8),
                  Text(
                    dlError!,
                    style: TextStyle(color: Theme.of(context).colorScheme.error),
                  ),
                ],
              ],
            ),
          ),
          actions: [
            if (savedPath == null && url.isNotEmpty)
              TextButton(
                onPressed: busy
                    ? null
                    : () => Clipboard.setData(ClipboardData(text: url)),
                child: Text(context.tr('copyKey')),
              ),
            TextButton(
              onPressed: busy ? null : () => Navigator.pop(context),
              child: Text(context.tr('ok')),
            ),
            if (savedPath != null)
              FilledButton(
                onPressed: () async {
                  final path = savedPath!;
                  if (Platform.isWindows) {
                    set(() {
                      busy = true;
                      dlError = null;
                    });
                    try {
                      final exe = File(Platform.resolvedExecutable);
                      final exeName = exe.uri.pathSegments.last;
                      await state.core.call('app.applyUpdate', {
                        'path': path,
                        'targetDir': exe.parent.path,
                        'exeName': exeName,
                      });
                      exit(0);
                    } catch (e) {
                      if (context.mounted) {
                        set(() {
                          busy = false;
                          dlError = errorText(context, e);
                        });
                      }
                    }
                  } else {
                    Navigator.pop(context);
                    OpenFilex.open(path);
                  }
                },
                child: Text(
                  context.tr(
                    Platform.isWindows ? 'installRestart' : 'installNow',
                  ),
                ),
              )
            else if (downloadUrl != null && assetName != null)
              FilledButton(
                onPressed: busy
                    ? null
                    : () async {
                        dlBytes = 0;
                        dlTotal = 0;
                        dlSpeedBps = 0;
                        dlStartedAt = DateTime.now();
                        set(() {
                          busy = true;
                          dlError = null;
                        });
                        pollTimer?.cancel();
                        pollTimer = Timer.periodic(
                          const Duration(milliseconds: 250),
                          (_) async {
                            if (!context.mounted) {
                              pollTimer?.cancel();
                              return;
                            }
                            try {
                              final p = await state.core.call(
                                'app.updateProgress',
                                const {},
                              ) as Json;
                              final got = (p['downloaded'] as num?)?.toInt() ?? 0;
                              final tot = (p['total'] as num?)?.toInt() ?? 0;
                              final elapsed =
                                  DateTime.now().difference(dlStartedAt!).inMilliseconds /
                                  1000.0;
                              if (context.mounted && busy) {
                                set(() {
                                  dlBytes = got;
                                  dlTotal = tot;
                                  dlSpeedBps = elapsed > 0.2 ? got / elapsed : 0;
                                });
                              }
                            } catch (_) {}
                          },
                        );
                        try {
                          final dl = await state.core.call(
                            'app.downloadUpdate',
                            {
                              'url': downloadUrl,
                              'assetName': assetName,
                              if (sha != null) 'sha256': sha,
                            },
                          ) as Json;
                          if (context.mounted) {
                            set(() {
                              busy = false;
                              savedPath = dl['path'] as String?;
                            });
                          }
                        } catch (e) {
                          if (context.mounted) {
                            set(() {
                              busy = false;
                              dlError = errorText(context, e);
                            });
                          }
                        } finally {
                          pollTimer?.cancel();
                        }
                      },
                child: Text(context.tr('downloadUpdate')),
              ),
          ],
        ),
      ),
    );
    pollTimer?.cancel();
  }

  if (silent) {
    try {
      await run();
    } catch (_) {
      // Quiet startup checks must never disturb or block app launch.
    }
  } else {
    await guard(context, run);
  }
}
