/// Drives the real Rust library through dart:ffi on the local (demo) backend.
/// Build it first: cargo build --release (in ../core).
@TestOn('linux')
library;

import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:stowage/core/core.dart';
import 'package:stowage/state.dart';

void main() {
  final library = File('../core/target/release/libstowage_core.so');

  test('Dart to Rust: create drive, upload, find, preview, download', () async {
    final dir = Directory.systemTemp.createTempSync('stowage-ffi');
    addTearDown(() => dir.deleteSync(recursive: true));
    final core = FfiCore(library.absolute.path);
    await core.call('init', {
      'dataDir': '${dir.path}/data',
      'deviceKey': '11' * 32,
    });
    final account = (await core.call('accounts.add', {'demo': true}))['id'];
    final created = await core.call('drives.create', {
      'account': account,
      'name': 'Secret',
      'password': 'correct horse',
    });
    expect(created['recoveryKey'], isNotEmpty);

    final state = AppState(core, device: false);
    addTearDown(state.dispose);
    await state.loadAccounts(account as String);
    final source = File('${dir.path}/note.txt')
      ..writeAsStringSync('hello through the bridge');
    await state.upload([source.path]);
    for (var i = 0; i < 100 && state.items.isEmpty; i++) {
      await Future<void>.delayed(const Duration(milliseconds: 100));
      await state.tick();
    }
    expect(state.items.single['name'], 'note.txt');
    final id = state.items.single['id'];
    expect(
      (await state.run('preview', {'id': id}))['text'],
      'hello through the bridge',
    );
    await state.run('download', {
      'ids': [id],
      'dest': '${dir.path}/out',
    });
    final copy = File('${dir.path}/out/note.txt');
    for (var i = 0; i < 100 && !copy.existsSync(); i++) {
      await Future<void>.delayed(const Duration(milliseconds: 100));
    }
    expect(copy.readAsStringSync(), source.readAsStringSync());
    expect(() => core.call('nonsense'), throwsA(isA<CoreException>()));
  }, skip: library.existsSync() ? false : 'core library not built');
}
