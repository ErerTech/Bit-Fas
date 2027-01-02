import 'package:flutter/material.dart';

import '../bridge/bindings.dart';
import '../state/client_controller.dart';
import '../state/format.dart';

/// Active and finished transfers, with pause/resume/cancel and the checksum.
class TransfersScreen extends StatelessWidget {
  const TransfersScreen({required this.controller, super.key});

  final ClientController controller;

  @override
  Widget build(BuildContext context) {
    final List<TransferSnapshot> transfers = controller.transfers;
    if (transfers.isEmpty) {
      return const Center(
        child: Padding(
          padding: EdgeInsets.all(24),
          child: Text(
            'No transfers yet. Sending and receiving both show up here, with '
            'speed, remaining time and the BLAKE3 of the file.',
            textAlign: TextAlign.center,
          ),
        ),
      );
    }
    return ListView.separated(
      padding: const EdgeInsets.all(12),
      itemCount: transfers.length,
      separatorBuilder: (_, __) => const SizedBox(height: 8),
      itemBuilder: (BuildContext context, int index) =>
          _TransferCard(controller: controller, snapshot: transfers[index]),
    );
  }
}

class _TransferCard extends StatelessWidget {
  const _TransferCard({required this.controller, required this.snapshot});

  final ClientController controller;
  final TransferSnapshot snapshot;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final TransferSnapshot transfer = snapshot;
    final bool running = transfer.status == TransferStatus.running;
    final bool paused = transfer.status == TransferStatus.paused;
    final bool finished = transfer.isTerminal;
    return Card(
      child: Padding(
        padding: const EdgeInsets.all(16),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: <Widget>[
            Row(
              children: <Widget>[
                Icon(transfer.isUpload ? Icons.upload : Icons.download, size: 20),
                const SizedBox(width: 8),
                Expanded(
                  child: Text(transfer.name, overflow: TextOverflow.ellipsis),
                ),
                Text(
                  TransferStatus.label(transfer.status),
                  style: theme.textTheme.labelMedium,
                ),
              ],
            ),
            const SizedBox(height: 12),
            LinearProgressIndicator(value: finished ? 1 : transfer.fraction),
            const SizedBox(height: 8),
            Row(
              children: <Widget>[
                Text(
                  '${formatBytes(transfer.transferredBytes)} of '
                  '${formatBytes(transfer.totalBytes)}',
                  style: theme.textTheme.bodySmall,
                ),
                const Spacer(),
                if (running)
                  Text(
                    '${formatSpeed(transfer.bytesPerSec)} · '
                    '${formatEta(transfer.etaSeconds)}',
                    style: theme.textTheme.bodySmall,
                  ),
              ],
            ),
            if (transfer.checksum != null) ...<Widget>[
              const SizedBox(height: 8),
              Text('BLAKE3', style: theme.textTheme.labelSmall),
              SelectableText(
                transfer.checksum!,
                style: const TextStyle(fontFamily: 'monospace', fontSize: 11),
              ),
            ],
            if (transfer.error != null) ...<Widget>[
              const SizedBox(height: 8),
              Text(
                transfer.error!,
                style: TextStyle(color: theme.colorScheme.error, fontSize: 12),
              ),
            ],
            if (!finished) ...<Widget>[
              const SizedBox(height: 8),
              Row(
                children: <Widget>[
                  if (running)
                    TextButton.icon(
                      onPressed: () => controller.pause(transfer.transferId),
                      icon: const Icon(Icons.pause),
                      label: const Text('Pause'),
                    ),
                  if (paused)
                    TextButton.icon(
                      onPressed: () => controller.resume(transfer.transferId),
                      icon: const Icon(Icons.play_arrow),
                      label: const Text('Resume'),
                    ),
                  const Spacer(),
                  TextButton.icon(
                    onPressed: () => controller.cancel(transfer.transferId),
                    icon: const Icon(Icons.close),
                    label: const Text('Cancel'),
                  ),
                ],
              ),
            ],
          ],
        ),
      ),
    );
  }
}
