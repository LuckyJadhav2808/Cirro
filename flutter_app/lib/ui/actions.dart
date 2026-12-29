/// Item actions shared by context menus, the selection bar and shortcuts.
library;

import 'dart:io';

import 'package:file_picker/file_picker.dart';
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:open_filex/open_filex.dart';
import 'package:share_plus/share_plus.dart';

import '../state.dart';
import 'common.dart';

Future<void> createDrive(BuildContext context, AppState state) async {
  final name = TextEditingController(text: 'My drive');
  final password = TextEditingController();
  var encrypt = false;
  final ok = await showDialog<bool>(
    context: context,
    builder: (context) => StatefulBuilder(
      builder: (context, set) => AlertDialog(
        title: Text(context.tr('newDrive')),
        content: SingleChildScrollView(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              TextField(
                controller: name,
                decoration: InputDecoration(labelText: context.tr('name')),
              ),
              SwitchListTile(
                contentPadding: EdgeInsets.zero,
                title: Text(context.tr('encrypt')),
                value: encrypt,
                onChanged: (v) => set(() => encrypt = v),
              ),
              if (encrypt) ...[
                TextField(
                  controller: password,
                  obscureText: true,
                  decoration: InputDecoration(
                    labelText: context.tr('password'),
                  ),
                ),
                const SizedBox(height: 12),
                Text(context.tr('encryptWarn')),
              ],
            ],
          ),
        ),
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
    ),
  );
  if (ok != true || !context.mounted) return;
  await guard(context, () async {
    if (encrypt && password.text.length < 8) throw context.tr('password');
    final result = await state.core.call('drives.create', {
      'account': state.account,
      'name': name.text,
      if (encrypt) 'password': password.text,
    }) as Json;
    await state.loadDrives(result['channel'] as int);
    final recovery = result['recoveryKey'] as String?;
    if (recovery != null && context.mounted) {
      await showDialog<void>(
        context: context,
        barrierDismissible: false,
        builder: (context) => AlertDialog(
          title: Text(context.tr('recoveryKey')),
          content: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              SelectableText(
                recovery,
                style: const TextStyle(fontFamily: 'monospace', fontSize: 18),
              ),
              const SizedBox(height: 12),
              Text(context.tr('recoveryHint')),
            ],
          ),
          actions: [
            FilledButton(
              onPressed: () => Navigator.pop(context),
              child: Text(context.tr('savedIt')),
            ),
          ],
        ),
      );
    }
  });
}

Future<void> unlockDrive(BuildContext context, AppState state) async {
  final secret = await prompt(context, context.tr('secret'), secret: true);
  if (secret == null || !context.mounted) return;
  await guard(context, () async {
    await state.core.call('drives.unlock', {...state.target, 'secret': secret});
    await state.loadDrives();
    await state.openDrive(state.channel!);
  });
}

/// Choose a destination folder in the current drive; '' is the root.
Future<String?> pickFolder(BuildContext context, AppState state) async {
  final result = await state.core.call('ls', {
    ...state.target,
    'view': 'folders',
    'limit': 5000,
  }) as Json;
  final folders = (result['items'] as List).cast<Json>();
  String label(Json f) => [
    f['path'] as String,
    f['name'] as String,
  ].where((s) => s.isNotEmpty).join('/');
  folders.sort((a, b) => label(a).compareTo(label(b)));
  if (!context.mounted) return null;
  return showDialog<String>(
    context: context,
    builder: (context) => SimpleDialog(
      children: [
        SimpleDialogOption(
          onPressed: () => Navigator.pop(context, ''),
          child: Text(context.tr('files')),
        ),
        for (final f in folders)
          SimpleDialogOption(
            onPressed: () => Navigator.pop(context, f['id'] as String),
            child: Text(label(f)),
          ),
      ],
    ),
  );
}

Future<void> showItemMenu(
  BuildContext context,
  AppState state,
  List<Json> items,
  Offset? position,
) async {
  if (items.isEmpty) return;
  final one = items.length == 1;
  final file = one && items.first['dir'] != true;
  final actions = state.view == 'trash'
      ? ['restore', 'deleteForever']
      : [
          if (file) ...['openWith', 'send', 'shareLink'],
          'download',
          if (one) 'rename',
          'move',
          'copy',
          'copyDrive',
          'favorite',
          if (one) ...['tags', 'icon'],
          if (items.every((i) => i['dir'] != true)) 'keepOffline',
          if (file && (items.first['versions'] as List).isNotEmpty) 'versions',
          'hide',
          'archive',
          'delete',
        ];
  final String? action;
  if (position == null) {
    action = await showModalBottomSheet<String>(
      context: context,
      showDragHandle: true,
      isScrollControlled: true,
      builder: (context) => SafeArea(
        child: ListView(
          shrinkWrap: true,
          children: [
            for (final a in actions)
              ListTile(
                title: Text(context.tr(a)),
                onTap: () => Navigator.pop(context, a),
              ),
          ],
        ),
      ),
    );
  } else {
    final size = MediaQuery.sizeOf(context);
    action = await showMenu<String>(
      context: context,
      position: RelativeRect.fromLTRB(
        position.dx,
        position.dy,
        size.width - position.dx,
        size.height - position.dy,
      ),
      items: [
        for (final a in actions)
          PopupMenuItem(value: a, child: Text(context.tr(a))),
      ],
    );
  }
  if (action != null && context.mounted) {
    await perform(context, state, action, items);
  }
}

Future<void> perform(
  BuildContext context,
  AppState state,
  String action,
  List<Json> items,
) async {
  if (items.isEmpty) return;
  final ids = [for (final i in items) i['id'] as String];
  final first = items.first;
  void undoable(String message) => toast(
    context,
    message,
    action: SnackBarAction(
      label: context.tr('undo'),
      onPressed: () => guard(context, () => state.run('undo')),
    ),
  );

  await guard(context, () async {
    switch (action) {
      case 'rename':
        final name = await prompt(
          context,
          context.tr('rename'),
          initial: first['name'] as String,
        );
        if (name != null && name.trim().isNotEmpty) {
          await state.run('rename', {'id': ids.first, 'name': name});
        }
      case 'move' || 'copy':
        final parent = await pickFolder(context, state);
        if (parent == null) return;
        await state.run(action, {'ids': ids, 'parent': parent});
        if (action == 'move' && context.mounted) undoable(context.tr('saved'));
      case 'copyDrive':
        final target = await showDialog<int>(
          context: context,
          builder: (context) => SimpleDialog(
            children: [
              for (final d in state.drives.where(
                (d) => d['channel'] != state.channel && d['locked'] != true,
              ))
                SimpleDialogOption(
                  onPressed: () => Navigator.pop(context, d['channel'] as int),
                  child: Text(d['name'] as String),
                ),
            ],
          ),
        );
        if (target != null) {
          await state.run('copyToDrive', {'ids': ids, 'toChannel': target});
        }
      case 'delete':
        await state.run('trash', {'ids': ids});
        if (context.mounted) undoable(context.tr('delete'));
      case 'restore':
        await state.run('restore', {'ids': ids});
      case 'deleteForever':
        if (await confirm(
          context,
          context.tr('deleteForever'),
          context.tr('deleteWarn'),
        )) {
          await state.run('delete', {'ids': ids});
        }
      case 'favorite':
        await state.run('flags', {
          'ids': ids,
          'favorite': !items.every((i) => i['favorite'] == true),
        });
      case 'hide':
        await state.run('flags', {
          'ids': ids,
          'hidden': !items.every((i) => i['hidden'] == true),
        });
      case 'archive':
        await state.run('flags', {
          'ids': ids,
          'archived': !items.every((i) => i['archived'] == true),
        });
      case 'keepOffline':
        await state.run('offline.set', {
          'ids': ids,
          'on': !items.every((i) => i['offline'] == true),
        });
      case 'tags':
        final tags = await prompt(
          context,
          context.tr('tags'),
          initial: (first['tags'] as List).join(', '),
        );
        if (tags != null) {
          await state.run('tags', {
            'id': ids.first,
            'tags': [
              for (final t in tags.split(','))
                if (t.trim().isNotEmpty) t.trim(),
            ],
          });
        }
      case 'icon':
        final icon = await prompt(
          context,
          context.tr('icon'),
          initial: first['icon'] as String,
        );
        if (icon != null) {
          await state.run('icon', {'id': ids.first, 'icon': icon.trim()});
        }
      case 'versions':
        final blob = await showDialog<String>(
          context: context,
          builder: (context) => SimpleDialog(
            title: Text(context.tr('versions')),
            children: [
              for (final v in (first['versions'] as List).cast<Json>().reversed)
                SimpleDialogOption(
                  onPressed: () => Navigator.pop(context, v['blob'] as String),
                  child: Text(
                    '${formatDate(v['modified'] as num)} · ${formatBytes(v['size'] as num)}  (${context.tr('restore')})',
                  ),
                ),
            ],
          ),
        );
        if (blob != null) {
          await state.run('versions.restore', {'id': ids.first, 'blob': blob});
        }
      case 'download':
        // ignore: deprecated_member_use
        final dest = Platform.isAndroid
            ? null
            : await FilePicker.getDirectoryPath();
        final result =
            await state.run('download', {'ids': ids, 'dest': ?dest}) as Json;
        if (context.mounted) toast(context, result['dest'] as String);
      case 'openWith':
        final result = await state.run('open', {'id': ids.first}) as Json;
        final opened = await OpenFilex.open(result['path'] as String);
        if (opened.type != ResultType.done) throw opened.message;
      case 'send':
        final result = await state.run('open', {'id': ids.first}) as Json;
        await SharePlus.instance.share(
          ShareParams(files: [XFile(result['path'] as String)]),
        );
      case 'shareLink':
        if (!await confirm(
          context,
          context.tr('shareLink'),
          context.tr('shareWarn'),
        )) {
          return;
        }
        final link = await state.run('share.create', {'id': ids.first}) as Json;
        await Clipboard.setData(ClipboardData(text: link['url'] as String));
        if (context.mounted) toast(context, context.tr('copyLink'));
    }
  });
}
