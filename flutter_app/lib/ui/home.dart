import 'dart:convert';
import 'dart:io';
import 'dart:ui' show AppExitResponse;

import 'package:desktop_drop/desktop_drop.dart';
import 'package:file_picker/file_picker.dart';
import 'package:flutter/services.dart';
import 'package:image_picker/image_picker.dart';
import 'package:material_ui/material_ui.dart';

import '../state.dart';
import 'actions.dart';
import 'common.dart';
import 'preview.dart';
import 'settings.dart';
import 'transfers.dart';

const views = [
  ('files', Icons.folder_outlined),
  ('recent', Icons.schedule),
  ('favorites', Icons.star_outline),
  ('offline', Icons.offline_pin_outlined),
  ('archived', Icons.archive_outlined),
  ('hidden', Icons.visibility_off_outlined),
  ('trash', Icons.delete_outline),
];

const _thumbExts = {'jpg', 'jpeg', 'png', 'gif', 'webp', 'bmp'};

bool _isImageItem(Json item) {
  if (item['dir'] == true) return false;
  final name = (item['name'] as String? ?? '').toLowerCase();
  final dot = name.lastIndexOf('.');
  return dot >= 0 && _thumbExts.contains(name.substring(dot + 1));
}

/// Bounded in-memory thumbnail cache keyed by `<channel>:<id>`.
final Map<String, Uint8List> _thumbCache = {};
final Set<String> _thumbMisses = {};

class _ThumbTile extends StatefulWidget {
  const _ThumbTile({
    required this.state,
    required this.item,
    this.compact = false,
  });

  final AppState state;
  final Json item;
  final bool compact;

  @override
  State<_ThumbTile> createState() => _ThumbTileState();
}

class _ThumbTileState extends State<_ThumbTile> {
  Uint8List? bytes;

  String get _cacheKey => '${widget.state.channel}:${widget.item['id']}';

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void didUpdateWidget(covariant _ThumbTile oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.item['id'] != widget.item['id']) {
      bytes = null;
      _load();
    }
  }

  Future<void> _load() async {
    final key = _cacheKey;
    final hit = _thumbCache[key];
    if (hit != null) {
      bytes = hit;
      return;
    }
    if (_thumbMisses.contains(key)) return;
    try {
      final result = await widget.state.core.call('preview.thumb', {
        ...widget.state.target,
        'id': widget.item['id'],
      }) as Json;
      final b64 = result['data'] as String?;
      if (b64 == null || b64.isEmpty) {
        if (_thumbMisses.length > 200) _thumbMisses.clear();
        _thumbMisses.add(key);
        return;
      }
      final decoded = base64Decode(b64);
      if (_thumbCache.length >= 120) {
        _thumbCache.remove(_thumbCache.keys.first);
      }
      _thumbCache[key] = decoded;
      if (mounted && _cacheKey == key) {
        setState(() => bytes = decoded);
      }
    } catch (_) {
      // Do not permanently blacklist transient network/flood errors;
      // allow retrying on the next view or refresh.
    }
  }

  @override
  Widget build(BuildContext context) {
    final data = bytes;
    final reduced = MediaQuery.disableAnimationsOf(context);
    final box = widget.compact ? 38.0 : null;
    final radius = widget.compact ? 8.0 : 10.0;
    final placeholderSize = widget.compact ? 26.0 : 48.0;
    return AnimatedSwitcher(
      duration: reduced ? Duration.zero : const Duration(milliseconds: 200),
      switchInCurve: Curves.easeOut,
      child: data == null
          ? Icon(
              iconFor(widget.item),
              key: const ValueKey('placeholder'),
              size: placeholderSize,
            )
          : ClipRRect(
              key: ValueKey(_cacheKey),
              borderRadius: BorderRadius.circular(radius),
              child: Image.memory(
                data,
                width: box ?? double.infinity,
                height: box ?? double.infinity,
                fit: BoxFit.cover,
                gaplessPlayback: true,
                errorBuilder: (_, _, _) =>
                    Icon(iconFor(widget.item), size: widget.compact ? 26 : 44),
              ),
            ),
    );
  }
}

class Home extends StatefulWidget {
  const Home({super.key, required this.state});

  final AppState state;

  @override
  State<Home> createState() => _HomeState();
}

class _HomeState extends State<Home> {
  final search = TextEditingController();
  final searchFocus = FocusNode();
  AppLifecycleListener? _exitListener;
  bool dragging = false;

  AppState get state => widget.state;

  @override
  void initState() {
    super.initState();
    scheduleStartupUpdateCheck(context, state);
    if (Platform.isWindows || Platform.isLinux || Platform.isMacOS) {
      _exitListener = AppLifecycleListener(
        onExitRequested: () async {
          if (state.activeTransfers == 0 || !mounted) {
            return AppExitResponse.exit;
          }
          final close = await showDialog<bool>(
            context: context,
            builder: (context) => AlertDialog(
              title: Text(context.tr('exitTitle')),
              content: Text(context.tr('exitBody')),
              actions: [
                TextButton(
                  onPressed: () => Navigator.pop(context, false),
                  child: Text(context.tr('keepOpen')),
                ),
                FilledButton(
                  onPressed: () => Navigator.pop(context, true),
                  child: Text(context.tr('closeAnyway')),
                ),
              ],
            ),
          );
          return close == true ? AppExitResponse.exit : AppExitResponse.cancel;
        },
      );
    }
  }

  @override
  void dispose() {
    _exitListener?.dispose();
    search.dispose();
    searchFocus.dispose();
    super.dispose();
  }

  void _clearFilters() {
    search.clear();
    state.change(query: '', type: '');
  }

  Future<void> _upload({bool folder = false}) => guard(context, () async {
    if (folder) {
      // Desktop only: paths are what the core reads.
      // ignore: deprecated_member_use
      final path = await FilePicker.getDirectoryPath();
      if (path != null) await state.upload([path]);
    } else {
      final files = await FilePicker.pickFiles();
      await state.upload([
        for (final f in files)
          if (f.path != null) f.path!,
      ]);
    }
  });

  Future<void> _photo() => guard(context, () async {
    final photo = await ImagePicker().pickImage(source: ImageSource.camera);
    if (photo != null) await state.upload([photo.path]);
  });

  Future<void> _newFolder() async {
    final name = await prompt(context, context.tr('newFolder'));
    if (name != null && name.trim().isNotEmpty && mounted) {
      await guard(
        context,
        () => state.run('mkdir', {'parent': state.parent, 'name': name}),
      );
    }
  }

  void _open(Json item) {
    if (item['dir'] == true) {
      search.clear();
      state.change(view: 'files', query: '', type: '');
      state.change(parent: item['id'] as String);
    } else {
      Navigator.push(
        context,
        MaterialPageRoute<void>(
          builder: (_) => Preview(state: state, item: item),
        ),
      );
    }
  }

  List<Json> get _selected =>
      state.items.where((i) => state.selection.contains(i['id'])).toList();

  Map<ShortcutActivator, VoidCallback> get _shortcuts {
    SingleActivator ctrl(LogicalKeyboardKey key) => SingleActivator(
      key,
      control: !Platform.isMacOS,
      meta: Platform.isMacOS,
    );
    return {
      ctrl(LogicalKeyboardKey.keyA): state.selectAll,
      ctrl(LogicalKeyboardKey.keyF): searchFocus.requestFocus,
      ctrl(LogicalKeyboardKey.keyU): _upload,
      ctrl(LogicalKeyboardKey.keyZ): () =>
          guard(context, () => state.run('undo')),
      ctrl(LogicalKeyboardKey.keyC): () =>
          state.clipboard = state.selection.toList(),
      ctrl(LogicalKeyboardKey.keyV): () {
        if (state.clipboard.isNotEmpty && state.view == 'files') {
          guard(
            context,
            () => state.run('copy', {
              'ids': state.clipboard,
              'parent': state.parent,
            }),
          );
        }
      },
      const SingleActivator(LogicalKeyboardKey.escape): state.clearSelection,
      const SingleActivator(LogicalKeyboardKey.delete): () {
        if (_selected.isNotEmpty) {
          perform(
            context,
            state,
            state.view == 'trash' ? 'deleteForever' : 'delete',
            _selected,
          );
        }
      },
      const SingleActivator(LogicalKeyboardKey.f2): () {
        if (_selected.length == 1) perform(context, state, 'rename', _selected);
      },
      const SingleActivator(LogicalKeyboardKey.backspace): () {
        if (state.crumbs.isNotEmpty) {
          state.change(
            parent: state.crumbs.length > 1
                ? state.crumbs[state.crumbs.length - 2]['id'] as String
                : '',
          );
        }
      },
    };
  }

  Widget _sidebar({required bool drawer}) {
    void close() {
      if (drawer) Navigator.pop(context);
    }

    return SafeArea(
      child: ListView(
        padding: const EdgeInsets.all(8),
        children: [
          for (final d in state.drives)
            ListTile(
              selected: d['channel'] == state.channel,
              leading: Icon(
                d['locked'] == true
                    ? Icons.lock_outline
                    : d['encrypted'] == true
                    ? Icons.enhanced_encryption_outlined
                    : Icons.cloud_outlined,
              ),
              title: Text(
                d['name'] as String? ?? context.tr('locked'),
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
              ),
              onTap: () {
                close();
                guard(context, () => state.openDrive(d['channel'] as int));
              },
            ),
          ListTile(
            leading: const Icon(Icons.add),
            title: Text(context.tr('newDrive')),
            onTap: () {
              close();
              createDrive(context, state);
            },
          ),
          const Divider(),
          for (final (view, icon) in views)
            ListTile(
              selected: state.view == view,
              leading: Icon(icon),
              title: Text(context.tr(view)),
              onTap: () {
                close();
                state.change(view: view);
              },
            ),
          const Divider(),
          ListTile(
            leading: Badge(
              isLabelVisible: state.activeTransfers > 0,
              label: Text('${state.activeTransfers}'),
              child: const Icon(Icons.swap_vert),
            ),
            title: Text(context.tr('transfers')),
            onTap: () {
              close();
              Navigator.push(
                context,
                MaterialPageRoute<void>(
                  builder: (_) => Transfers(state: state),
                ),
              );
            },
          ),
          ListTile(
            leading: const Icon(Icons.settings_outlined),
            title: Text(context.tr('settings')),
            onTap: () {
              close();
              Navigator.push(
                context,
                MaterialPageRoute<void>(builder: (_) => Settings(state: state)),
              );
            },
          ),
        ],
      ),
    );
  }

  Widget _filters() => SingleChildScrollView(
    scrollDirection: Axis.horizontal,
    padding: const EdgeInsets.symmetric(horizontal: 12),
    child: Row(
      children: [
        for (final type in [
          'images',
          'videos',
          'audio',
          'documents',
          'archives',
        ])
          Padding(
            padding: const EdgeInsets.only(right: 8),
            child: FilterChip(
              label: Text(context.tr(type)),
              selected: state.type == type,
              onSelected: (on) => state.change(type: on ? type : ''),
            ),
          ),
        if (state.filtered)
          ActionChip(
            avatar: const Icon(Icons.close, size: 18),
            label: Text(context.tr('clearFilters')),
            onPressed: _clearFilters,
          ),
      ],
    ),
  );

  Widget _selectionBar() {
    final trash = state.view == 'trash';
    final actions = trash
        ? [
            ('restore', Icons.restore),
            ('deleteForever', Icons.delete_forever_outlined),
          ]
        : [
            ('download', Icons.download),
            ('move', Icons.drive_file_move_outline),
            ('copy', Icons.copy),
            ('favorite', Icons.star_outline),
            ('delete', Icons.delete_outline),
          ];
    return Material(
      color: Theme.of(context).colorScheme.secondaryContainer,
      child: Row(
        children: [
          IconButton(
            tooltip: context.tr('cancel'),
            onPressed: state.clearSelection,
            icon: const Icon(Icons.close),
          ),
          Expanded(
            child: Text(
              '${state.selection.length} ${context.tr('selected')}',
              overflow: TextOverflow.ellipsis,
            ),
          ),
          for (final (action, icon) in actions)
            IconButton(
              tooltip: context.tr(action),
              icon: Icon(icon),
              onPressed: () => perform(context, state, action, _selected),
            ),
          IconButton(
            icon: const Icon(Icons.more_vert),
            tooltip: MaterialLocalizations.of(context).showMenuTooltip,
            onPressed: () => showItemMenu(context, state, _selected, null),
          ),
        ],
      ),
    );
  }

  Widget _item(Json item) {
    final id = item['id'] as String;
    final selected = state.selection.contains(id);
    final icon = (item['icon'] as String).isNotEmpty
        ? Text(
            item['icon'] as String,
            style: TextStyle(fontSize: state.grid ? 40 : 24),
          )
        : _isImageItem(item)
            ? _ThumbTile(state: state, item: item, compact: !state.grid)
            : Icon(
                iconFor(item),
                size: state.grid ? 48 : 28,
                color: item['dir'] == true
                    ? Theme.of(context).colorScheme.primary
                    : null,
              );
    final details = [
      if (item['dir'] != true) formatBytes(item['size'] as num),
      formatDate(item['modified'] as num),
      if (state.view != 'files' || state.filtered) item['path'] as String,
      for (final tag in item['tags'] as List) '#$tag',
    ].where((s) => s.isNotEmpty).join(' · ');
    final badges = [
      if (item['favorite'] == true)
        const Icon(Icons.star_rounded, size: 15, color: Color(0xFFD97706)),
      if (item['offline'] == true)
        Icon(
          Icons.offline_pin_rounded,
          size: 15,
          color: Theme.of(context).colorScheme.primary,
        ),
      if (item['damaged'] == true)
        Icon(
          Icons.warning_amber_rounded,
          size: 15,
          color: Theme.of(context).colorScheme.error,
        ),
    ];
    void tap() {
      final keys = HardwareKeyboard.instance;
      if (state.selection.isNotEmpty ||
          keys.isControlPressed ||
          keys.isMetaPressed) {
        state.toggle(id);
      } else {
        _open(item);
      }
    }

    void menu(Offset? position) => showItemMenu(
      context,
      state,
      state.selection.contains(id) ? _selected : [item],
      position,
    );
    final body = state.grid
        ? Card(
            clipBehavior: Clip.antiAlias,
            shape: RoundedRectangleBorder(
              borderRadius: BorderRadius.circular(14),
              side: BorderSide(
                color: selected
                    ? Theme.of(context).colorScheme.primary
                    : Theme.of(context).colorScheme.outlineVariant,
                width: selected ? 1.5 : 1,
              ),
            ),
            color: selected
                ? Theme.of(
                    context,
                  ).colorScheme.primaryContainer.withValues(alpha: 0.25)
                : null,
            child: InkWell(
              onTap: tap,
              onLongPress: () {
                HapticFeedback.selectionClick();
                state.toggle(id);
              },
              child: Padding(
                padding: const EdgeInsets.all(8),
                child: Column(
                  mainAxisAlignment: MainAxisAlignment.center,
                  children: [
                    Expanded(child: Center(child: icon)),
                    Text(
                      item['name'] as String,
                      maxLines: 2,
                      overflow: TextOverflow.ellipsis,
                      textAlign: TextAlign.center,
                    ),
                    Row(
                      mainAxisAlignment: MainAxisAlignment.center,
                      children: badges,
                    ),
                  ],
                ),
              ),
            ),
          )
        : ListTile(
            onTap: tap,
            onLongPress: () => state.toggle(id),
            selected: selected,
            selectedTileColor: Theme.of(context).colorScheme.secondaryContainer,
            leading: SizedBox(
              width: 40,
              height: 40,
              child: Center(
                child: selected ? const Icon(Icons.check_circle) : icon,
              ),
            ),
            title: Text(
              item['name'] as String,
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
            ),
            subtitle: Text(
              details,
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
            ),
            trailing: Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                ...badges,
                Builder(
                  builder: (button) => IconButton(
                    tooltip: MaterialLocalizations.of(button).showMenuTooltip,
                    icon: const Icon(Icons.more_vert),
                    onPressed: () {
                      final box = button.findRenderObject()! as RenderBox;
                      menu(box.localToGlobal(box.size.center(Offset.zero)));
                    },
                  ),
                ),
              ],
            ),
          );
    return GestureDetector(
      key: ValueKey(id),
      // The same menu is on the labelled button, so screen readers skip this.
      excludeFromSemantics: true,
      onSecondaryTapUp: (details) => menu(details.globalPosition),
      child: body,
    );
  }

  Widget _content() {
    final drive = state.drive;
    if (drive == null) {
      return Center(
        child: FilledButton.icon(
          onPressed: () => createDrive(context, state),
          icon: const Icon(Icons.add),
          label: Text(context.tr('newDrive')),
        ),
      );
    }
    if (drive['locked'] == true) {
      return Panel(
        children: [
          const Icon(Icons.lock_outline, size: 56),
          const SizedBox(height: 12),
          Text(context.tr('locked'), textAlign: TextAlign.center),
          const SizedBox(height: 16),
          FilledButton(
            onPressed: () => unlockDrive(context, state),
            child: Text(context.tr('unlock')),
          ),
        ],
      );
    }
    if (state.items.isEmpty) {
      final scheme = Theme.of(context).colorScheme;
      return Panel(
        children: [
          Center(
            child: Container(
              width: 72,
              height: 72,
              decoration: BoxDecoration(
                color: scheme.surfaceContainerLow,
                borderRadius: BorderRadius.circular(20),
                border: Border.all(color: scheme.outlineVariant),
              ),
              child: Icon(
                Icons.cloud_upload_outlined,
                size: 32,
                color: scheme.primary,
              ),
            ),
          ),
          const SizedBox(height: 16),
          Text(
            context.tr('empty'),
            textAlign: TextAlign.center,
            style: Theme.of(context).textTheme.titleLarge?.copyWith(
              fontWeight: FontWeight.w600,
              letterSpacing: -0.3,
            ),
          ),
          if (state.view == 'files' && !state.filtered) ...[
            const SizedBox(height: 6),
            Text(
              context.tr('dropHint'),
              textAlign: TextAlign.center,
              style: TextStyle(color: scheme.onSurfaceVariant),
            ),
            const SizedBox(height: 20),
            Center(
              child: FilledButton.icon(
                onPressed: _upload,
                icon: const Icon(Icons.upload_rounded, size: 18),
                label: Text(context.tr('upload')),
              ),
            ),
          ],
        ],
      );
    }
    return state.grid
        ? GridView.builder(
            padding: const EdgeInsets.fromLTRB(12, 8, 12, 96),
            gridDelegate: const SliverGridDelegateWithMaxCrossAxisExtent(
              maxCrossAxisExtent: 172,
              crossAxisSpacing: 8,
              mainAxisSpacing: 8,
              childAspectRatio: 0.92,
            ),
            itemCount: state.items.length,
            itemBuilder: (_, i) => _item(state.items[i]),
          )
        : ListView.builder(
            padding: const EdgeInsets.only(bottom: 96),
            itemCount: state.items.length,
            itemBuilder: (_, i) => _item(state.items[i]),
          );
  }

  @override
  Widget build(BuildContext context) {
    final wide = MediaQuery.sizeOf(context).width >= 840;
    final locked = state.drive?['locked'] != false;
    final main = Column(
      children: [
        if (state.exposed)
          MaterialBanner(
            leading: const Icon(Icons.warning_amber),
            content: Text(context.tr('publicWarn')),
            actions: const [SizedBox()],
          ),
        if (state.offline)
          MaterialBanner(
            content: Text(context.tr('offlineBanner')),
            actions: [
              TextButton(
                onPressed: () => guard(context, state.loadDrives),
                child: Text(context.tr('retry')),
              ),
            ],
          ),
        if (!locked) ...[
          Padding(
            padding: const EdgeInsets.fromLTRB(12, 8, 12, 4),
            child: SearchBar(
              controller: search,
              focusNode: searchFocus,
              hintText: context.tr('search'),
              leading: const Icon(Icons.search),
              elevation: const WidgetStatePropertyAll(0),
              onChanged: (q) => state.change(query: q),
              trailing: [
                PopupMenuButton<String>(
                  tooltip: context.tr('sort'),
                  icon: const Icon(Icons.sort),
                  onSelected: (s) => state.change(
                    sort: s,
                    descending: state.sort == s ? !state.descending : false,
                  ),
                  itemBuilder: (context) => [
                    for (final s in ['name', 'size', 'modified'])
                      CheckedPopupMenuItem(
                        value: s,
                        checked: state.sort == s,
                        child: Text(context.tr(s)),
                      ),
                  ],
                ),
                IconButton(
                  tooltip: state.grid ? 'List' : 'Grid',
                  icon: Icon(state.grid ? Icons.view_list : Icons.grid_view),
                  onPressed: () => state.change(grid: !state.grid),
                ),
              ],
            ),
          ),
          _filters(),
          if (state.view == 'files' && state.crumbs.isNotEmpty)
            SingleChildScrollView(
              scrollDirection: Axis.horizontal,
              child: Row(
                children: [
                  TextButton(
                    onPressed: () => state.change(parent: ''),
                    child: Text(context.tr('files')),
                  ),
                  for (final c in state.crumbs) ...[
                    const Icon(Icons.chevron_right, size: 16),
                    TextButton(
                      onPressed: () => state.change(parent: c['id'] as String),
                      child: Text(c['name'] as String),
                    ),
                  ],
                ],
              ),
            ),
          if (state.view == 'trash' && state.items.isNotEmpty)
            Align(
              alignment: Alignment.centerRight,
              child: TextButton.icon(
                onPressed: () async {
                  if (await confirm(
                        context,
                        context.tr('emptyTrash'),
                        context.tr('deleteWarn'),
                      ) &&
                      context.mounted) {
                    await guard(context, () => state.run('emptyTrash'));
                  }
                },
                icon: const Icon(Icons.delete_forever_outlined),
                label: Text(context.tr('emptyTrash')),
              ),
            ),
        ],
        if (state.sharedFiles.isNotEmpty && !locked)
          MaterialBanner(
            content: Text(context.tr('uploadShared')),
            actions: [
              FilledButton(
                onPressed: () => guard(context, () async {
                  await state.upload(state.sharedFiles);
                  state.sharedFiles = [];
                }),
                child: Text(context.tr('uploadHere')),
              ),
            ],
          ),
        if (state.selection.isNotEmpty) _selectionBar(),
        Expanded(child: _content()),
      ],
    );
    final canAdd = !locked && state.view == 'files';
    return CallbackShortcuts(
      bindings: _shortcuts,
      child: Focus(
        autofocus: true,
        child: DropTarget(
          enable: canAdd,
          onDragEntered: (_) => setState(() => dragging = true),
          onDragExited: (_) => setState(() => dragging = false),
          onDragDone: (details) {
            setState(() => dragging = false);
            guard(
              context,
              () => state.upload([for (final f in details.files) f.path]),
            );
          },
          child: Scaffold(
            appBar: AppBar(
              title: Text(
                state.view == 'files'
                    ? (state.drive?['name'] as String? ?? context.tr('appName'))
                    : context.tr(state.view),
              ),
              actions: [
                if (state.activeTransfers > 0)
                  IconButton(
                    tooltip: context.tr('transfers'),
                    onPressed: () => Navigator.push(
                      context,
                      MaterialPageRoute<void>(
                        builder: (_) => Transfers(state: state),
                      ),
                    ),
                    icon: Badge(
                      label: Text('${state.activeTransfers}'),
                      child: const Icon(Icons.swap_vert),
                    ),
                  ),
                if (!locked && state.drive?['encrypted'] == true)
                  IconButton(
                    tooltip: context.tr('lock'),
                    icon: const Icon(Icons.lock_open),
                    onPressed: () => guard(context, () async {
                      await state.core.call('drives.lock', state.target);
                      await state.loadDrives();
                    }),
                  ),
                IconButton(
                  tooltip: MaterialLocalizations.of(context)
                      .refreshIndicatorSemanticLabel,
                  icon: const Icon(Icons.refresh),
                  onPressed: locked
                      ? null
                      : () => guard(
                          context,
                          () => state.run('sync', {'full': true}),
                        ),
                ),
              ],
            ),
            drawer: wide ? null : Drawer(child: _sidebar(drawer: true)),
            floatingActionButton: canAdd
                ? PopupMenuButton<VoidCallback>(
                    tooltip: context.tr('upload'),
                    onSelected: (action) => action(),
                    itemBuilder: (context) => [
                      PopupMenuItem(
                        value: _upload,
                        child: ListTile(
                          leading: const Icon(Icons.upload_file),
                          title: Text(context.tr('upload')),
                        ),
                      ),
                      // Android returns content URIs, which the core cannot walk yet.
                      if (!Platform.isAndroid)
                        PopupMenuItem(
                          value: () => _upload(folder: true),
                          child: ListTile(
                            leading: const Icon(
                              Icons.drive_folder_upload_outlined,
                            ),
                            title: Text(context.tr('uploadFolder')),
                          ),
                        ),
                      if (Platform.isAndroid)
                        PopupMenuItem(
                          value: _photo,
                          child: ListTile(
                            leading: const Icon(Icons.photo_camera_outlined),
                            title: Text(context.tr('takePhoto')),
                          ),
                        ),
                      PopupMenuItem(
                        value: _newFolder,
                        child: ListTile(
                          leading: const Icon(Icons.create_new_folder_outlined),
                          title: Text(context.tr('newFolder')),
                        ),
                      ),
                    ],
                    child: const IgnorePointer(
                      child: FloatingActionButton(
                        onPressed: null,
                        child: Icon(Icons.add),
                      ),
                    ),
                  )
                : null,
            body: Container(
              foregroundDecoration: dragging
                  ? BoxDecoration(
                      border: Border.all(
                        color: Theme.of(context).colorScheme.primary,
                        width: 3,
                      ),
                    )
                  : null,
              child: wide
                  ? Row(
                      children: [
                        SizedBox(width: 240, child: _sidebar(drawer: false)),
                        const VerticalDivider(width: 1),
                        Expanded(child: main),
                      ],
                    )
                  : main,
            ),
          ),
        ),
      ),
    );
  }
}
