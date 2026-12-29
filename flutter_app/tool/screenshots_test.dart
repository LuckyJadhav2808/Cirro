/// Renders reference screenshots: flutter test tool/screenshots_test.dart --update-goldens
library;

import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:stowage/main.dart';
import 'package:stowage/state.dart';
import 'package:stowage/ui/onboarding.dart';

import '../test/support.dart';

Future<void> loadFonts() async {
  final fonts =
      '${Platform.environment['FLUTTER_ROOT']}/bin/cache/artifacts/material_fonts';
  for (final (family, file) in [
    ('Roboto', 'Roboto-Regular.ttf'),
    ('MaterialIcons', 'MaterialIcons-Regular.otf'),
  ]) {
    final bytes = File('$fonts/$file').readAsBytesSync();
    await (FontLoader(
      family,
    )..addFont(Future.value(ByteData.view(bytes.buffer)))).load();
  }
}

void main() {
  setUpAll(loadFonts);

  for (final (name, size, mode) in [
    ('desktop', const Size(1100, 700), ThemeMode.light),
    ('phone_dark', const Size(390, 780), ThemeMode.dark),
    ('welcome', const Size(390, 780), ThemeMode.light),
  ]) {
    testWidgets(name, (tester) async {
      tester.view.physicalSize = size;
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);
      final state = AppState(FakeCore(), device: false);
      addTearDown(state.dispose);
      if (name != 'welcome') await state.loadAccounts();
      await tester.pumpWidget(
        StowageApp(
          fontFamily: 'Roboto',
          brightness: mode,
          locale: const Locale('en'),
          home: name == 'welcome' ? SignIn(state: state) : Root(state: state),
        ),
      );
      await tester.pumpAndSettle();
      await expectLater(
        find.byType(StowageApp),
        matchesGoldenFile('screenshots/$name.png'),
      );
    });
  }
}
