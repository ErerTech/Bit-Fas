import 'package:flutter/material.dart';

import '../bridge/bindings.dart';
import '../state/client_controller.dart';
import '../state/format.dart';

/// Files the host is sharing.
class ReceiveScreen extends StatelessWidget {
  const ReceiveScreen({required this.controller, super.key});

  final ClientController controller;

  @override
  Widget build(BuildContext context) {
    final List<RemoteFile> files = controller.files;
    return RefreshIndicator(
      onRefresh: () async {
        controller.refreshFiles();
      },
      child: files.isEmpty
          ? ListView(
              padding: const EdgeInsets.all(24),
              children: const <Widget>[
                SizedBox(height: 80),
                Icon(Icons.folder_open, size: 48),
                SizedBox(height: 16),
                Text(
                  'The host is not sharing anything yet. Add files on the '
                  'computer, then pull down to refresh.',
                  textAlign: TextAlign.center,
                ),
              ],
            )
          : ListView.separated(
              padding: const EdgeInsets.all(12),
              itemCount: files.length,
              separatorBuilder: (_, __) => const SizedBox(height: 8),
              itemBuilder: (BuildContext context, int index) {
                final RemoteFile file = files[index];
                return Card(
                  child: ListTile(
                    title: Text(file.name),
                    subtitle: Text(formatBytes(file.sizeBytes)),
                    trailing: FilledButton.tonal(
                      onPressed: () => controller.download(file),
                      child: const Text('Download'),
                    ),
                  ),
                );
              },
            ),
    );
  }
}
