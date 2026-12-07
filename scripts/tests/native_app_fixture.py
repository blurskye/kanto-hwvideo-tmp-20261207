"""Disposable loopback provider and exact-range helpers for the native full-app check.

This module owns only the fixture side of a native full-app run: one loopback
OpenAI-compatible peer serving the shared long reasoning contract, plus helpers
for exact transport-chunk ranges.

Not a production adapter: every completion is the deterministic
``tests.thinking_fixture`` text. The daemon still registers the account,
admits the run and persists the transcript through its real path.
"""
import http.server
import json
from pathlib import Path
import threading
import time

from tests.thinking_fixture import ANSWER, reasoning_sse, reasoning_text

MODEL_ID = 'native-app-fixture-model'
TOKEN = 'native-app-fixture-token'
# Matches history.rs CONTENT_CHARS: one authoritative page of content.
PAGE_CHARS = 4096


def reasoning_page(text, offset, chars=PAGE_CHARS):
    """Exact page the native pager must request and copy: scalar offset, not bytes."""
    return text[offset:offset + chars]


def page_label(offset, shown_end, total):
    return f'Characters {offset + 1}–{shown_end} of {total}'


def wait_for(predicate, timeout, interval=0.2):
    deadline = time.monotonic() + timeout
    last = None
    while time.monotonic() < deadline:
        last = predicate()
        if last:
            return last
        time.sleep(interval)
    return last


class LoopbackReasoningProvider:
    """Owned protocol peer kept alive across the whole desktop lifetime."""

    def __init__(self, hold=False, response=None, name='Owned native app reasoning fixture',
                 model_id=MODEL_ID, efforts=('low', 'high')):
        self.model_id = model_id
        self.efforts = list(efforts)
        self.hold = hold
        self.fault = None
        self.response = response
        self.name = name
        self.requests = []
        self._server = None
        self._thread = None
        self._release = threading.Event()

    @property
    def origin(self):
        return f'http://127.0.0.1:{self._server.server_port}'

    def credential(self):
        return json.dumps({
            'api_key': TOKEN,
            'models_url': self.origin + '/models',
            'inference_url': self.origin + '/chat/completions',
        })

    def start(self):
        fixture = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def do_GET(self):
                assert self.path == '/models', self.path
                assert self.headers.get('Authorization') == f'Bearer {TOKEN}'
                body = json.dumps({'data': [{
                    'id': fixture.model_id, 'name': fixture.name,
                    'limit': {'context': 100000, 'input': 90000, 'output': 4000},
                    'modalities': {'input': ['text'], 'output': ['text']},
                    # This owned peer accepts the native loop's tool schemas;
                    # missing metadata correctly makes real routing refuse it.
                    'tool_call': True,
                    'reasoning': True,
                    'reasoning_options': [{'type': 'effort', 'values': fixture.efforts}],
                }]}).encode()
                self.send_response(200)
                self.send_header('Content-Type', 'application/json')
                self.send_header('Content-Length', str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def do_POST(self):
                assert self.path == '/chat/completions', self.path
                assert self.headers.get('Authorization') == f'Bearer {TOKEN}'
                size = int(self.headers['Content-Length'])
                assert 0 < size <= 4 * 1024 * 1024
                body = json.loads(self.rfile.read(size))
                assert body.get('model') == fixture.model_id and body.get('stream') is True, body
                fixture.requests.append({
                    'model': body.get('model'),
                    'reasoning_effort': body.get('reasoning_effort'),
                    'stream': body.get('stream'),
                })
                if fixture.fault:
                    status, code, delay = fixture.fault()
                    error = json.dumps({'error': {'code': code, 'message': code}}).encode()
                    self.send_response(status)
                    self.send_header('Content-Type', 'application/json')
                    self.send_header('Content-Length', str(len(error)))
                    if delay is not None:
                        self.send_header('Retry-After', str(delay))
                    self.end_headers()
                    self.wfile.write(error)
                    return
                chunks, hold = (fixture.response(body) if fixture.response else
                                (reasoning_sse(), fixture.hold))
                total = sum(len(chunk) for chunk in chunks)
                self.send_response(200)
                self.send_header('Content-Type', 'text/event-stream')
                self.send_header('Content-Length', str(total))
                self.end_headers()
                try:
                    for index, chunk in enumerate(chunks):
                        self.wfile.write(chunk)
                        self.wfile.flush()
                        if index == 0 and hold:
                            # True holds two minutes; a number holds that many seconds.
                            fixture._release.wait(120 if hold is True else hold)
                        if index % 16 == 0:
                            time.sleep(0.002)
                except (BrokenPipeError, ConnectionResetError):
                    pass

        self._server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Handler)
        self._thread = threading.Thread(target=self._server.serve_forever, daemon=True)
        self._thread.start()
        return self

    def stop(self):
        self._release.set()
        if self._server is not None:
            self._server.shutdown()
            self._server.server_close()
        if self._thread is not None:
            self._thread.join(timeout=5)
            assert not self._thread.is_alive()

    def summary(self):
        return {
            'requests': list(self.requests),
            'reasoning_chars': len(reasoning_text()),
            'answer': ANSWER,
            'real_provider_credentials': False,
        }


def read_message(data_root, role):
    import sqlite3
    with sqlite3.connect(f'file:{data_root}/kanto.sqlite3?mode=ro', uri=True) as db:
        return db.execute(
            'select id, chat_id, content from messages where role=? order by id desc limit 1',
            (role,)).fetchone()


def read_run_status(data_root, chat_id):
    import sqlite3
    with sqlite3.connect(f'file:{data_root}/kanto.sqlite3?mode=ro', uri=True) as db:
        row = db.execute(
            'select lifecycle_status from agent_runs where chat_id=? order by id desc limit 1',
            (chat_id,)).fetchone()
    return row[0] if row else None


def read_chat_id(data_root):
    import sqlite3
    with sqlite3.connect(f'file:{data_root}/kanto.sqlite3?mode=ro', uri=True) as db:
        rows = db.execute('select id from chats order by id desc limit 1').fetchone()
    return rows[0] if rows else None
def read_clipboard(env, timeout=5):
    # The native fixture owns an Xvfb display. A host command named xclip may
    # actually be a Wayland compatibility wrapper, so use the existing X11
    # reader directly rather than consulting the host's clipboard session.
    from tests.x11_clipboard import read_utf8_clipboard
    return read_utf8_clipboard(timeout, env.get('DISPLAY'))


def record_clipboard(out, label, expected, observed):
    row = {'label': label, 'expected_chars': len(expected), 'observed_chars': len(observed),
           'passed': observed == expected}
    with (out / 'clipboard-checks.jsonl').open('a') as checks:
        checks.write(json.dumps(row) + '\n')
    return row['passed']
