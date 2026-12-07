import 'package:flutter_test/flutter_test.dart';
import 'package:kanto/src/rust/api.dart' as api;
import 'package:kanto/src/settings/phone_preferences.dart';

import 'support/fake_bridge.dart';

api.PhoneModelSelection model(String provider, String account) =>
    api.PhoneModelSelection.direct(
      providerId: provider,
      accountId: account,
      modelId: 'same-model',
      protocol: api.PhoneModelProtocol.openAiResponses,
    );

void main() {
  test('exact favorite routes survive reload and toggle independently', () async {
    final bridge = FakeBridge();
    final first = PhonePreferences(bridge);
    addTearDown(first.dispose);
    await first.load();
    final a = model('one', 'account-a');
    final b = model('one', 'account-b');
    final c = model('two', 'account-a');
    for (final choice in [a, b, c]) {
      expect(await first.toggleModelFavorite(choice), isTrue);
    }
    await first.update((saved) => saved.copyWith(showStats: true));
    final reloaded = PhonePreferences(bridge);
    addTearDown(reloaded.dispose);
    await reloaded.load();
    expect(reloaded.modelFavorites, [a, b, c]);
    expect(await reloaded.toggleModelFavorite(b), isTrue);
    expect(reloaded.modelFavorites, [a, c]);
    expect(reloaded.value!.showStats, isTrue);
  });

  test('a failed write leaves the acknowledged favorites unchanged', () async {
    final bridge = FakeBridge();
    final preferences = PhonePreferences(bridge);
    addTearDown(preferences.dispose);
    await preferences.load();
    final a = model('one', 'account');
    expect(await preferences.toggleModelFavorite(a), isTrue);
    bridge.devicePreferencesSaveFails = true;
    final write = preferences.toggleModelFavorite(a);
    expect(preferences.modelFavorites, [a]);
    expect(await write, isFalse);
    expect(preferences.modelFavorites, [a]);
    expect(bridge.devicePreferencesValue.modelFavorites, [a]);
  });
}
