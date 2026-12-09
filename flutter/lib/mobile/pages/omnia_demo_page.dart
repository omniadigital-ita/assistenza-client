// OmniaRemote guided demonstration (for Google Play review and for anyone who wants to try the
// app): a page with a code, a button and a text field. While it is open, the automatic technician
// at remote.omniadigital.it/prova can connect with that code and, after the user taps Accept,
// can only press this button and fill this field (src/server/connection.rs mod omnia_demo,
// InputService.omniaDemo). The code expires with the page.
import 'dart:math';

import 'package:flutter/material.dart';
import 'package:provider/provider.dart';

import '../../common.dart';
import '../../models/platform_model.dart';
import '../../models/server_model.dart';

const kOmniaDemoOption = 'omnia-demo';
const kOmniaDemoUrl = 'https://remote.omniadigital.it/prova';
const _codeLifetime = Duration(minutes: 30);

class OmniaDemoPage extends StatefulWidget {
  const OmniaDemoPage({Key? key}) : super(key: key);

  @override
  State<OmniaDemoPage> createState() => _OmniaDemoPageState();
}

class _OmniaDemoPageState extends State<OmniaDemoPage> {
  late final String _code;
  final _field = TextEditingController();
  int _presses = 0;

  @override
  void initState() {
    super.initState();
    final rnd = Random.secure();
    _code = List.generate(6, (_) => rnd.nextInt(10)).join();
    final expiry =
        DateTime.now().add(_codeLifetime).millisecondsSinceEpoch ~/ 1000;
    bind.mainSetLocalOption(key: kOmniaDemoOption, value: '$_code|$expiry');
  }

  @override
  void dispose() {
    bind.mainSetLocalOption(key: kOmniaDemoOption, value: '');
    _field.dispose();
    super.dispose();
  }

  String get _fullCode {
    final id = gFFI.serverModel.serverId.text.replaceAll(' ', '');
    return '$id-$_code';
  }

  @override
  Widget build(BuildContext context) {
    return ChangeNotifierProvider.value(
      value: gFFI.serverModel,
      child: Consumer<ServerModel>(builder: (context, model, _) {
        final ready = model.isStart && model.inputOk;
        return Scaffold(
          appBar: AppBar(title: Text(translate('omnia_demo_title'))),
          body: SingleChildScrollView(
            padding: const EdgeInsets.all(20),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(translate('omnia_demo_intro')),
                const SizedBox(height: 20),
                _step(
                  '1',
                  translate('omnia_demo_step_share'),
                  model.isStart,
                  model.isStart ? null : () => model.toggleService(),
                ),
                _step(
                  '2',
                  translate('omnia_demo_step_control'),
                  model.inputOk,
                  model.inputOk ? null : () => model.toggleInput(),
                ),
                const SizedBox(height: 16),
                Text(translate('omnia_demo_step_code')),
                const SizedBox(height: 8),
                Center(
                  child: SelectableText(
                    ready ? _fullCode : '—',
                    style: const TextStyle(
                        fontSize: 28,
                        fontWeight: FontWeight.bold,
                        letterSpacing: 1.5),
                  ),
                ),
                const SizedBox(height: 4),
                Center(
                    child: Text(kOmniaDemoUrl,
                        style: const TextStyle(color: Colors.grey))),
                const Divider(height: 36),
                Text(translate('omnia_demo_controls'),
                    style: const TextStyle(fontWeight: FontWeight.bold)),
                const SizedBox(height: 12),
                Semantics(
                  container: true,
                  identifier: 'omnia_demo_button',
                  child: ElevatedButton(
                    onPressed: () => setState(() => _presses++),
                    child: Text(translate('omnia_demo_button')),
                  ),
                ),
                const SizedBox(height: 8),
                Text(_presses == 0
                    ? translate('omnia_demo_not_pressed')
                    : '${translate('omnia_demo_pressed')} ($_presses)'),
                const SizedBox(height: 16),
                Semantics(
                  container: true,
                  identifier: 'omnia_demo_field',
                  child: TextField(
                    controller: _field,
                    autocorrect: false,
                    enableSuggestions: false,
                    autofillHints: const <String>[],
                    decoration: InputDecoration(
                      border: const OutlineInputBorder(),
                      labelText: translate('omnia_demo_field'),
                    ),
                  ),
                ),
                const SizedBox(height: 20),
                Text(translate('omnia_demo_privacy'),
                    style: const TextStyle(color: Colors.grey, fontSize: 13)),
              ],
            ),
          ),
        );
      }),
    );
  }

  Widget _step(String n, String text, bool done, VoidCallback? onFix) {
    return Padding(
      padding: const EdgeInsets.only(bottom: 10),
      child: Row(children: [
        Icon(done ? Icons.check_circle : Icons.radio_button_unchecked,
            color: done ? Colors.green : Colors.grey),
        const SizedBox(width: 10),
        Expanded(child: Text('$n. $text')),
        if (onFix != null)
          TextButton(
              onPressed: onFix, child: Text(translate('omnia_demo_enable'))),
      ]),
    );
  }
}
