/// Everything that depends on the operating system.
library;

import 'dart:io';
import 'dart:math';

import 'package:battery_plus/battery_plus.dart';
import 'package:connectivity_plus/connectivity_plus.dart';
import 'package:flutter/services.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:local_auth/local_auth.dart';
import 'package:wakelock_plus/wakelock_plus.dart';

class Device {
  static const _storage = FlutterSecureStorage();
  static const _share = MethodChannel('stowage/share');
  static const _transfers = MethodChannel('stowage/transfer_service');
  static const _saf = MethodChannel('stowage/saf');

  /// 256-bit key held by the OS keystore (Keystore, Keychain, DPAPI, libsecret).
  /// It seals the session and drive keys, so there is no insecure fallback.
  static Future<String> deviceKey() async {
    var key = await _storage.read(key: 'device-key');
    if (key == null) {
      final random = Random.secure();
      key = List.generate(
        32,
        (_) => random.nextInt(256).toRadixString(16).padLeft(2, '0'),
      ).join();
      await _storage.write(key: 'device-key', value: key);
    }
    return key;
  }

  static Future<String?> readPreference(String name) =>
      _storage.read(key: name);

  static Future<void> writePreference(String name, String value) =>
      _storage.write(key: name, value: value);

  static bool get canLock =>
      Platform.isAndroid || Platform.isWindows || Platform.isMacOS;

  static Future<bool> authenticate(String reason) async {
    try {
      return await LocalAuthentication().authenticate(localizedReason: reason);
    } catch (_) {
      // Fail closed: an unavailable prompt must not open the app.
      return false;
    }
  }

  static Future<({bool online, bool metered})> network() async {
    final result = await Connectivity().checkConnectivity();
    final online = result.any((r) => r != ConnectivityResult.none);
    final unmetered = result.any(
      (r) => r == ConnectivityResult.wifi || r == ConnectivityResult.ethernet,
    );
    return (
      online: online,
      metered:
          online && result.contains(ConnectivityResult.mobile) && !unmetered,
    );
  }

  static Future<bool> charging() async {
    try {
      final state = await Battery().batteryState;
      return state != BatteryState.discharging;
    } catch (_) {
      return true; // desktops without a battery
    }
  }

  static Future<void> keepAwake(bool on) => WakelockPlus.toggle(enable: on);

  /// Files another Android app sent through the share sheet.
  static Future<List<String>> takeSharedFiles() async {
    if (!Platform.isAndroid) return const [];
    return await _share.invokeListMethod<String>('take') ?? const [];
  }

  /// Show or dismiss the Android dataSync foreground service notification.
  static Future<void> setTransferActive(bool active, {String? text}) async {
    if (!Platform.isAndroid) return;
    try {
      if (active) {
        await _transfers.invokeMethod<void>('start', {
          if (text != null) 'text': text,
        });
      } else {
        await _transfers.invokeMethod<void>('stop');
      }
    } catch (_) {
      // Notification denial or background start restriction must not crash transfers.
    }
  }

  /// Open Android's Storage Access Framework folder picker and return its URI.
  static Future<String?> pickAndroidFolder() async {
    if (!Platform.isAndroid) return null;
    try {
      return await _saf.invokeMethod<String>('pickFolder');
    } catch (_) {
      return null;
    }
  }
}
