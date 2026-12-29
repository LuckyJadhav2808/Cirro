/// Bridge to the Rust core: JSON requests over two C functions.
library;

import 'dart:convert';
import 'dart:ffi';
import 'dart:io';
import 'dart:isolate';

import 'package:ffi/ffi.dart';

class CoreException implements Exception {
  CoreException(this.code, this.message, [this.retryAfter]);

  final String code;
  final String message;
  final int? retryAfter;

  @override
  String toString() => message;
}

abstract class Core {
  Future<dynamic> call(String cmd, [Map<String, Object?> args = const {}]);
}

typedef _Call = Pointer<Utf8> Function(Pointer<Utf8>);
typedef _FreeNative = Void Function(Pointer<Utf8>);
typedef _Free = void Function(Pointer<Utf8>);

class FfiCore implements Core {
  FfiCore([String? libraryPath]) : libraryPath = libraryPath ?? _defaultPath();

  final String libraryPath;

  static String _defaultPath() {
    final override = Platform.environment['STOWAGE_CORE_LIB'];
    if (override != null) return override;
    if (Platform.isWindows) return 'stowage_core.dll';
    if (Platform.isMacOS) return 'libstowage_core.dylib';
    return 'libstowage_core.so';
  }

  static String _invoke(String path, String request) {
    final lib = DynamicLibrary.open(path);
    final call = lib.lookupFunction<_Call, _Call>('stowage_call');
    final free = lib.lookupFunction<_FreeNative, _Free>('stowage_free');
    final input = request.toNativeUtf8();
    try {
      final output = call(input);
      try {
        return output.toDartString();
      } finally {
        free(output);
      }
    } finally {
      malloc.free(input);
    }
  }

  static Future<String> _inBackground(String path, String request) =>
      Isolate.run(() => _invoke(path, request));

  @override
  Future<dynamic> call(
    String cmd, [
    Map<String, Object?> args = const {},
  ]) async {
    final request = jsonEncode({'cmd': cmd, ...args});
    return decodeResponse(await _inBackground(libraryPath, request));
  }
}

dynamic decodeResponse(String text) {
  final body = jsonDecode(text) as Map<String, dynamic>;
  final error = body['error'] as Map<String, dynamic>?;
  if (error != null) {
    throw CoreException(
      error['code'] as String,
      error['message'] as String,
      error['retryAfter'] as int?,
    );
  }
  return body['ok'];
}
