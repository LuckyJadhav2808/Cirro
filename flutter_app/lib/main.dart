import 'dart:async';

import 'package:material_ui/material_ui.dart';
import 'package:media_kit/media_kit.dart';
import 'package:path_provider/path_provider.dart';

import 'core/core.dart';
import 'l10n.dart';
import 'platform.dart';
import 'state.dart';
import 'ui/common.dart';
import 'ui/home.dart';
import 'ui/onboarding.dart';

void main() {
  WidgetsFlutterBinding.ensureInitialized();
  MediaKit.ensureInitialized();
  runApp(const Bootstrap());
}

ThemeData theme(Brightness brightness, [String? fontFamily]) {
  final isDark = brightness == Brightness.dark;
  final surface = isDark ? const Color(0xFF020617) : const Color(0xFFF8FAFC);
  final card = isDark ? const Color(0xFF0F172A) : const Color(0xFFFFFFFF);
  final border = isDark ? const Color(0xFF1E293B) : const Color(0xFFE2E8F0);
  final primary = isDark ? const Color(0xFF3B82F6) : const Color(0xFF2563EB);
  final scheme = ColorScheme.fromSeed(
    seedColor: const Color(0xFF2563EB),
    brightness: brightness,
  ).copyWith(
    primary: primary,
    surface: surface,
    surfaceContainerLowest: card,
    surfaceContainerLow: isDark ? const Color(0xFF0B1120) : const Color(0xFFF1F5F9),
    outlineVariant: border,
  );
  return ThemeData(
    useMaterial3: true,
    fontFamily: fontFamily,
    colorScheme: scheme,
    scaffoldBackgroundColor: surface,
    appBarTheme: AppBarTheme(
      backgroundColor: surface,
      surfaceTintColor: Colors.transparent,
      elevation: 0,
      scrolledUnderElevation: 0,
    ),
    cardTheme: CardThemeData(
      color: card,
      elevation: 0,
      surfaceTintColor: Colors.transparent,
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(14),
        side: BorderSide(color: border),
      ),
    ),
    dialogTheme: DialogThemeData(
      backgroundColor: card,
      surfaceTintColor: Colors.transparent,
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(16),
        side: BorderSide(color: border),
      ),
    ),
    dividerTheme: DividerThemeData(color: border, thickness: 1, space: 1),
    inputDecorationTheme: InputDecorationTheme(
      filled: true,
      fillColor: card,
      contentPadding: const EdgeInsets.symmetric(horizontal: 14, vertical: 10),
      border: OutlineInputBorder(
        borderRadius: BorderRadius.circular(10),
        borderSide: BorderSide(color: border),
      ),
      enabledBorder: OutlineInputBorder(
        borderRadius: BorderRadius.circular(10),
        borderSide: BorderSide(color: border),
      ),
      focusedBorder: OutlineInputBorder(
        borderRadius: BorderRadius.circular(10),
        borderSide: BorderSide(color: primary, width: 1.5),
      ),
    ),
    filledButtonTheme: FilledButtonThemeData(
      style: FilledButton.styleFrom(
        shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(10)),
        padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 12),
      ),
    ),
    outlinedButtonTheme: OutlinedButtonThemeData(
      style: OutlinedButton.styleFrom(
        side: BorderSide(color: border),
        shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(10)),
        padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 12),
      ),
    ),
    listTileTheme: ListTileThemeData(
      shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(10)),
      contentPadding: const EdgeInsets.symmetric(horizontal: 14, vertical: 2),
    ),
    snackBarTheme: SnackBarThemeData(
      behavior: SnackBarBehavior.floating,
      shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(10)),
    ),
  );
}

class StowageApp extends StatelessWidget {
  const StowageApp({
    super.key,
    required this.home,
    this.locale,
    this.fontFamily,
    this.brightness,
  });

  final Widget home;
  final Locale? locale;
  final String? fontFamily;
  final ThemeMode? brightness;

  @override
  Widget build(BuildContext context) => MaterialApp(
    title: 'Cirro',
    debugShowCheckedModeBanner: false,
    theme: theme(Brightness.light, fontFamily),
    darkTheme: theme(Brightness.dark, fontFamily),
    themeMode: brightness ?? ThemeMode.system,
    locale: locale,
    supportedLocales: [for (final l in languages) Locale(l)],
    localizationsDelegates: GlobalMaterialLocalizations.delegates,
    home: home,
  );
}

/// Starts the core, then shows sign-in or the drive, behind the app lock.
class Bootstrap extends StatefulWidget {
  const Bootstrap({super.key});

  @override
  State<Bootstrap> createState() => _BootstrapState();
}

class _BootstrapState extends State<Bootstrap> with WidgetsBindingObserver {
  AppState? state;
  Object? error;
  bool locked = false;
  bool authenticating = false;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    _start();
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    state?.dispose();
    super.dispose();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState lifecycle) {
    if (lifecycle == AppLifecycleState.paused) {
      Device.readPreference('app-lock').then((v) {
        if (v == 'on' && mounted) setState(() => locked = true);
      });
    } else if (lifecycle == AppLifecycleState.resumed &&
        state?.account != null) {
      unawaited(
        state!.core
            .call('open.check', {'account': state!.account})
            .catchError((_) => null),
      );
    }
  }

  Future<void> _start() async {
    setState(() => error = null);
    try {
      locked = await Device.readPreference('app-lock') == 'on';
      final core = FfiCore();
      final dir = await getApplicationSupportDirectory();
      await core.call('init', {
        'dataDir': dir.path,
        'deviceKey': await Device.deviceKey(),
      });
      final next = AppState(core);
      next.allowMetered = await Device.readPreference('metered') == 'on';
      await next.loadAccounts();
      next.startPolling();
      if (mounted) setState(() => state = next);
    } catch (e) {
      if (mounted) setState(() => error = e);
    }
  }

  Future<void> _unlock(BuildContext context) async {
    if (authenticating) return;
    authenticating = true;
    final ok = await Device.authenticate(context.tr('appName'));
    authenticating = false;
    if (ok && mounted) setState(() => locked = false);
  }

  @override
  Widget build(BuildContext context) {
    final current = state;
    return MaterialAppLock(
      locked: locked,
      unlock: _unlock,
      child: StowageApp(
        home: error != null
            ? Builder(
                builder: (context) => Scaffold(
                  body: Panel(
                    children: [
                      Text(
                        context.tr('startFailed'),
                        style: Theme.of(context).textTheme.headlineSmall,
                      ),
                      const SizedBox(height: 12),
                      SelectableText('$error'),
                      const SizedBox(height: 12),
                      FilledButton(
                        onPressed: _start,
                        child: Text(context.tr('retry')),
                      ),
                    ],
                  ),
                ),
              )
            : current == null
            ? const Scaffold(body: Center(child: CircularProgressIndicator()))
            : Root(state: current),
      ),
    );
  }
}

class Root extends StatelessWidget {
  const Root({super.key, required this.state});

  final AppState state;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: state,
    builder: (context, _) =>
        state.account == null ? SignIn(state: state) : Home(state: state),
  );
}

/// Covers the whole app, including open pages and dialogs, while locked.
class MaterialAppLock extends StatelessWidget {
  const MaterialAppLock({
    super.key,
    required this.locked,
    required this.unlock,
    required this.child,
  });

  final bool locked;
  final Future<void> Function(BuildContext) unlock;
  final Widget child;

  @override
  Widget build(BuildContext context) => Directionality(
    textDirection: TextDirection.ltr,
    child: Stack(
      children: [
        ExcludeSemantics(excluding: locked, child: child),
        if (locked)
          Positioned.fill(
            child: StowageApp(
              home: Builder(
                builder: (context) => Scaffold(
                  body: Center(
                    child: FilledButton.icon(
                      onPressed: () => unlock(context),
                      icon: const Icon(Icons.fingerprint),
                      label: Text(context.tr('unlock')),
                    ),
                  ),
                ),
              ),
            ),
          ),
      ],
    ),
  );
}
