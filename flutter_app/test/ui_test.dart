import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:stowage/core/core.dart';
import 'package:stowage/l10n.dart';
import 'package:stowage/main.dart';
import 'package:stowage/state.dart';
import 'package:stowage/ui/common.dart';
import 'package:stowage/ui/home.dart';

import 'support.dart';

Future<(AppState, FakeCore)> pump(
  WidgetTester tester, {
  bool locked = false,
  Size size = const Size(1200, 800),
  String language = 'en',
}) async {
  tester.view.physicalSize = size;
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.reset);
  final core = FakeCore()..locked = locked;
  final state = AppState(core, device: false);
  addTearDown(state.dispose);
  await state.loadAccounts();
  await tester.pumpWidget(
    StowageApp(
      locale: Locale(language),
      home: Root(state: state),
    ),
  );
  await tester.pumpAndSettle();
  return (state, core);
}

void main() {
  test('every language has every string', () {
    for (final entry in strings.entries) {
      expect(entry.value.length, languages.length, reason: entry.key);
      expect(entry.value.every((v) => v.isNotEmpty), isTrue, reason: entry.key);
    }
  });

  test('errors and sizes are readable', () {
    expect(formatBytes(734003200), '700 MB');
    expect(formatEta(125), '2m 5s');
    expect(
      () => decodeResponse(
        '{"error":{"code":"flood_wait","message":"wait","retryAfter":7}}',
      ),
      throwsA(
        isA<CoreException>().having((e) => e.retryAfter, 'retryAfter', 7),
      ),
    );
  });

  testWidgets('lists files and filters clear with one tap', (tester) async {
    final (state, _) = await pump(tester);
    expect(find.text('Holiday photos'), findsOneWidget);
    await tester.tap(find.widgetWithText(FilterChip, 'Videos'));
    await tester.pumpAndSettle();
    expect(state.type, 'videos');
    await tester.tap(find.text('Clear filters'));
    await tester.pumpAndSettle();
    expect(state.filtered, isFalse);
  });

  testWidgets('long press selects, and trash offers undo', (tester) async {
    final (state, core) = await pump(tester);
    await tester.longPress(find.text('Work'));
    await tester.pumpAndSettle();
    expect(state.selection, {'2'});
    await tester.tap(find.byTooltip('Move to trash'));
    await tester.pumpAndSettle();
    expect(core.calls.any((c) => c.$1 == 'trash'), isTrue);
    await tester.tap(find.text('Undo'));
    await tester.pumpAndSettle();
    expect(core.calls.any((c) => c.$1 == 'undo'), isTrue);
  });

  testWidgets('a locked drive shows no file names', (tester) async {
    await pump(tester, locked: true);
    expect(find.text('This drive is encrypted'), findsWidgets);
    expect(find.text('Holiday photos'), findsNothing);
  });

  testWidgets('works on a phone, in French, with large text', (tester) async {
    tester.platformDispatcher.textScaleFactorTestValue = 1.6;
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
    await pump(tester, size: const Size(360, 740), language: 'fr');
    expect(find.text('Vidéos'), findsOneWidget);
    expect(find.byType(Home), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  testWidgets('controls are labelled for screen readers', (tester) async {
    final handle = tester.ensureSemantics();
    await pump(tester);
    await expectLater(tester, meetsGuideline(labeledTapTargetGuideline));
    await expectLater(tester, meetsGuideline(textContrastGuideline));
    handle.dispose();
  });
}
