import 'package:flutter/material.dart';

import '../bridge/bindings.dart';
import '../state/client_controller.dart';
import '../state/format.dart';
import 'scan_screen.dart';

/// Pair with a host by scanning its QR code, or by pasting the link.
class PairScreen extends StatefulWidget {
  const PairScreen({required this.controller, super.key});

  final ClientController controller;

  @override
  State<PairScreen> createState() => _PairScreenState();
}

class _PairScreenState extends State<PairScreen> {
  final TextEditingController _link = TextEditingController();
  String? _problem;

  @override
  void dispose() {
    _link.dispose();
    super.dispose();
  }

  Future<void> _scan() async {
    final String? link = await Navigator.of(context).push<String>(
      MaterialPageRoute<String>(builder: (BuildContext context) => const ScanScreen()),
    );
    if (link == null) {
      return;
    }
    await _pair(link);
  }

  Future<void> _pairFromText() async {
    final link = _link.text.trim();
    if (link.isEmpty) {
      setState(() => _problem = 'Paste the pairing link first.');
      return;
    }
    await _pair(link);
  }

  Future<void> _pair(String link) async {
    final kind = pairingLinkKind(link);
    if (kind == 'browser') {
      setState(() {
        _problem = 'That is a browser link, which is not encrypted and carries '
            'no certificate fingerprint. On the host, start a session with '
            '"Serve this session encrypted" and scan that QR code instead.';
      });
      return;
    }
    if (kind == 'unknown') {
      setState(() => _problem = 'That does not look like a Bit-Fast pairing link.');
      return;
    }
    setState(() => _problem = null);
    await widget.controller.pair(link);
  }

  @override
  Widget build(BuildContext context) {
    final controller = widget.controller;
    final theme = Theme.of(context);
    return Scaffold(
      appBar: AppBar(title: const Text('Connect to a host')),
      body: ListView(
        padding: const EdgeInsets.all(20),
        children: <Widget>[
          if (controller.startupError != null)
            Card(
              color: theme.colorScheme.errorContainer,
              child: Padding(
                padding: const EdgeInsets.all(16),
                child: Text(controller.startupError!),
              ),
            ),
          const SizedBox(height: 8),
          Text(
            'On your computer, start a sharing session, tick “Serve this session '
            'encrypted” and point the camera at the QR code. The app pins the '
            'certificate fingerprint from the code, so a machine in the middle '
            'cannot impersonate the host.',
            style: theme.textTheme.bodyMedium,
          ),
          const SizedBox(height: 20),
          FilledButton.icon(
            onPressed: controller.isBridgeAvailable ? _scan : null,
            icon: const Icon(Icons.qr_code_scanner),
            label: const Text('Scan QR code'),
          ),
          const SizedBox(height: 24),
          Text('Or paste the link', style: theme.textTheme.titleSmall),
          const SizedBox(height: 8),
          TextField(
            controller: _link,
            minLines: 1,
            maxLines: 3,
            decoration: const InputDecoration(
              border: OutlineInputBorder(),
              hintText: 'bitfast://pair?ip=…&port=…&code=…&fp=…',
            ),
          ),
          const SizedBox(height: 8),
          OutlinedButton(
            onPressed: controller.isBridgeAvailable ? _pairFromText : null,
            child: const Text('Connect'),
          ),
          if (_problem != null) ...<Widget>[
            const SizedBox(height: 16),
            Text(_problem!, style: TextStyle(color: theme.colorScheme.error)),
          ],
          if (controller.isBusy) ...<Widget>[
            const SizedBox(height: 24),
            const LinearProgressIndicator(),
            const SizedBox(height: 12),
            Text(
              controller.isWaiting
                  ? 'Waiting for the host to approve this phone…'
                  : 'Connecting over TLS 1.3…',
              textAlign: TextAlign.center,
            ),
          ],
          if (controller.address != null) ...<Widget>[
            const SizedBox(height: 24),
            Text('Host: ${controller.address}', style: theme.textTheme.bodySmall),
          ],
          if (controller.fingerprint != null &&
              controller.fingerprint!.isNotEmpty) ...<Widget>[
            const SizedBox(height: 12),
            Text('Pinned certificate', style: theme.textTheme.labelMedium),
            SelectableText(
              groupFingerprint(controller.fingerprint!),
              style: const TextStyle(fontFamily: 'monospace', fontSize: 12),
            ),
          ],
          if (controller.phase == PairPhase.denied) ...<Widget>[
            const SizedBox(height: 20),
            Text(
              'The host denied this device. Ask the host owner to approve the '
              'phone, then scan the code again.',
              style: TextStyle(color: theme.colorScheme.error),
            ),
          ],
          if (controller.phase == PairPhase.failed) ...<Widget>[
            const SizedBox(height: 20),
            Text(
              controller.lastError ??
                  'The secure connection could not be established. Check that '
                      'the host still has the session running and that you are on '
                      'the same network.',
              style: TextStyle(color: theme.colorScheme.error),
            ),
          ],
        ],
      ),
    );
  }
}
