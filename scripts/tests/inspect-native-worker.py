#!/usr/bin/env python3
"""Inspect stopped, owned native GUI worker evidence; never open production data."""
import json
import os
from pathlib import Path
import sqlite3
import stat
import sys


def private_directory(path):
    info = path.lstat()
    assert stat.S_ISDIR(info.st_mode) and info.st_uid == os.getuid()
    assert stat.S_IMODE(info.st_mode) == 0o700


def owned_file(path):
    info = path.lstat()
    assert stat.S_ISREG(info.st_mode) and info.st_uid == os.getuid() and info.st_nlink == 1
    return path


root = Path(sys.argv[1]).absolute()
assert root == root.resolve(strict=True) and root.name.startswith('kanto-linux-gallery-')
private_directory(root)
private_directory(root / 'data')
assert json.loads(owned_file(root / 'stopped.json').read_text())['owned_processes_stopped']
closed = json.loads(owned_file(root / 'closed-view-worker.json').read_text())
assert closed['passed'] and closed['lifecycle_status'] == 'running'
setup = json.loads(owned_file(root / 'native-model-ready.json').read_text())
model = json.loads(owned_file(root / 'native-model.json').read_text())
assert model['errors'] == [] and model['paidInference'] is False
assert len(model['requests']) == 10, 'Seven successful-flow calls plus three cancellation-flow calls'
for request in model['requests']:
    context = json.dumps(request['messages'])
    assert 'FROZEN_COMMON_WORKER_RULES' in context
    if any(m['role'] == 'user' and 'CHILD_ASSIGNMENT' in json.dumps(m['content']) for m in request['messages']):
        assert 'FROZEN_SELECTED_WORKER_ROLE' in context and 'PARENT_ONLY_ROLE' not in context
        assert 'PARENT_ONLY_BOT_IDENTITY' not in context
    else:
        assert 'PARENT_ONLY_ROLE' in context
        if setup.get('botId'):
            assert 'PARENT_ONLY_BOT_IDENTITY' in context
project = Path(setup['project'])
assert project.parent == root and project.name.startswith('kanto-native-project-')
private_directory(project)
assert owned_file(project / 'proof.txt').read_bytes() == owned_file(project / 'input.txt').read_bytes() == b'verified browser worker marker\n'
database = owned_file(root / 'data/kanto.sqlite3')
for suffix in ('-wal', '-shm'):
    try:
        owned_file(database.with_name(database.name + suffix))
    except FileNotFoundError:
        pass
with sqlite3.connect(database.as_uri() + '?mode=ro', uri=True) as db:
    chat = setup['chat']
    if setup.get('botId'):
        # Setup creates a project anchor, not the bot conversation used by the UI.
        members = db.execute(
            'select chat_id, position from chat_bots where bot_id=?', (setup['botId'],)
        ).fetchall()
        assert len(members) == 1
        bot_chat, position = members[0]
        assert bot_chat != chat and position == 0
        chat = bot_chat
    parents = db.execute('select id,lifecycle_status from agent_runs where chat_id=? and parent_run_id is null', (chat,)).fetchall()
    assert len(parents) == 2 and all(status == 'completed' for _, status in parents)
    for _, raw in db.execute('select id,request_json from agent_runs where chat_id=? and parent_run_id is null', (chat,)):
        assert json.loads(raw)['bot_id'] == setup.get('botId'), 'Thread-derived bot provenance was lost'
    children = db.execute('select c.id,c.chat_id,c.lifecycle_status from agent_runs c join agent_runs p on c.parent_run_id=p.id where p.chat_id=?', (chat,)).fetchall()
    assert sorted(status for _, _, status in children) == ['cancelled', 'completed']
    assert len({worker_chat for _, worker_chat, _ in children} | {chat}) == 3
    for run_id, chat, status in children:
        raw = db.execute('select request_json from agent_runs where id=?', (run_id,)).fetchone()[0]
        frozen = json.loads(raw)
        assert frozen['bot_id'] is None and frozen['agent_id'] == 'fixture-worker'
        messages = db.execute('select role,content,tool_name,tool_success from messages where chat_id=? order by id', (chat,)).fetchall()
        assert all('ROOT_WORKER_FIXTURE' not in content for _, content, _, _ in messages)
        tools = [(content, name, ok) for role, content, name, ok in messages if role == 'tool']
        if status == 'cancelled':
            assert tools == [], 'Cancelled waiting worker must not begin file/command actions'
            continue
        assert [name for _, name, _ in tools] == ['file_read', 'file_patch', 'file_read', 'command_run']
        assert all(ok for _, _, ok in tools)
        command = json.loads(tools[-1][0].split('\n')[0])
        assert command['status'] == 'exited' and command['exit_code'] == 0 and command['cleanup_confirmed'] is True
        assert 'worker command check passed' in tools[-1][0]
result = {'passed': True, 'nativeGuiSubmission': True, 'calls': len(model['requests']), 'paidInference': False,
          'independentHistory': True, 'workerIdentityIsolation': True, 'viewClosePreservesRun': True, 'readWriteReadCommand': True, 'subtreeCancellation': True,
          'command': command, 'parents': parents, 'children': children, 'botId': setup.get('botId'), 'frozenBotProvenance': True}
output = root / 'native-result.json'
try:
    owned_file(output)
except FileNotFoundError:
    pass
output.write_text(json.dumps(result, indent=2) + '\n')
print(json.dumps(result, indent=2))
