import 'package:flutter/material.dart';

import '../bridge/bindings.dart';
import '../state/client_controller.dart';
import 'pair_screen.dart';
import 'receive_screen.dart';
import 'send_screen.dart';
import 'transfers_screen.dart';

/// Routes between "pair first" and the three task tabs.
class HomeScreen extends StatefulWidget {
  const HomeScreen({required this.controller, super.key});

  final ClientController controller;

  @override
  State<HomeScreen> createState() => _HomeScreenState();
}

class _HomeScreenState extends State<HomeScreen> {
  int _tab = 0;

  @override
  Widget build(BuildContext context) {
    return AnimatedBuilder(
      animation: widget.controller,
      builder: (BuildContext context, _) {
        final controller = widget.controller;
        if (!controller.isPaired) {
          return PairScreen(controller: controller);
        }
        return Scaffold(
          appBar: AppBar(
            title: Text(controller.hostName ?? 'Bit-Fast host'),
            actions: <Widget>[
              IconButton(
                tooltip: 'Unpair',
                icon: const Icon(Icons.link_off),
                onPressed: controller.disconnect,
              ),
            ],
          ),
          body: Column(
            children: <Widget>[
              if (controller.lastError != null)
                MaterialBanner(
                  backgroundColor: Theme.of(context).colorScheme.errorContainer,
                  content: Text(controller.lastError!),
                  actions: <Widget>[
                    TextButton(
                      onPressed: () {
                        controller.disconnect();
                      },
                      child: const Text('Start over'),
                    ),
                  ],
                ),
              Expanded(
                child: switch (_tab) {
                  0 => ReceiveScreen(controller: controller),
                  1 => SendScreen(controller: controller),
                  _ => TransfersScreen(controller: controller),
                },
              ),
            ],
          ),
          bottomNavigationBar: NavigationBar(
            selectedIndex: _tab,
            onDestinationSelected: (int index) {
              setState(() => _tab = index);
            },
            destinations: <Widget>[
              const NavigationDestination(
                icon: Icon(Icons.download_outlined),
                selectedIcon: Icon(Icons.download),
                label: 'Receive',
              ),
              const NavigationDestination(
                icon: Icon(Icons.upload_outlined),
                selectedIcon: Icon(Icons.upload),
                label: 'Send',
              ),
              NavigationDestination(
                icon: Badge(
                  isLabelVisible: controller.transfers
                      .any((TransferSnapshot t) => !t.isTerminal),
                  child: const Icon(Icons.swap_vert_outlined),
                ),
                selectedIcon: const Icon(Icons.swap_vert),
                label: 'Transfers',
              ),
            ],
          ),
        );
      },
    );
  }
}
