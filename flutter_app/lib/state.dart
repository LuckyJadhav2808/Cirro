import 'dart:async';

import 'package:flutter/foundation.dart';

import 'core/core.dart';
import 'platform.dart';

typedef Json = Map<String, dynamic>;

List<Json> _list(dynamic value) => (value as List? ?? const []).cast<Json>();

class AppState extends ChangeNotifier {
  AppState(this.core, {this.device = true});

  final Core core;

  /// False in tests, where no platform plugins exist.
  final bool device;

  List<Json> accounts = [];
  String? account;
  List<Json> drives = [];
  int? channel;
  bool offline = false;

  String view = 'files';
  String parent = '';
  String query = '';
  String type = '';
  String sort = 'name';
  bool descending = false;
  bool grid = false;

  List<Json> items = [];
  List<Json> crumbs = [];
  int total = 0;
  final Set<String> selection = {};
  List<String> clipboard = [];
  List<String> sharedFiles = [];

  List<Json> tasks = [];
  bool held = false;
  bool allowMetered = false;

  Timer? _poll;
  int _ticks = 0;
  int _doneCount = 0;
  bool _busy = false;
  bool _transferNotifOn = false;
  bool _disposed = false;

  Json? get drive => drives.where((d) => d['channel'] == channel).firstOrNull;
  bool get signedIn => accounts.any((a) => a['signed_in'] == true);
  bool get filtered => query.isNotEmpty || type.isNotEmpty;
  int get activeTransfers => tasks
      .where((t) => ['running', 'queued', 'waiting'].contains(t['state']))
      .length;
  Map<String, Object?> get target => {'account': account, 'channel': channel};

  @override
  void notifyListeners() {
    if (!_disposed) super.notifyListeners();
  }

  @override
  void dispose() {
    _disposed = true;
    _poll?.cancel();
    super.dispose();
  }

  void startPolling() {
    _poll ??= Timer.periodic(const Duration(seconds: 1), (_) => tick());
  }

  Future<void> loadAccounts([String? prefer]) async {
    accounts = _list(await core.call('accounts.list'));
    final usable = accounts.where((a) => a['signed_in'] == true).toList();
    account = usable.any((a) => a['id'] == (prefer ?? account))
        ? prefer ?? account
        : usable.firstOrNull?['id'] as String?;
    drives = [];
    channel = null;
    items = [];
    if (account != null) await loadDrives();
    notifyListeners();
  }

  Future<void> loadDrives([int? prefer]) async {
    final result = await core.call('drives.list', {'account': account}) as Json;
    drives = _list(result['drives']);
    offline = result['offline'] == true;
    final wanted = prefer ?? channel;
    channel = drives.any((d) => d['channel'] == wanted)
        ? wanted
        : drives.firstOrNull?['channel'] as int?;
    await refresh();
    // On a new device, immediately sync the auto-selected drive so files
    // uploaded from other devices appear right away instead of showing empty.
    if (!offline && channel != null && drive?['locked'] == false) {
      try {
        await core.call('sync', target);
        await refresh();
        await checkExposure();
      } on CoreException {
        // Offline or rate-limited: keep showing the local cache.
      }
    }
  }

  /// The open drive's channel is public or has other members.
  bool exposed = false;

  Future<void> checkExposure() async {
    if (channel == null || drive?['locked'] != false) return;
    final result = await core.call('drives.check', target) as Json;
    exposed = result['exposed'] == true;
    notifyListeners();
  }

  Future<void> openDrive(int id) async {
    exposed = false;
    channel = id;
    parent = '';
    view = 'files';
    selection.clear();
    await refresh();
    if (drive?['locked'] == false) {
      try {
        await core.call('sync', target);
        await refresh();
        await checkExposure();
      } on CoreException {
        // Offline: the cached index stays usable.
      }
    }
  }

  Future<void> refresh() async {
    if (channel == null || drive?['locked'] == true) {
      items = [];
      crumbs = [];
      total = 0;
    } else {
      final result = await core.call('ls', {
        ...target,
        'view': view,
        'parent': parent,
        'query': query,
        'type': type,
        'sort': sort,
        'desc': descending,
      }) as Json;
      items = _list(result['items']);
      crumbs = _list(result['crumbs']);
      total = result['total'] as int;
      selection.retainAll(items.map((i) => i['id']));
    }
    notifyListeners();
  }

  void change({
    String? view,
    String? parent,
    String? query,
    String? type,
    String? sort,
    bool? descending,
    bool? grid,
  }) {
    if (view != null || parent != null) selection.clear();
    if (view != null) this.parent = '';
    this.view = view ?? this.view;
    this.parent = parent ?? this.parent;
    this.query = query ?? this.query;
    this.type = type ?? this.type;
    this.sort = sort ?? this.sort;
    this.descending = descending ?? this.descending;
    this.grid = grid ?? this.grid;
    refresh();
  }

  void toggle(String id) {
    if (!selection.remove(id)) selection.add(id);
    notifyListeners();
  }

  void selectAll() {
    selection.addAll(items.map((i) => i['id'] as String));
    notifyListeners();
  }

  void clearSelection() {
    selection.clear();
    notifyListeners();
  }

  /// Run a command against the current drive, then reload the listing.
  Future<dynamic> run(
    String cmd, [
    Map<String, Object?> args = const {},
  ]) async {
    final result = await core.call(cmd, {...target, ...args});
    await refresh();
    return result;
  }

  Future<void> upload(List<String> paths) async {
    if (paths.isEmpty || channel == null) return;
    await run('upload', {
      'paths': paths,
      'parent': view == 'files' ? parent : '',
    });
  }

  Future<void> tick() async {
    if (_busy || account == null) return;
    _busy = true;
    try {
      _ticks++;
      final queue = await core.call('queue.list') as Json;
      tasks = _list(queue['tasks']);
      held = queue['held'] == true;
      final done = tasks.where((t) => t['state'] == 'done').length;
      final finished = done > _doneCount;
      _doneCount = done;
      if (device) await _deviceTick();
      if (finished) {
        await refresh();
      } else if (_ticks % 30 == 0 && drive?['locked'] == false) {
        // Pick up changes made on other devices, and edits in other apps.
        await core.call('open.check', {'account': account});
        await run('sync');
        await checkExposure();
      }
      notifyListeners();
    } on CoreException catch (e) {
      // A revoked session returns to sign-in; anything else is retried.
      if (e.code == 'signed_out') await loadAccounts();
    } finally {
      _busy = false;
    }
  }

  Future<void> _deviceTick() async {
    final running = activeTransfers > 0 && !held;
    await Device.keepAwake(running);
    if (running != _transferNotifOn) {
      _transferNotifOn = running;
      await Device.setTransferActive(
        running,
        text: running
            ? '$activeTransfers active transfer${activeTransfers == 1 ? '' : 's'}…'
            : null,
      );
    }
    if (_ticks % 5 != 1) return;
    final net = await Device.network();
    await core.call('network', {
      'online': net.online,
      'metered': net.metered,
      'allowMetered': allowMetered,
    });
    if (_ticks % 60 == 1) {
      await core.call('backup.run', {
        'wifi': net.online && !net.metered,
        'charging': await Device.charging(),
      });
    }
    final shared = await Device.takeSharedFiles();
    if (shared.isNotEmpty) sharedFiles = [...sharedFiles, ...shared];
  }
}
