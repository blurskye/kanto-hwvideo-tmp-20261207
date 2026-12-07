import 'dart:async';

import 'package:flutter/material.dart';
import 'package:mobile_scanner/mobile_scanner.dart';

import 'ticket_input.dart';

/// Reads a pairing ticket from a QR code.
class ScanScreen extends StatefulWidget {
  const ScanScreen({super.key, required this.isPairingTicket});

  final bool Function(String) isPairingTicket;

  @override
  State<ScanScreen> createState() => _ScanScreenState();
}

class _ScanScreenState extends State<ScanScreen> {
  final _scanner = MobileScannerController(
    formats: const [BarcodeFormat.qrCode],
  );
  bool _done = false;

  @override
  void dispose() {
    unawaited(_scanner.dispose());
    super.dispose();
  }

  void _found(BarcodeCapture capture) {
    if (!mounted || _done || ModalRoute.of(context)?.isCurrent != true) return;
    for (final barcode in capture.barcodes) {
      final raw = barcode.rawValue;
      if (raw == null || !ticketFits(raw)) continue;
      final ticket = raw.trim();
      if (!widget.isPairingTicket(ticket)) continue;
      _done = true;
      Navigator.of(context).pop(ticket);
      return;
    }
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(title: const Text('Scan the pairing code')),
      body: MobileScanner(controller: _scanner, onDetect: _found),
    );
  }
}
