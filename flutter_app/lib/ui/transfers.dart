import 'package:material_ui/material_ui.dart';

import '../state.dart';
import 'common.dart';

class Transfers extends StatelessWidget {
  const Transfers({super.key, required this.state});

  final AppState state;

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    Future<void> control(String action, [int? id]) => guard(context, () async {
      await state.core.call('queue.control', {'action': action, 'id': id});
      await state.tick();
    });
    return ListenableBuilder(
      listenable: state,
      builder: (context, _) => Scaffold(
        appBar: AppBar(
          title: Text(context.tr('transfers')),
          actions: [
            IconButton(
              tooltip: context.tr('pauseAll'),
              icon: const Icon(Icons.pause_rounded),
              onPressed: () => control('pause'),
            ),
            IconButton(
              tooltip: context.tr('resumeAll'),
              icon: const Icon(Icons.play_arrow_rounded),
              onPressed: () => control('resume'),
            ),
            IconButton(
              tooltip: context.tr('clearDone'),
              icon: const Icon(Icons.clear_all_rounded),
              onPressed: () => control('clear'),
            ),
          ],
        ),
        body: Column(
          children: [
            if (state.held)
              MaterialBanner(
                content: Text(context.tr('held')),
                actions: const [SizedBox()],
              ),
            Expanded(
              child: state.tasks.isEmpty
                  ? Panel(
                      children: [
                        Center(
                          child: Container(
                            width: 64,
                            height: 64,
                            decoration: BoxDecoration(
                              color: scheme.surfaceContainerLow,
                              borderRadius: BorderRadius.circular(18),
                              border: Border.all(color: scheme.outlineVariant),
                            ),
                            child: Icon(
                              Icons.swap_vert_rounded,
                              size: 28,
                              color: scheme.outline,
                            ),
                          ),
                        ),
                        const SizedBox(height: 14),
                        Text(
                          context.tr('noTransfers'),
                          textAlign: TextAlign.center,
                          style: TextStyle(color: scheme.onSurfaceVariant),
                        ),
                      ],
                    )
                  : ListView.separated(
                      padding: const EdgeInsets.all(14),
                      itemCount: state.tasks.length,
                      separatorBuilder: (_, _) => const SizedBox(height: 8),
                      itemBuilder: (context, i) {
                        final t = state.tasks[i];
                        final id = t['id'] as int;
                        final status = t['state'] as String;
                        final total = t['total'] as int;
                        final done = t['done'] as int;
                        final speed = t['speed'] as int;
                        final isDone = status == 'done';
                        final isFailed = status == 'failed';
                        final isUpload = t['kind'] == 'upload';
                        final accent = isFailed
                            ? scheme.error
                            : isDone
                            ? const Color(0xFF059669)
                            : scheme.primary;
                        final details = [
                          context.tr(
                            status == 'locked' ? 'locked_state' : status,
                          ),
                          '${formatBytes(done)} / ${formatBytes(total)}',
                          if (speed > 0) '${formatBytes(speed)}/s',
                          if (t['eta'] != null) formatEta(t['eta'] as int),
                          if (t['error'] != null) t['error'] as String,
                        ].join(' · ');
                        return Card(
                          margin: EdgeInsets.zero,
                          child: Padding(
                            padding: const EdgeInsets.symmetric(
                              horizontal: 14,
                              vertical: 12,
                            ),
                            child: Row(
                              children: [
                                Container(
                                  width: 38,
                                  height: 38,
                                  decoration: BoxDecoration(
                                    color: accent.withValues(alpha: 0.12),
                                    borderRadius: BorderRadius.circular(10),
                                  ),
                                  child: Icon(
                                    isDone
                                        ? Icons.check_rounded
                                        : isUpload
                                        ? Icons.upload_rounded
                                        : Icons.download_rounded,
                                    size: 20,
                                    color: accent,
                                  ),
                                ),
                                const SizedBox(width: 12),
                                Expanded(
                                  child: Column(
                                    crossAxisAlignment:
                                        CrossAxisAlignment.start,
                                    children: [
                                      Text(
                                        t['name'] as String,
                                        maxLines: 1,
                                        overflow: TextOverflow.ellipsis,
                                        style: const TextStyle(
                                          fontWeight: FontWeight.w600,
                                        ),
                                      ),
                                      if (!isDone) ...[
                                        const SizedBox(height: 6),
                                        ClipRRect(
                                          borderRadius: BorderRadius.circular(
                                            999,
                                          ),
                                          child: LinearProgressIndicator(
                                            minHeight: 5,
                                            value: total == 0
                                                ? null
                                                : done / total,
                                            color: accent,
                                          ),
                                        ),
                                      ],
                                      const SizedBox(height: 5),
                                      Text(
                                        details,
                                        maxLines: 2,
                                        overflow: TextOverflow.ellipsis,
                                        style: Theme.of(context)
                                            .textTheme
                                            .bodySmall
                                            ?.copyWith(
                                              color: isFailed
                                                  ? scheme.error
                                                  : scheme.onSurfaceVariant,
                                              fontFeatures: const [
                                                FontFeature.tabularFigures(),
                                              ],
                                            ),
                                      ),
                                    ],
                                  ),
                                ),
                                if (!isDone) ...[
                                  const SizedBox(width: 6),
                                  if (status == 'paused' || isFailed)
                                    IconButton(
                                      tooltip: context.tr('retry'),
                                      icon: const Icon(
                                        Icons.play_arrow_rounded,
                                      ),
                                      onPressed: () => control('resume', id),
                                    )
                                  else
                                    IconButton(
                                      tooltip: context.tr('paused'),
                                      icon: const Icon(Icons.pause_rounded),
                                      onPressed: () => control('pause', id),
                                    ),
                                  IconButton(
                                    tooltip: context.tr('cancel'),
                                    icon: const Icon(Icons.close_rounded),
                                    onPressed: () => control('cancel', id),
                                  ),
                                ],
                              ],
                            ),
                          ),
                        );
                      },
                    ),
            ),
          ],
        ),
      ),
    );
  }
}
