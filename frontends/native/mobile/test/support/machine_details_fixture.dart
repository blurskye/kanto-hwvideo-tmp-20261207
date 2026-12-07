import 'dart:async';

import 'package:kanto/src/rust/api.dart' as api;

import 'fake_bridge.dart';

class MachineDetailsFixture extends FakeBridge {
  MachineDetailsFixture({super.machines});

  final requests = <String>[];
  Completer<api.MachineDetails> response = Completer();

  @override
  Future<api.MachineDetails> machineDetails(String machineId) {
    requests.add(machineId);
    return response.future;
  }
}
