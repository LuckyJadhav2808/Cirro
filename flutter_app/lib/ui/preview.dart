import 'package:material_ui/material_ui.dart';
import 'package:media_kit/media_kit.dart';
import 'package:media_kit_video/media_kit_video.dart';
import 'package:pdfrx/pdfrx.dart';

import '../platform.dart';
import '../state.dart';
import 'actions.dart';
import 'common.dart';

const _images = {'jpg', 'jpeg', 'png', 'gif', 'webp', 'bmp'};
const _media = {
  'mp4',
  'mkv',
  'mov',
  'avi',
  'webm',
  'm4v',
  'wmv',
  'flv',
  'ts',
  'mp3',
  'm4a',
  'flac',
  'wav',
  'ogg',
  'opus',
  'aac',
};

/// Previews only display data: nothing from a file is ever executed. Office and
/// EPUB files are shown as extracted text.
class Preview extends StatefulWidget {
  const Preview({super.key, required this.state, required this.item});

  final AppState state;
  final Json item;

  @override
  State<Preview> createState() => _PreviewState();
}

class _PreviewState extends State<Preview> {
  late final Future<Json> data = _load();
  Player? player;
  VideoController? video;

  String get name => widget.item['name'] as String;
  String get extension => name.split('.').last.toLowerCase();
  String get _playbackKey =>
      'playback-${widget.state.channel}-${widget.item['id']}';

  Future<Json> _load() async {
    final result = await widget.state.core.call('preview', {
      ...widget.state.target,
      'id': widget.item['id'],
    }) as Json;
    if (result['type'] == 'url' && _media.contains(extension) && mounted) {
      player = Player();
      video = VideoController(player!);
      await player!.open(Media(result['url'] as String));
      if (widget.state.device) {
        final saved = int.tryParse(
          await Device.readPreference(_playbackKey) ?? '',
        );
        if (saved != null && saved > 5 && mounted) {
          await player!.seek(Duration(seconds: saved));
        }
      }
    }
    return result;
  }

  @override
  void dispose() {
    final p = player;
    if (p != null && widget.state.device) {
      final pos = p.state.position.inSeconds;
      final dur = p.state.duration.inSeconds;
      final value = (pos > 5 && (dur == 0 || pos < dur - 5)) ? '$pos' : '';
      Device.writePreference(_playbackKey, value);
    }
    p?.dispose();
    super.dispose();
  }

  Widget _unsupported() => Panel(
    children: [
      Icon(iconFor(widget.item), size: 72),
      const SizedBox(height: 16),
      Text(context.tr('preview_unsupported'), textAlign: TextAlign.center),
    ],
  );

  Widget _body(Json result) {
    switch (result['type']) {
      case 'text':
        return SingleChildScrollView(
          padding: const EdgeInsets.all(16),
          child: SizedBox(
            width: double.infinity,
            child: SelectableText(
              result['text'] as String,
              style: const TextStyle(fontFamily: 'monospace'),
            ),
          ),
        );
      case 'archive':
        final entries = (result['entries'] as List).cast<Json>();
        return ListView.builder(
          itemCount: entries.length,
          itemBuilder: (_, i) => ListTile(
            dense: true,
            title: Text(entries[i]['name'] as String),
            trailing: Text(formatBytes(entries[i]['size'] as num)),
          ),
        );
      case 'url':
        final url = result['url'] as String;
        if (_images.contains(extension)) {
          return InteractiveViewer(
            maxScale: 8,
            child: Center(
              child: Image.network(
                url,
                semanticLabel: name,
                errorBuilder: (_, _, _) => _unsupported(),
              ),
            ),
          );
        }
        if (extension == 'pdf') return PdfViewer.uri(Uri.parse(url));
        if (video != null) return Video(controller: video!);
        return _unsupported();
      default:
        return _unsupported();
    }
  }

  /// Swipe to the neighbouring file in the current listing.
  void _step(int direction) {
    final files = widget.state.items.where((i) => i['dir'] != true).toList();
    final index =
        files.indexWhere((i) => i['id'] == widget.item['id']) + direction;
    if (index < 0 || index >= files.length) return;
    Navigator.pushReplacement(
      context,
      MaterialPageRoute<void>(
        builder: (_) => Preview(state: widget.state, item: files[index]),
      ),
    );
  }

  @override
  Widget build(BuildContext context) => Scaffold(
    appBar: AppBar(
      title: Text(name),
      actions: [
        IconButton(
          tooltip: context.tr('download'),
          icon: const Icon(Icons.download),
          onPressed: () =>
              perform(context, widget.state, 'download', [widget.item]),
        ),
        IconButton(
          tooltip: context.tr('openWith'),
          icon: const Icon(Icons.open_in_new),
          onPressed: () =>
              perform(context, widget.state, 'openWith', [widget.item]),
        ),
      ],
    ),
    body: GestureDetector(
      onHorizontalDragEnd: (details) {
        final speed = details.primaryVelocity ?? 0;
        if (speed.abs() > 300) _step(speed < 0 ? 1 : -1);
      },
      child: FutureBuilder<Json>(
        future: data,
        builder: (context, snapshot) {
          if (snapshot.hasError) {
            return Panel(
              children: [
                Text(
                  errorText(context, snapshot.error!),
                  textAlign: TextAlign.center,
                ),
              ],
            );
          }
          if (!snapshot.hasData) {
            return const Center(child: CircularProgressIndicator());
          }
          return _body(snapshot.data!);
        },
      ),
    ),
  );
}
