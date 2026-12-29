import 'dart:io';

import 'package:file_picker/file_picker.dart';
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../platform.dart';
import '../state.dart';
import 'common.dart';
import 'onboarding.dart';

class Settings extends StatefulWidget {
  const Settings({super.key, required this.state});

  final AppState state;

  @override
  State<Settings> createState() => _SettingsState();
}

class _SettingsState extends State<Settings> {
  Json values = {};
  bool appLock = false;

  AppState get state => widget.state;

  @override
  void initState() {
    super.initState();
    _load();
  }

  Future<void> _load() async {
    final result = await state.core.call('settings.get') as Json;
    final lock =
        state.device && await Device.readPreference('app-lock') == 'on';
    if (mounted) {
      setState(() {
        values = result;
        appLock = lock;
      });
    }
  }

  Widget _setting(String label, String key, {bool number = false}) => ListTile(
    title: Text(context.tr(label)),
    subtitle: Text('${values[key] ?? ''}'),
    onTap: () async {
      final text = await prompt(
        context,
        context.tr(label),
        initial: '${values[key] ?? ''}',
      );
      if (text == null || !mounted) return;
      await guard(context, () async {
        await state.core.call('settings.set', {
          'settings': {key: number ? (int.tryParse(text) ?? 0) : text.trim()},
        });
        await _load();
      });
    },
  );

  Widget _page(IconData icon, String label, Widget page) => ListTile(
    leading: Icon(icon),
    title: Text(context.tr(label)),
    onTap: () =>
        Navigator.push(context, MaterialPageRoute<void>(builder: (_) => page)),
  );

  Future<void> _mountWebDav() async {
    await guard(context, () async {
      final result = await state.core.call('webdav.start', state.target) as Json;
      final url = result['url'] as String? ?? '';
      if (!mounted) return;
      await showDialog<void>(
        context: context,
        builder: (context) => AlertDialog(
          title: Text(context.tr('mountWebDav')),
          content: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(context.tr('webDavHint')),
              const SizedBox(height: 12),
              SelectableText(
                url,
                style: const TextStyle(fontFamily: 'monospace'),
              ),
            ],
          ),
          actions: [
            TextButton(
              onPressed: () => Clipboard.setData(ClipboardData(text: url)),
              child: Text(context.tr('copyKey')),
            ),
            FilledButton(
              onPressed: () => Navigator.pop(context),
              child: Text(context.tr('ok')),
            ),
          ],
        ),
      );
    });
  }

  Future<void> _checkUpdates() async {
    await guard(context, () async {
      final result = await state.core.call('app.checkUpdate', {
        'version': '1.0.0',
        'platform': Platform.operatingSystem,
      }) as Json;
      if (!mounted) return;
      if (result['updateAvailable'] != true) {
        final reason = result['reason'] as String?;
        final key = reason == 'no_releases' || reason == 'no_stable_release'
            ? 'noReleases'
            : 'upToDate';
        toast(context, context.tr(key));
        return;
      }
      final latest = result['latestVersion'] as String? ?? '';
      final url =
          (result['downloadUrl'] ?? result['releaseUrl']) as String? ?? '';
      final sha = result['sha256'] as String?;
      final notes = result['notes'] as String?;
      await showDialog<void>(
        context: context,
        builder: (context) => AlertDialog(
          title: Text('${context.tr('updateAvailable')}: $latest'),
          content: SingleChildScrollView(
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                if (notes != null && notes.isNotEmpty) ...[
                  Text(notes),
                  const SizedBox(height: 12),
                ],
                if (url.isNotEmpty) SelectableText(url),
                if (sha != null) ...[
                  const SizedBox(height: 8),
                  SelectableText(
                    'SHA-256: $sha',
                    style: const TextStyle(fontFamily: 'monospace', fontSize: 12),
                  ),
                ],
              ],
            ),
          ),
          actions: [
            if (url.isNotEmpty)
              TextButton(
                onPressed: () => Clipboard.setData(ClipboardData(text: url)),
                child: Text(context.tr('copyKey')),
              ),
            FilledButton(
              onPressed: () => Navigator.pop(context),
              child: Text(context.tr('ok')),
            ),
          ],
        ),
      );
    });
  }

  Future<void> _rotateDriveKeys() async {
    final controller = TextEditingController();
    var rotateRecovery = false;
    final submitted = await showDialog<bool>(
      context: context,
      builder: (context) => StatefulBuilder(
        builder: (context, set) => AlertDialog(
          title: Text(context.tr('changePassword')),
          content: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              TextField(
                controller: controller,
                obscureText: true,
                autofocus: true,
                decoration: InputDecoration(labelText: context.tr('newPassword')),
              ),
              const SizedBox(height: 12),
              CheckboxListTile(
                contentPadding: EdgeInsets.zero,
                value: rotateRecovery,
                onChanged: (v) => set(() => rotateRecovery = v ?? false),
                title: Text(context.tr('rotateRecovery')),
              ),
            ],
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
    final newPassword = controller.text;
    controller.dispose();
    if (submitted != true || !mounted) return;
    await guard(context, () async {
      final result = await state.core.call('drives.rotateKeys', {
        ...state.target,
        'password': newPassword,
        'rotateRecovery': rotateRecovery,
      }) as Json;
      final newRecovery = result['recoveryKey'] as String?;
      if (!mounted) return;
      if (newRecovery != null) {
        await showDialog<void>(
          context: context,
          builder: (context) => AlertDialog(
            title: Text(context.tr('recoveryKey')),
            content: SelectableText(newRecovery),
            actions: [
              TextButton(
                onPressed: () =>
                    Clipboard.setData(ClipboardData(text: newRecovery)),
                child: Text(context.tr('copyKey')),
              ),
              FilledButton(
                onPressed: () => Navigator.pop(context),
                child: Text(context.tr('ok')),
              ),
            ],
          ),
        );
      } else {
        toast(context, context.tr('passwordUpdated'));
      }
    });
  }

  Future<void> _logout(Json account) async {
    var wipe = true;
    final ok = await showDialog<bool>(
      context: context,
      builder: (context) => StatefulBuilder(
        builder: (context, set) => AlertDialog(
          title: Text(context.tr('logout')),
          content: CheckboxListTile(
            value: wipe,
            onChanged: (v) => set(() => wipe = v!),
            title: Text(context.tr('wipe')),
          ),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(context, false),
              child: Text(context.tr('cancel')),
            ),
            FilledButton(
              onPressed: () => Navigator.pop(context, true),
              child: Text(context.tr('logout')),
            ),
          ],
        ),
      ),
    );
    if (ok != true || !mounted) return;
    await guard(context, () async {
      await state.core.call('accounts.logout', {
        'account': account['id'],
        'wipe': wipe,
      });
      await state.loadAccounts();
      if (mounted) Navigator.of(context).popUntil((route) => route.isFirst);
    });
  }

  @override
  Widget build(BuildContext context) {
    final ready = state.drive?['locked'] == false;
    return Scaffold(
      appBar: AppBar(title: Text(context.tr('settings'))),
      body: ListView(
        children: [
          if (ready) ...[
            _page(
              Icons.pie_chart_outline,
              'storage',
              Report(state: state, title: 'storage', command: 'storage'),
            ),
            _page(
              Icons.history,
              'activity',
              Report(state: state, title: 'activity', command: 'activity'),
            ),
            _page(
              Icons.health_and_safety_outlined,
              'health',
              Report(state: state, title: 'health', command: 'health'),
            ),
            if (!Platform.isAndroid)
              _page(Icons.backup_outlined, 'backup', Backups(state: state)),
            _page(
              Icons.link,
              'links',
              Report(state: state, title: 'links', command: 'share.list'),
            ),
            if (!Platform.isAndroid)
              ListTile(
                leading: const Icon(Icons.output),
                title: Text(context.tr('export')),
                onTap: () => guard(context, () async {
                  // ignore: deprecated_member_use
                  final dest = await FilePicker.getDirectoryPath();
                  if (dest != null) await state.run('export', {'dest': dest});
                }),
              ),
            if (!Platform.isAndroid)
              ListTile(
                leading: const Icon(Icons.dns_outlined),
                title: Text(context.tr('mountWebDav')),
                onTap: _mountWebDav,
              ),
            if (state.drive?['encrypted'] == true)
              ListTile(
                leading: const Icon(Icons.password_outlined),
                title: Text(context.tr('changePassword')),
                onTap: _rotateDriveKeys,
              ),
            const Divider(),
          ],
          _setting('uploadLimit', 'maxUploadKbps', number: true),
          _setting('downloadLimit', 'maxDownloadKbps', number: true),
          SwitchListTile(
            title: Text(context.tr('metered')),
            value: state.allowMetered,
            onChanged: (v) async {
              setState(() => state.allowMetered = v);
              if (state.device) {
                await Device.writePreference('metered', v ? 'on' : 'off');
              }
            },
          ),
          SwitchListTile(
            title: Text(context.tr('skipDuplicates')),
            value: values['skipDuplicates'] == true,
            onChanged: (v) => guard(context, () async {
              await state.core.call('settings.set', {
                'settings': {'skipDuplicates': v},
              });
              await _load();
            }),
          ),
          _setting('downloadDir', 'downloadDir'),
          _setting('proxy', 'proxy'),
          _setting('shareServer', 'shareServer'),
          if (Device.canLock)
            SwitchListTile(
              title: Text(context.tr('appLock')),
              value: appLock,
              onChanged: (v) async {
                if (!await Device.authenticate(context.tr('appLock'))) return;
                await Device.writePreference('app-lock', v ? 'on' : 'off');
                if (mounted) setState(() => appLock = v);
              },
            ),
          ListTile(
            leading: const Icon(Icons.system_update_outlined),
            title: Text(context.tr('checkUpdates')),
            onTap: _checkUpdates,
          ),
          ListTile(
            title: Text(context.tr('clearCache')),
            onTap: () => guard(context, () async {
              await state.core.call('cache.clear', {'account': state.account});
              if (context.mounted) toast(context, context.tr('ok'));
            }),
          ),
          const Divider(),
          ListTile(
            title: Text(
              context.tr('accounts'),
              style: Theme.of(context).textTheme.titleMedium,
            ),
          ),
          for (final a in state.accounts)
            ListTile(
              leading: const Icon(Icons.person_outline),
              selected: a['id'] == state.account,
              title: Text(a['name'] as String),
              onTap: a['signed_in'] != true
                  ? null
                  : () => guard(context, () async {
                      await state.loadAccounts(a['id'] as String);
                      if (context.mounted) Navigator.pop(context);
                    }),
              trailing: IconButton(
                tooltip: context.tr('logout'),
                icon: const Icon(Icons.logout),
                onPressed: () => _logout(a),
              ),
            ),
          ListTile(
            leading: const Icon(Icons.person_add_alt),
            title: Text(context.tr('addAccount')),
            onTap: () async {
              await Navigator.push(
                context,
                MaterialPageRoute<void>(
                  builder: (_) => SignIn(state: state, adding: true),
                ),
              );
              if (mounted) setState(() {});
            },
          ),
          const Divider(),
          ListTile(
            leading: const Icon(Icons.help_outline),
            title: Text(context.tr('help')),
            onTap: () => Navigator.push(
              context,
              MaterialPageRoute<void>(
                builder: (context) => Scaffold(
                  appBar: AppBar(title: Text(context.tr('help'))),
                  body: ListView(
                    padding: const EdgeInsets.all(20),
                    children: [
                      Text(context.tr('helpBody')),
                      const SizedBox(height: 20),
                      Text(context.tr('unofficial')),
                    ],
                  ),
                ),
              ),
            ),
          ),
          ListTile(
            title: Text(
              context.tr('unofficial'),
              style: Theme.of(context).textTheme.bodySmall,
            ),
          ),
        ],
      ),
    );
  }
}

/// Storage, activity, health and share-link pages.
class Report extends StatefulWidget {
  const Report({
    super.key,
    required this.state,
    required this.title,
    required this.command,
  });

  final AppState state;
  final String title;
  final String command;

  @override
  State<Report> createState() => _ReportState();
}

class _ReportState extends State<Report> {
  late Future<dynamic> data = _load();

  Future<dynamic> _load() =>
      widget.state.core.call(widget.command, widget.state.target);

  List<Widget> _rows(dynamic value) {
    switch (widget.command) {
      case 'storage':
        final types = (value['types'] as List).cast<Json>()
          ..sort((a, b) => (b['bytes'] as int).compareTo(a['bytes'] as int));
        final total = types.fold<int>(0, (sum, t) => sum + (t['bytes'] as int));
        return [
          for (final t in types)
            ListTile(
              title: Text('${context.tr(t['type'] as String)} · ${t['count']}'),
              subtitle: LinearProgressIndicator(
                value: total == 0 ? 0 : (t['bytes'] as int) / total,
              ),
              trailing: Text(formatBytes(t['bytes'] as int)),
            ),
          ListTile(
            title: Text(context.tr('versions')),
            trailing: Text(formatBytes(value['versionBytes'] as int)),
          ),
        ];
      case 'activity':
        return [
          for (final a in (value as List).cast<Json>())
            ListTile(
              dense: true,
              title: Text(a['text'] as String),
              subtitle: Text(formatDate(a['at'] as num)),
            ),
        ];
      case 'health':
        final damaged = (value['damaged'] as List).cast<Json>();
        final leftovers = value['leftover_messages'] as List;
        final exposed =
            value['public'] == true || (value['members'] as int) > 1;
        return [
          if (exposed)
            ListTile(
              leading: const Icon(Icons.warning_amber),
              title: Text(context.tr('publicWarn')),
            ),
          if (!exposed && damaged.isEmpty && leftovers.isEmpty)
            ListTile(
              leading: const Icon(Icons.check_circle_outline),
              title: Text(context.tr('healthy')),
            ),
          if (damaged.isNotEmpty) ListTile(title: Text(context.tr('damaged'))),
          for (final d in damaged)
            ListTile(
              leading: const Icon(Icons.broken_image_outlined),
              title: Text(d['name'] as String),
            ),
          if (leftovers.isNotEmpty)
            ListTile(
              title: Text('${context.tr('leftovers')}: ${leftovers.length}'),
              trailing: FilledButton(
                onPressed: () => guard(context, () async {
                  await widget.state.run('health.clean');
                  setState(() => data = _load());
                }),
                child: Text(context.tr('clean')),
              ),
            ),
        ];
      default:
        return [
          for (final link in (value as List).cast<Json>())
            ListTile(
              title: Text(link['name'] as String),
              subtitle: Text(formatDate(link['expires'] as num)),
              onTap: () =>
                  Clipboard.setData(ClipboardData(text: link['url'] as String)),
              leading: const Icon(Icons.copy),
              trailing: TextButton(
                onPressed: () => guard(context, () async {
                  await widget.state.core.call('share.revoke', {
                    ...widget.state.target,
                    'id': link['id'],
                  });
                  setState(() => data = _load());
                }),
                child: Text(context.tr('revoke')),
              ),
            ),
        ];
    }
  }

  @override
  Widget build(BuildContext context) => Scaffold(
    appBar: AppBar(title: Text(context.tr(widget.title))),
    body: FutureBuilder<dynamic>(
      future: data,
      builder: (context, snapshot) {
        if (snapshot.hasError) {
          return Center(child: Text(errorText(context, snapshot.error!)));
        }
        if (!snapshot.hasData) {
          return const Center(child: CircularProgressIndicator());
        }
        return ListView(children: _rows(snapshot.data));
      },
    ),
  );
}

class Backups extends StatefulWidget {
  const Backups({super.key, required this.state});

  final AppState state;

  @override
  State<Backups> createState() => _BackupsState();
}

class _BackupsState extends State<Backups> {
  List<Json> jobs = [];
  bool wifi = true;
  bool charging = false;

  @override
  void initState() {
    super.initState();
    _load();
  }

  Future<void> _load() async {
    final result = await widget.state.core.call('backup.list') as List;
    if (mounted) setState(() => jobs = result.cast<Json>());
  }

  Future<void> _add() async {
    // ignore: deprecated_member_use
    final path = await FilePicker.getDirectoryPath();
    if (path == null || !mounted) return;
    final excludes = await prompt(
      context,
      context.tr('excludes'),
      initial: '*.tmp, .DS_Store, Thumbs.db',
    );
    if (excludes == null || !mounted) return;
    await guard(context, () async {
      await widget.state.run('backup.add', {
        'path': path,
        'parent': widget.state.parent,
        'excludes': excludes.split(','),
        'requireWifi': wifi,
        'requireCharging': charging,
        'everyMinutes': 60,
      });
      await _load();
    });
  }

  @override
  Widget build(BuildContext context) => Scaffold(
    appBar: AppBar(title: Text(context.tr('backup'))),
    floatingActionButton: FloatingActionButton.extended(
      onPressed: _add,
      icon: const Icon(Icons.add),
      label: Text(context.tr('addBackup')),
    ),
    body: ListView(
      children: [
        Padding(
          padding: const EdgeInsets.all(16),
          child: Text(context.tr('backupHint')),
        ),
        SwitchListTile(
          title: Text(context.tr('wifiOnly')),
          value: wifi,
          onChanged: (v) => setState(() => wifi = v),
        ),
        SwitchListTile(
          title: Text(context.tr('chargingOnly')),
          value: charging,
          onChanged: (v) => setState(() => charging = v),
        ),
        for (final job in jobs)
          ListTile(
            title: Text(job['path'] as String),
            subtitle: Text(
              (job['lastError'] as String).isNotEmpty
                  ? job['lastError'] as String
                  : (job['lastRun'] as int) > 0
                  ? formatDate(job['lastRun'] as int)
                  : '',
            ),
            leading: IconButton(
              tooltip: context.tr('runNow'),
              icon: const Icon(Icons.play_arrow),
              onPressed: () => guard(context, () async {
                await widget.state.core.call('backup.run', {'id': job['id']});
                await _load();
              }),
            ),
            trailing: IconButton(
              tooltip: context.tr('delete'),
              icon: const Icon(Icons.delete_outline),
              onPressed: () => guard(context, () async {
                await widget.state.core.call('backup.remove', {
                  'id': job['id'],
                });
                await _load();
              }),
            ),
          ),
      ],
    ),
  );
}
