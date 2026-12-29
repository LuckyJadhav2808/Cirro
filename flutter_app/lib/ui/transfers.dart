import 'package:material_ui/material_ui.dart';

import '../state.dart';
import 'common.dart';

class Transfers extends StatelessWidget {
  const Transfers({super.key, required this.state});

  final AppState state;

  @override
  Widget build(BuildContext context) {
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
              icon: const Icon(Icons.pause),
              onPressed: () => control('pause'),
            ),
            IconButton(
              tooltip: context.tr('resumeAll'),
              icon: const Icon(Icons.play_arrow),
              onPressed: () => control('resume'),
            ),
            IconButton(
              tooltip: context.tr('clearDone'),
              icon: const Icon(Icons.clear_all),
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
                  ? Center(child: Text(context.tr('noTransfers')))
                  : ListView.builder(
                      itemCount: state.tasks.length,
                      itemBuilder: (context, i) {
                        final t = state.tasks[i];
                        final id = t['id'] as int;
                        final status = t['state'] as String;
                        final total = t['total'] as int;
                        final done = t['done'] as int;
                        final speed = t['speed'] as int;
                        final details = [
                          context.tr(
                            status == 'locked' ? 'locked_state' : status,
                          ),
                          '${formatBytes(done)} / ${formatBytes(total)}',
                          if (speed > 0) '${formatBytes(speed)}/s',
                          if (t['eta'] != null) formatEta(t['eta'] as int),
                          if (t['error'] != null) t['error'] as String,
                        ].join(' · ');
                        return ListTile(
                          leading: Icon(
                            t['kind'] == 'upload'
                                ? Icons.upload
                                : Icons.download,
                          ),
                          title: Text(
                            t['name'] as String,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                          ),
                          subtitle: Column(
                            crossAxisAlignment: CrossAxisAlignment.start,
                            children: [
                              if (status != 'done')
                                LinearProgressIndicator(
                                  value: total == 0 ? null : done / total,
                                ),
                              Text(details),
                            ],
                          ),
                          trailing: status == 'done'
                              ? const Icon(Icons.check_circle_outline)
                              : Row(
                                  mainAxisSize: MainAxisSize.min,
                                  children: [
                                    if (status == 'paused' ||
                                        status == 'failed')
                                      IconButton(
                                        tooltip: context.tr('retry'),
                                        icon: const Icon(Icons.play_arrow),
                                        onPressed: () => control('resume', id),
                                      )
                                    else
                                      IconButton(
                                        tooltip: context.tr('paused'),
                                        icon: const Icon(Icons.pause),
                                        onPressed: () => control('pause', id),
                                      ),
                                    IconButton(
                                      tooltip: context.tr('cancel'),
                                      icon: const Icon(Icons.close),
                                      onPressed: () => control('cancel', id),
                                    ),
                                  ],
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
