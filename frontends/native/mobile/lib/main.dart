import 'dart:io' show Platform;

import 'package:flutter/material.dart';
import 'package:flutter_rust_bridge/flutter_rust_bridge_for_generated.dart'
    show ExternalLibrary;

import 'src/app.dart';
import 'src/bridge.dart';
import 'src/font_licences.dart';
import 'src/rust/frb_generated.dart';
import 'src/workspace/browser_recents.dart';

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();
  registerFontLicences();
  await BrowserRecents.purgeOldHistory();
  // iOS links the bridge into the app itself; Android loads its library.
  await RustLib.init(
    externalLibrary: Platform.isIOS
        ? ExternalLibrary.process(iKnowHowToUseIt: true)
        : null,
  );
  runApp(const KantoApp(bridge: RustKantoBridge()));
}
