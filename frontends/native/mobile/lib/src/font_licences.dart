import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

/// Lists the bundled fonts' notices under App licences.
void registerFontLicences() {
  LicenseRegistry.addLicense(() async* {
    for (final (name, file) in [
      ('Inter', 'assets/fonts/LICENSE-Inter.txt'),
      ('JetBrains Mono', 'assets/fonts/LICENSE-JetBrainsMono.txt'),
    ]) {
      yield LicenseEntryWithLineBreaks([
        name,
      ], await rootBundle.loadString(file));
    }
  });
}
