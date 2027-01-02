import 'package:flutter/material.dart';

import '../state/client_controller.dart';

/// Send files to the host.
class SendScreen extends StatelessWidget {
  const SendScreen({required this.controller, super.key});

  final ClientController controller;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return ListView(
      padding: const EdgeInsets.all(24),
      children: <Widget>[
        const SizedBox(height: 24),
        const Icon(Icons.upload_file, size: 56),
        const SizedBox(height: 16),
        Text('Send files to the host', style: theme.textTheme.titleMedium, textAlign: TextAlign.center),
        const SizedBox(height: 8),
        Text(
          'The system picker hands the app a file descriptor, which goes straight '
          'to the Rust core. A multi-gigabyte file is never copied into Dart '
          'memory: Rust reads it chunk by chunk and resumes from the last '
          'completed chunk if the transfer is interrupted.',
          style: theme.textTheme.bodySmall,
          textAlign: TextAlign.center,
        ),
        const SizedBox(height: 24),
        FilledButton.icon(
          onPressed: controller.isPaired ? controller.sendPicked : null,
          icon: const Icon(Icons.add),
          label: const Text('Choose a file'),
        ),
        const SizedBox(height: 24),
        Card(
          child: Padding(
            padding: const EdgeInsets.all(16),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: <Widget>[
                Text('What the host can see', style: theme.textTheme.titleSmall),
                const SizedBox(height: 8),
                Text(
                  'Only the file name and size, shown for approval before it is '
                  'accepted. The BLAKE3 of the file is computed while it is read '
                  'and checked again by the host when the upload completes.',
                  style: theme.textTheme.bodySmall,
                ),
              ],
            ),
          ),
        ),
      ],
    );
  }
}
