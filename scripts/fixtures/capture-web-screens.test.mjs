import assert from 'node:assert/strict';
import {EventEmitter} from 'node:events';
import {captureEach, shutdownBrowser} from './capture-web-screens.mjs';
const captured = [], failed = [];
await captureEach(['broken', 'next'], async name => {
  if (name === 'broken') throw Error('ready button Projects');
  captured.push(name);
}, (name, error) => failed.push(`${name}: ${error.message}`));
assert.deepEqual(captured, ['next']);
assert.deepEqual(failed, ['broken: ready button Projects']);
const seen = [];
await assert.rejects(captureEach(['hung', 'next'], async (name, signal) => {
  if (name === 'hung') {
    signal.addEventListener('abort', () => seen.push('aborted'), {once: true});
    return new Promise(() => {});
  }
  seen.push(name);
}, (name, error) => seen.push(`${name}: ${error.name}`), 10, 10), /did not finish cleanup/);
assert.deepEqual(seen, ['aborted', 'hung: ScreenTimeout']);
console.log('PASS: ordinary failures allow the next screen; a hung screen stops the group.');

for (const phase of ['normal', 'exited-with-open-pipe', 'still-running']) {
  const events = [];
  let finish;
  const closing = new Promise(resolve => { finish = resolve; });
  const child = Object.assign(new EventEmitter(), {
    pid: 123, exitCode: null, signalCode: null,
    stdio: [null, {destroy() { events.push('close-pipe'); finish(); }}],
    kill(signal) {
      events.push(signal);
      assert.equal(phase, 'still-running');
      this.signalCode = signal;
      queueMicrotask(() => this.emit('exit'));
      return true;
    },
  });
  const browser = {
    contexts: () => [],
    isConnected: () => true,
    async close() { events.push('disconnect'); },
  };
  const server = {
    process: () => child,
    close() {
      events.push('graceful-close');
      if (phase !== 'still-running') child.exitCode = 0;
      if (phase === 'normal') finish();
      return closing;
    },
  };
  const lines = [];
  await shutdownBrowser(server, browser, {graceMs: 10, reapMs: 100, log: line => lines.push(line)});
  const orderly = ['disconnect', 'graceful-close'];
  if (phase === 'normal') {
    assert.deepEqual(events, orderly);
    assert.deepEqual(lines, []);
  } else if (phase === 'exited-with-open-pipe') {
    assert.deepEqual(events, [...orderly, 'close-pipe']);
    assert.match(lines.join(), /Chromium exited/);
  } else {
    assert.deepEqual(events, [...orderly, 'SIGKILL', 'close-pipe']);
    assert.match(lines.join(), /Chromium PID 123.*SIGKILL/);
  }
}
console.log('PASS: graceful shutdown, exited browser with open pipes, and PID-only last resort.');
