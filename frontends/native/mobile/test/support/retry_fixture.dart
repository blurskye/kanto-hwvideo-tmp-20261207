import 'dart:async';
import 'dart:convert';

import 'package:kanto/src/rust/api.dart' as api;

import 'fake_bridge.dart';

class RetryFixture extends FakeBridge {
  RetryFixture() : super(history: const api.ChatHistory(writers: [], times: [],
    rows: [
      api.ChatRow.user(
        id: 'message', text: 'Summarize the project', attachments: [], steered: false,
      ),
    ],
    nextBefore: null,
    activeRun: api.ActiveRun(runId: 'failed-run', replayAfter: 0),
  ));

  Completer<String> reply = Completer<String>();
  final requests = <(Map<String, dynamic>, bool)>[];
  final watched = <String>[];

  @override
  Future<api.MachineDetails> machineDetails(String machineId) async =>
      const api.MachineDetails(
        machineId: 'machine-1',
        runtimeId: '0123456789abcdef0123456789abcdef',
        pairedDeviceCount: 0,
      );

  @override
  Future<String> retryFailedTurn(
    String machineId, String requestJson, {required bool readOnly}
  ) {
    requests.add((jsonDecode(requestJson) as Map<String, dynamic>, readOnly));
    return reply.future;
  }

  @override
  Stream<api.RunUpdate> watchRun(
    String machineId, int chatId, String runId, int afterSequence,
  ) {
    watched.add(runId);
    return super.watchRun(machineId, chatId, runId, afterSequence);
  }

  void finishWithFailure() => runs.add(const api.RunUpdate(
    runId: 'failed-run',
    lastSequence: 1,
    rows: [],
    order: [],
    appends: [],
    status: api.RunStatus.ended(outcome: api.RunOutcome.failed),
  ));

  void accept() => reply.complete(
    '{"status":"accepted","receipt":{"run":{"run_id":"fresh-run"}}}',
  );
}
