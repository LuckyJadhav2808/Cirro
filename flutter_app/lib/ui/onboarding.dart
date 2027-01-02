import 'dart:async';

import 'package:material_ui/material_ui.dart';
import 'package:qr_flutter/qr_flutter.dart';

import '../core/core.dart';
import '../platform.dart';
import '../state.dart';
import 'common.dart';

enum _Step { welcome, choose, phone, code, password, qr }

class SignIn extends StatefulWidget {
  const SignIn({super.key, required this.state, this.adding = false});

  final AppState state;

  /// True when adding another account from settings.
  final bool adding;

  @override
  State<SignIn> createState() => _SignInState();
}

class _SignInState extends State<SignIn> {
  late _Step step = widget.adding ? _Step.choose : _Step.welcome;
  final input = TextEditingController();
  String? account;
  String? hint;
  String? qr;
  String? error;
  bool busy = false;
  Timer? timer;

  @override
  void initState() {
    super.initState();
    _restorePending();
    if (!widget.adding) scheduleStartupUpdateCheck(context, widget.state);
  }

  Future<void> _restorePending() async {
    if (widget.adding || !widget.state.device) return;
    final savedStep = await Device.readPreference('pending-login-step');
    final savedAccount = await Device.readPreference('pending-login-account');
    final savedHint = await Device.readPreference('pending-login-hint');
    if (!mounted || savedAccount == null || savedAccount.isEmpty) return;
    if (savedStep == 'code' || savedStep == 'password') {
      setState(() {
        account = savedAccount;
        hint = savedHint?.isNotEmpty == true ? savedHint : null;
        step = savedStep == 'password' ? _Step.password : _Step.code;
      });
    }
  }

  Future<void> _savePending(_Step target) async {
    if (widget.adding || !widget.state.device) return;
    if (target == _Step.code || target == _Step.password) {
      await Device.writePreference('pending-login-step', target.name);
      await Device.writePreference('pending-login-account', account ?? '');
      await Device.writePreference('pending-login-hint', hint ?? '');
    } else {
      await _clearPending();
    }
  }

  Future<void> _clearPending() async {
    if (!widget.state.device) return;
    await Device.writePreference('pending-login-step', '');
    await Device.writePreference('pending-login-account', '');
    await Device.writePreference('pending-login-hint', '');
  }

  @override
  void dispose() {
    timer?.cancel();
    input.dispose();
    super.dispose();
  }

  Future<String> _account() async => account ??=
      (await widget.state.core.call('accounts.add') as Map)['id'] as String;

  void _go(_Step next) {
    setState(() {
      step = next;
      input.clear();
      error = null;
    });
    unawaited(_savePending(next));
  }

  Future<void> _work(Future<void> Function() action) async {
    setState(() {
      busy = true;
      error = null;
    });
    try {
      await action();
    } catch (e) {
      if (mounted) {
        final msg = errorText(context, e);
        final lostCode = e is CoreException &&
            (e.code == 'PHONE_CODE_EXPIRED' ||
                e.message.toLowerCase().contains('request a new code'));
        setState(() {
          error = msg;
          if (lostCode) {
            step = _Step.phone;
            input.clear();
          }
        });
        if (lostCode) unawaited(_clearPending());
      }
    } finally {
      if (mounted) setState(() => busy = false);
    }
  }

  Future<void> _handle(Map<String, dynamic> result) async {
    switch (result['step']) {
      case 'done':
        timer?.cancel();
        await _clearPending();
        await widget.state.loadAccounts(account);
        if (mounted && widget.adding) Navigator.pop(context);
      case 'code':
        _go(_Step.code);
      case 'password':
        timer?.cancel();
        hint = result['hint'] as String?;
        _go(_Step.password);
      case 'qr':
        setState(() => qr = result['url'] as String);
    }
  }

  Future<void> _login(
    String cmd, [
    Map<String, Object?> args = const {},
  ]) async {
    final result = await widget.state.core.call(cmd, {
      'account': await _account(),
      ...args,
    });
    await _handle(result as Map<String, dynamic>);
  }

  void _startQr() {
    _go(_Step.qr);
    qr = null;
    var polling = false;
    Future<void> poll() async {
      if (polling || !mounted) return;
      polling = true;
      try {
        await _login('login.qr');
      } catch (e) {
        if (mounted) setState(() => error = errorText(context, e));
      } finally {
        polling = false;
      }
    }

    poll();
    timer = Timer.periodic(const Duration(seconds: 4), (_) => poll());
  }

  Future<void> _demo() => _work(() async {
    final added =
        await widget.state.core.call('accounts.add', {'demo': true}) as Map;
    final id = added['id'] as String;
    if (!mounted) return;
    await widget.state.core.call('drives.list', {'account': id}).then((
      result,
    ) async {
      if ((result['drives'] as List).isEmpty) {
        await widget.state.core.call('drives.create', {
          'account': id,
          'name': 'My drive',
        });
      }
    });
    await widget.state.loadAccounts(id);
    if (mounted && widget.adding) Navigator.pop(context);
  });

  void _submit() {
    final raw = input.text.trim();
    if (raw.isEmpty) return;
    final code = raw.replaceAll(RegExp(r'[\s-]+'), '');
    _work(
      () => switch (step) {
        _Step.phone => _login('login.phone', {'phone': raw}),
        _Step.code => _login('login.code', {'code': code}),
        _ => _login('login.password', {'password': input.text}),
      },
    );
  }

  List<Widget> _field(
    String label, {
    String? help,
    bool secret = false,
    TextInputType? keyboard,
  }) => [
    Text(context.tr(label), style: Theme.of(context).textTheme.headlineSmall),
    if (help != null)
      Padding(padding: const EdgeInsets.only(top: 8), child: Text(help)),
    const SizedBox(height: 20),
    TextField(
      key: ValueKey(step),
      controller: input,
      autofocus: true,
      obscureText: secret,
      keyboardType: keyboard,
      onSubmitted: (_) => _submit(),
      decoration: InputDecoration(
        labelText: context.tr(label),
      ),
    ),
    const SizedBox(height: 16),
    FilledButton(
      onPressed: busy ? null : _submit,
      child: Text(context.tr('continue')),
    ),
  ];

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final content = switch (step) {
      _Step.welcome => [
        const Center(child: CirroMark(size: 72)),
        const SizedBox(height: 16),
        Text(
          context.tr('appName'),
          textAlign: TextAlign.center,
          style: theme.textTheme.displaySmall?.copyWith(
            fontWeight: FontWeight.w700,
            letterSpacing: -0.8,
          ),
        ),
        const SizedBox(height: 24),
        for (final (icon, title) in [
          (Icons.lock_outline, 'onboard1'),
          (Icons.copy_all_outlined, 'onboard2'),
        ])
          Padding(
            padding: const EdgeInsets.only(bottom: 10),
            child: Card(
              margin: EdgeInsets.zero,
              child: ListTile(
                leading: Container(
                  width: 38,
                  height: 38,
                  decoration: BoxDecoration(
                    color: theme.colorScheme.surfaceContainerLow,
                    borderRadius: BorderRadius.circular(10),
                  ),
                  child: Icon(
                    icon,
                    size: 20,
                    color: theme.colorScheme.primary,
                  ),
                ),
                title: Text(
                  context.tr(title),
                  style: const TextStyle(fontWeight: FontWeight.w600),
                ),
                subtitle: Text(context.tr('${title}b')),
              ),
            ),
          ),
        const SizedBox(height: 14),
        FilledButton(
          onPressed: () => _go(_Step.choose),
          child: Text(context.tr('getStarted')),
        ),
      ],
      _Step.choose => [
        FilledButton.icon(
          onPressed: () => _go(_Step.phone),
          icon: const Icon(Icons.phone_outlined),
          label: Text(context.tr('signInPhone')),
        ),
        const SizedBox(height: 12),
        OutlinedButton.icon(
          onPressed: _startQr,
          icon: const Icon(Icons.qr_code_2),
          label: Text(context.tr('signInQr')),
        ),
        const SizedBox(height: 12),
        TextButton(
          onPressed: busy ? null : _demo,
          child: Text(context.tr('tryDemo')),
        ),
      ],
      _Step.phone => _field('phone', keyboard: TextInputType.phone),
      _Step.code => _field(
        'code',
        help: context.tr('codeHint'),
        keyboard: TextInputType.number,
      ),
      _Step.password => _field('password2fa', help: hint, secret: true),
      _Step.qr => [
        Text(context.tr('qrHint'), textAlign: TextAlign.center),
        const SizedBox(height: 20),
        Center(
          child: qr == null
              ? const CircularProgressIndicator()
              : Container(
                  decoration: BoxDecoration(
                    color: Colors.white,
                    borderRadius: BorderRadius.circular(16),
                    border: Border.all(color: theme.colorScheme.outlineVariant),
                  ),
                  padding: const EdgeInsets.all(14),
                  child: QrImageView(
                    data: qr!,
                    size: 220,
                    semanticsLabel: 'QR',
                  ),
                ),
        ),
      ],
    };
    return Scaffold(
      appBar: step == _Step.welcome
          ? null
          : AppBar(
              leading: BackButton(
                onPressed: () {
                  timer?.cancel();
                  if (step == _Step.choose && widget.adding) {
                    Navigator.pop(context);
                  } else {
                    _go(step == _Step.choose ? _Step.welcome : _Step.choose);
                  }
                },
              ),
            ),
      body: SafeArea(
        child: Panel(
          children: [
            AnimatedSwitcher(
              duration: MediaQuery.disableAnimationsOf(context)
                  ? Duration.zero
                  : const Duration(milliseconds: 180),
              switchInCurve: Curves.easeOut,
              child: Column(
                key: ValueKey(step),
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: content,
              ),
            ),
            if (busy)
              const Padding(
                padding: EdgeInsets.only(top: 16),
                child: LinearProgressIndicator(),
              ),
            if (error != null)
              Padding(
                padding: const EdgeInsets.only(top: 16),
                child: Semantics(
                  liveRegion: true,
                  child: Container(
                    padding: const EdgeInsets.symmetric(
                      horizontal: 12,
                      vertical: 10,
                    ),
                    decoration: BoxDecoration(
                      color: theme.colorScheme.errorContainer.withValues(
                        alpha: 0.45,
                      ),
                      borderRadius: BorderRadius.circular(10),
                      border: Border.all(
                        color: theme.colorScheme.error.withValues(alpha: 0.35),
                      ),
                    ),
                    child: Row(
                      children: [
                        Icon(
                          Icons.error_outline,
                          size: 18,
                          color: theme.colorScheme.error,
                        ),
                        const SizedBox(width: 8),
                        Expanded(
                          child: Text(
                            error!,
                            style: TextStyle(color: theme.colorScheme.error),
                          ),
                        ),
                      ],
                    ),
                  ),
                ),
              ),
            const SizedBox(height: 32),
            if (!widget.adding)
              TextButton.icon(
                onPressed: () => checkForAppUpdate(context, widget.state),
                icon: const Icon(Icons.system_update_outlined, size: 18),
                label: Text(context.tr('checkUpdates')),
              ),
            const SizedBox(height: 8),
            Text(
              context.tr('unofficial'),
              textAlign: TextAlign.center,
              style: theme.textTheme.bodySmall,
            ),
          ],
        ),
      ),
    );
  }
}
