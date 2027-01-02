import 'package:flutter/material.dart';

import 'screens/home_screen.dart';
import 'state/client_controller.dart';

/// The Bit-Fast mobile app.
///
/// One controller owns the Rust client; every screen listens to it. The app is
/// deliberately single-session: you pair with one host, send and receive, then
/// disconnect. Pairing codes are single-use, so holding two hosts at once would
/// only hide which one a transfer belongs to.
class BitfastApp extends StatefulWidget {
  const BitfastApp({super.key});

  @override
  State<BitfastApp> createState() => _BitfastAppState();
}

class _BitfastAppState extends State<BitfastApp> {
  late final ClientController _controller = ClientController.create();

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    const seed = Color(0xFF2F6FEB);
    return MaterialApp(
      title: 'Bit-Fast',
      debugShowCheckedModeBanner: false,
      theme: ThemeData(
        colorScheme: ColorScheme.fromSeed(seedColor: seed),
        useMaterial3: true,
      ),
      darkTheme: ThemeData(
        colorScheme: ColorScheme.fromSeed(
          seedColor: seed,
          brightness: Brightness.dark,
        ),
        useMaterial3: true,
      ),
      home: HomeScreen(controller: _controller),
    );
  }
}
