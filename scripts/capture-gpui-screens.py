#!/usr/bin/env python3
"""Build and capture the real GPUI app on the Linux builder, using disposable state.

From the worktree root:
  builder submit kanto --env linux --wait --artifact target/gpui-screens -- \
    python3 scripts/capture-gpui-screens.py

To run the bounded recipe matrix in both themes with prebuilt binaries:
  bash scripts/capture-gpui-batch.sh APP DAEMON [OUTPUT]

Quote QA: run --quote-selection --no-build with --theme dark and --theme light.

Only PNGs go in the artifact directory. Captures that need a provider use an owned loopback peer.
A crashing Settings page fails the recipe after independent pages are attempted.
Images are written to OUTPUT/THEME/RECIPE, with a suffix when terminal coverage differs.
"""
import argparse
import base64
import csv
from contextlib import contextmanager
import io
import http.cookiejar
import json
import os
from pathlib import Path
import re
import secrets
import select
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import uuid
import urllib.request
from xml.sax.saxutils import escape


SETTINGS_RECIPES = {
    "preference-failures": {"general", "chat", "appearance", "notifications", "agents", "models"},
    "settings-failures": {"providers", "models"},
    "settings-avatars": {"agents", "bots", "general", "machines"},
    "desk2-failures": {"chat", "providers", "agents", "bots", "models",
                      "appearance", "media", "editor-terminal", "memory", "machines"},
}


@contextmanager
def block_preference(path):
    """Prevent replacing the destination without changing the app's writer."""
    backup = path.with_suffix(".capture-backup")
    had_file = path.exists()
    if had_file:
        path.rename(backup)
    path.mkdir()
    try:
        yield
    finally:
        path.rmdir()
        if had_file:
            backup.rename(path)


# Titles are the real Settings navigation labels, not application test hooks.
SETTINGS = [
    ("general", "General"),
    ("chat", "Chat"),
    ("appearance", "Appearance"),
    ("notifications", "Notifications"),
    ("shortcuts", "Shortcuts"),
    ("providers", "Providers"),
    ("models", "Models"),
    ("agents", "Agents"),
    ("bots", "Bots"),
    ("prompts", "Prompts"),
    ("memory", "Memory"),
    ("media", "Media & voice"),
    ("usage", "Usage"),
    ("tools", "Tools & permissions"),
    ("extensions", "Extensions & MCP"),
    ("skills", "Skills"),
    ("connectors", "Connectors"),
    ("hooks", "Hooks"),
    ("editor-terminal", "Editor & terminal"),
    ("browser", "Browser"),
    ("machines", "Machines"),
    ("projects", "Projects"),
    ("secrets", "Secrets"),
    ("data", "Data & updates"),
]
# The window is 1440x900. The sidebar rail is 320px wide under a 40px title row; the content
# panel sits 8px in from the right and bottom edges. Settings is a 1200x820 window over the app at
# (120, 40): a 280px navigation column, then its page panel from x 401, 8px in from the top, right
# and bottom. SETTINGS_RAIL is the x where the page starts, so it also splits navigation words from
# page words.
MAIN = "1112x852+320+40"
RAIL = 320
SETTINGS_RAIL = 401
SETTINGS_NAV = "280x818+121+41"
SETTINGS_TITLE = "280x56+121+41"
SETTINGS_PAGE = "910x802+401+49"
# The page header (crumbs, the machine picker and close) and the page title under it.
SETTINGS_HEADER = "910x160+401+49"
# The machine picker at the header's right end, before the close button.
SETTINGS_MACHINE = "400x48+861+49"
# At 1440x1240 the settings window is 880 tall from y 180.
SETTINGS_TALL_PAGE = "910x862+401+189"
PALETTE_SEARCH = "460x24+449+223"
# The project and branch row under the home composer's 840px card.
COMPOSER_PROJECT = "420x80+456+485"
USER_PROMPT = "140x48+1124+65"
# The right panel takes 54% of the width beside the rail, inside the content panel's hairline.
SIDE_LEFT = 832
SIDE_HEADER = "600x47+832+41"
SIDE_BODY = "600x803+832+88"



# --transcript: recorded tool calls, a thought and a script, written straight into the
# disposable database in the shapes the backend stores. Capture fixtures only.
SETTLED = "Process tree settled. Project writes, if any, remain applied."
# Exact showcase text from mock-crisp/src/lib/{showcase,data}.ts.
PIPELINE = ('from dataclasses import dataclass\n'
 '\n'
 '@dataclass\n'
 'class ResearchConfig:\n'
 '    window: int = 30\n'
 '    min_samples: int = 12\n'
 '\n'
 'def summarize(observations, config):\n'
 '    samples = observations[-config.window:]\n'
 '    return sum(samples) / len(samples)\n')
GUARDED = ('from dataclasses import dataclass\n'
 'from statistics import fmean\n'
 '\n'
 '@dataclass\n'
 'class ResearchConfig:\n'
 '    window: int = 30\n'
 '    min_samples: int = 12\n'
 '\n'
 'def summarize(observations, config):\n'
 '    samples = observations[-config.window:]\n'
 '    if len(samples) < config.min_samples:\n'
 '        return None\n'
 '    return fmean(samples)\n')
TESTS = ('from research.pipeline import ResearchConfig, summarize\n'
 '\n'
 'def test_small_samples_are_not_promoted():\n'
 '    config = ResearchConfig(min_samples=12)\n'
 '    assert summarize([1, 2, 3], config) is None\n'
 '\n'
 'def test_complete_window_has_a_mean():\n'
 '    config = ResearchConfig(min_samples=3)\n'
 '    assert summarize([2, 4, 6], config) == 4\n')
NOTES_BEFORE = '# Research notes\n\nReview each result independently.\n'
NOTES = ('# Research notes\n'
 '\n'
 'Review each result independently.\n'
 '\n'
 '## Sample integrity\n'
 '\n'
 'Do not promote windows with insufficient observations.\n'
 'Keep the original evidence and the validation result together.\n')
RULE = ('# Sample windows\n'
 '\n'
 'A window needs at least 12 observations before it is summarized.\n'
 'Set the threshold with `ResearchConfig.min_samples`.\n')
SCRIPT = ('const callers = await shell.execute("rg -nF \'summarize(\' research tests");\n'
 'const config = await file.read("research/config.py").catch(() => null);\n'
 'const rule = await file.read("docs/sample-windows.md");\n'
 'const history = await shell.execute("git log --oneline -3 -- research/pipeline.py");\n'
 'return {\n'
 '  callers: callers.stdout.trim().split("\\n"),\n'
 '  config: config ? "found" : "missing",\n'
 '  rule: rule.split("\\n")[2],\n'
 '  history: history.stdout.trim().split("\\n"),\n'
 '};')
SCRIPT_OUTPUT = ('{\n'
 '  "callers": [\n'
 '    "research/pipeline.py:8:def summarize(observations, config):",\n'
 '    "tests/test_pipeline.py:1:from research.pipeline import ResearchConfig, summarize"\n'
 '  ],\n'
 '  "config": "missing",\n'
 '  "rule": "A window needs at least 12 observations before it is summarized.",\n'
 '  "history": [\n'
 '    "4f2c1a9 Summaries use a configurable sample window",\n'
 '    "9b7e0d3 Keep citations with every claim",\n'
 '    "1c5a6f2 Read each source once"\n'
 '  ]\n'
 '}')
USER = ('Windows with too few observations are being summarized as if they were final. Add a '
 'minimum-sample guard to the pipeline, cover it with a test and note the rule. Have one agent '
 'check the sources and another verify the result. Keep the change small.')
THOUGHT = ('A window with too few observations should never come back looking final. `min_samples` is '
 'already in the config, but `summarize` never reads it, so the smallest change is a guard there, '
 'a test for each path and a note that records the rule. I\'ll have Atlas check the sources in the '
 'background while I make the change, and Sol verify it once it is in.')
ANSWER = ('The guard is in and tested; nothing is committed. Review it in **Git**, where the three changes '
 'are waiting in the working tree.\n'
 '\n'
 '- `summarize()` returns `None` for a window with fewer than `min_samples` observations, so an '
 'incomplete window can no longer pass as a final result.\n'
 '- `tests/test_pipeline.py` covers both paths: a short window and a complete one.\n'
 '- `research/NOTES.md` records the rule and why the evidence stays with the result.\n'
 '\n'
 'Sol has finished: both regression checks pass. Atlas and the `pytest` run are still running in '
 'the background; I\'ll report back when they finish.')
SEARCH_OUTPUT = ('3 illustrative source results\n'
 '1. Research methodology — sample design\n'
 '2. Validation notes — independent controls\n'
 '3. Project guide — preserving evidence')
SOURCES = [{'title': 'Research methodology — sample design',
  'url': 'https://example.org/research/methodology/sample-design',
  'excerpt': 'Report a window only once it holds the minimum number of observations; anything '
             'smaller is provisional.'},
 {'title': 'Validation notes — independent controls',
  'url': 'https://example.org/research/validation/independent-controls',
  'excerpt': 'Each result is reviewed on its own, with the evidence that produced it attached.'},
 {'title': 'Project guide — preserving evidence',
  'url': 'https://example.org/research/guide/preserving-evidence',
  'excerpt': 'Keep the observations and the validation outcome together, so a number can always be '
             'traced.'}]

def presentation(kind, title, target, **extra):
    shown = {"version": 1, "kind": kind, "title": title, "target": target, "arguments": {},
             "before": None, "after": None, "preview_omitted": None, "duration_ms": None}
    shown.update(extra)
    return json.dumps(shown)


def read_page(text):
    lines = text.splitlines()
    rows = "".join(f"{number}: {line}\n" for number, line in enumerate(lines, 1))
    return f"Read file, lines 1-{len(lines)}. EOF.\n{rows}"


def command(stdout, exit_code=0):
    outcome = {"scope": "kanto-command-1", "status": "exited", "exit_code": exit_code,
               "signal": None, "stdout_bytes": len(stdout.encode()), "stderr_bytes": 0,
               "output_lossy": False, "output_truncated": False, "cleanup_confirmed": True}
    return f"{json.dumps(outcome)}\n{SETTLED}\nstdout:\n{stdout}\nstderr:\n", outcome


def seed_transcript(database, tools_chat, script_chat=None):
    import sqlite3
    rows = []

    def say(chat, role, content, payload=None):
        rows.append((chat, role, content, None, None, None, None,
                     json.dumps(payload) if payload else None, None))

    def call(chat, call_id, name, title, target, content, shown, ok=True):
        rows.append((chat, "tool", content, name, title, target, int(ok),
                     json.dumps({"tool_call_id": call_id}), shown))

    say(tools_chat, "user", USER)
    say(tools_chat, "thinking", THOUGHT)
    say(tools_chat, "assistant", "", {"tool_calls": [{"id": f"call_{n}"} for n in range(1, 11)]})
    call(tools_chat, "call_1", "subagent_start", "Start agent", "Atlas",
         json.dumps({"run_id": "fixture-atlas"}),
         presentation("delegate", "Start agent", "Atlas", duration_ms=22000, arguments={
             "agent_id": "Atlas", "task": "Compare the source evidence", "background": True}))
    call(tools_chat, "call_2", "web_search", "Search", "sample size validation methodology",
         SEARCH_OUTPUT, presentation("search", "Search", "sample size validation methodology",
         duration_ms=1300, sources={"more": False, "links": SOURCES}))
    call(tools_chat, "call_3", "file_read", "Read", "research/pipeline.py", read_page(PIPELINE),
         presentation("read", "Read", "research/pipeline.py", duration_ms=200))
    nested = [
        ("shell.execute", "command_run", "Run", "rg -nF 'summarize(' research tests",
         "research/pipeline.py:8:def summarize(observations, config):\n"
         "tests/test_pipeline.py:1:from research.pipeline import ResearchConfig, summarize", True, 80),
        ("file.read", "file_read", "Read", "research/config.py", "No such file: research/config.py", False, 10),
        ("file.read", "file_read", "Read", "docs/sample-windows.md", RULE, True, 20),
        ("shell.execute", "command_run", "Run", "git log --oneline -3 -- research/pipeline.py",
         "4f2c1a9 Summaries use a configurable sample window\n9b7e0d3 Keep citations with every claim\n"
         "1c5a6f2 Read each source once", True, 110),
    ]
    for number, (method, name, title, target, content, ok, took) in enumerate(nested, 1):
        kind = "command" if name == "command_run" else "read"
        details = {}
        if kind == "command":
            content, outcome = command(content)
            details = {"project_details": {"type": "command", **outcome}}
        elif ok:
            content = read_page(content)
        call(tools_chat, f"call_4:js:{number}", name, title, target, content,
             presentation(kind, title, target, duration_ms=took, parent_call_id="call_4",
                          script_method=method, **details), ok=ok)
    call(tools_chat, "call_4", "exec", "Run code", SCRIPT.splitlines()[0],
         json.dumps({"version": 1, "code": SCRIPT, "model": {"text": SCRIPT_OUTPUT}, "calls": []}),
         presentation("command", "Run code", SCRIPT.splitlines()[0], duration_ms=600,
                      arguments={"code": SCRIPT}))
    for number, title, path, before, after, took in [
        (5, "Edited", "research/pipeline.py", PIPELINE, GUARDED, 300),
        (6, "Wrote", "tests/test_pipeline.py", "", TESTS, 200),
        (7, "Edited", "research/NOTES.md", NOTES_BEFORE, NOTES, 200),
    ]:
        call(tools_chat, f"call_{number}", "file_write" if number == 6 else "file_patch", title,
             path, "", presentation("write" if number == 6 else "edit", title, path,
             duration_ms=took, project_details={"type": "file_edits", "omitted_files": 0,
                 "files": [{"path": path, "before": before, "after": after}]}))
    text, outcome = command(".. [100%]\n2 passed in 1.60s")
    call(tools_chat, "call_8", "command_run", "Run", "pytest tests/test_pipeline.py", text,
         presentation("command", "Run", "pytest tests/test_pipeline.py", duration_ms=1600,
                      project_details={"type": "command", **outcome}))
    call(tools_chat, "call_9", "subagent_start", "Start agent", "Sol", "",
         presentation("delegate", "Start agent", "Sol", duration_ms=6000, arguments={
             "agent_id": "Sol", "task": "Verify the proposed change", "background": False}))
    text, outcome = command(
        "============================= test session starts ==============================\n"
        "platform linux -- Python 3.12.4, pytest-8.3.2, pluggy-1.5.0\n"
        "rootdir: ~/projects/research-lab\ncollected 14 items\n\n"
        "tests/test_pipeline.py ..                                                [ 14%]\n"
        "tests/test_windows.py ....                                                [ 43%]\n"
        "tests/test_provenance.py ......                                          [ 86%]\n"
        "tests/test_report.py ..                                                  [100%]\n\n"
        "============================== 14 passed in 5.62s ==============================\n")
    call(tools_chat, "call_10", "command_run", "Shell", "pytest", text,
         presentation("command", "Shell", "pytest", duration_ms=6200,
                      arguments={"background": True}, project_details={"type": "command", **outcome}))
    say(tools_chat, "assistant", ANSWER)
    say(tools_chat, "assistant", "Background work has finished: Atlas has returned its findings; "
        "`pytest` finished with exit code 0.")

    if script_chat is not None:
        say(script_chat, "user", "Find the callers of summarize and the sample-window rule.")
        say(script_chat, "thinking", "One script can read both files and search the callers at once.")
        say(script_chat, "assistant", "", {"tool_calls": [{"id": "call_9"}]})
        for number, (method, name, title, target, content, ok, took) in enumerate(nested, 1):
            kind = "command" if name == "command_run" else "read"
            call(script_chat, f"call_9:js:{number}", name, title, target,
                 content,
                 presentation(kind, title, target, duration_ms=took, parent_call_id="call_9",
                              script_method=method), ok=ok)
        call(script_chat, "call_9", "exec", "Run code", SCRIPT.splitlines()[0],
             json.dumps({"version": 1, "code": SCRIPT, "model": {"text": SCRIPT_OUTPUT}, "calls": []}),
             presentation("command", "Run code", SCRIPT.splitlines()[0], duration_ms=600,
                          arguments={"code": SCRIPT}))
        say(script_chat, "assistant", "Two callers use it; `research/config.py` does not exist yet.")
    with sqlite3.connect(database, timeout=30) as db:
        db.executemany(
            "insert into messages (chat_id, role, content, tool_name, tool_title, tool_target, "
            "tool_success, provider_payload_json, tool_presentation_json) "
            "values (?, ?, ?, ?, ?, ?, ?, ?, ?)", rows)


def seed_usage_history(database, principal_id, project_id, now):
    """Seed only the disposable daemon's documented usage-observation schema."""
    import sqlite3

    with sqlite3.connect(database, timeout=30) as db:
        for hour in range(24):
            started = now - 30 - hour * 3600
            attempt_id = f"capture-attempt-{hour}"
            logical_id = f"capture-request-{hour}"
            provider, account, label, model = "openai", "capture-personal", "Personal", "DeepSeek V4.1 Flash"
            attempt = {
                "attempt_id": attempt_id, "logical_id": logical_id, "revision": 1,
                "logical_started_at": started, "started_at": started, "observed_at": started + 2,
                "project_id": project_id, "agent_id": "Sisyphus",
                "operation": "chat_completion", "origin": "chat", "outcome": "succeeded",
                "route": {"provider_id": provider, "account_id": account, "account_label": label,
                          "model_id": model, "protocol": "openai_chat_completions"},
                "duration_ms": 1500, "first_token_ms": 220, "generation_ms": 1100,
                "tokens": {"input": 1024, "output": 256, "cached_input": 512, "cache_write": 128,
                           "reasoning": 128, "total": 1280, "cached_input_semantics": "included",
                           "cache_write_semantics": "included", "reasoning_semantics": "included",
                           "source": "capture fixture"},
                "costs": [{"millionths": 2400, "currency": "USD", "basis": "provider_billed",
                           "source": "capture fixture"}],
            }
            db.execute("""
                INSERT INTO provider_usage_attempts (
                    attempt_id, logical_id, principal_id, logical_started_at, started_at, observed_at,
                    revision, provider_id, account_id, model_id, project_id, agent_id,
                    operation, origin, outcome, account_label, payload
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            """, (attempt_id, logical_id, principal_id, started, started, started + 2, 1,
                  provider, account, model, project_id, "Sisyphus", "chat_completion", "chat",
                  "succeeded", label, json.dumps(attempt)))


MOCK_MEMORIES = (
    (10 * 60, ("Rivals", "Northwind"), "Northwind cut its team plan from $15 to $12 a seat."),
    (10 * 60, ("Rivals", "Northwind", "People"),
     "Lena, Northwind\u2019s sales lead, hinted at a new team plan in her newsletter."),
    (41 * 60, ("acme/kanto", "Pricing page"),
     "Pricing page: show the yearly saving next to the price, and fix the Safari toggle jump."),
    (3 * 3600, ("Launch",), "The launch checklist is done except watching replies for the first hour."),
    (86400, ("Study", "Participants"),
     "Three participants dropped out in week 5; their windows stay marked incomplete."),
    (86400, ("acme/kanto", "How to work"),
     "Branch from main as forge/<topic>; run bun test and the type check before a PR."),
    (2 * 86400, ("Study", "Findings"),
     "Reading rhythm looks steadier on days with a run, but only 11 people so far. A guess, not a result."),
    (2 * 86400, ("Study", "Ethics"), "The study\u2019s ethics approval runs out on 30 January."),
    (2 * 86400, ("Habits",), "Reads papers in the evening, usually after 21:00."),
    (2 * 86400, ("Team",), "Scout is fast on rivals and prices; Forge does code and images."),
    (4 * 86400, ("Running",), "Half marathon on 22 March. Long run on Saturdays."),
    (6 * 86400, ("Support", "Refunds"), "Refunds over $200 go to you first."),
    (8 * 86400, ("People", "Dr. Okafor"),
     "Dr. Okafor: reviews the study numbers every Thursday. Wants raw counts next to percentages."),
    (8 * 86400, ("People", "Maya"), "Maya is your sister: allergic to nuts, birthday 14 March."),
)


def seed_mock_memory(database, principal_id, now):
    """The mock's Memory page: the memory agent on, and the 14 things it has learned."""
    import sqlite3
    with sqlite3.connect(database, timeout=30) as db:
        db.execute("insert into memory_settings (id, agent_enabled) values (1, 1) "
                   "on conflict(id) do update set agent_enabled=1, revision=revision+1")
        for index, (age, folders, content) in enumerate(MOCK_MEMORIES):
            stamp = time.strftime("%Y-%m-%d %H:%M:%S", time.gmtime(now - age))
            db.execute(
                "insert into memory_versions (id, version, scope_kind, scope_id, owner_id, title, folder,"
                " kind, applies_when, content, pinned, lifecycle, provenance_json, sources_json,"
                " created_at, updated_at) values (?, 1, 'user', 0, ?, ?, ?, 'fact', null, ?, 0,"
                " 'active', ?, '[]', ?, ?)",
                (f"mock-memory-{index:02}", principal_id, folders[-1], "/".join(folders), content,
                 json.dumps("Learned from a chat"), stamp, stamp))


def seed_mock_usage(database, principal_id, project_id, now):
    """The mock's month of usage on three accounts, through the same observation schema."""
    import math
    import sqlite3

    # Provider, account, label, models, requests, dollars, million tokens, failed and phase:
    # about the mock's $198 over 691 requests and 128M tokens, most of them cached.
    accounts = [("openai", "capture-codex", "OpenAI Codex", ("GPT-6 Astra", "GPT-6.1 Sol"),
                 237, 109.99, 41.7, 0, 0.0),
                ("claude", "capture-claude", "Claude Subscription",
                 ("Claude Opus 5.5", "Claude Sonnet 5.5"), 342, 86.37, 60.0, 39, 2.1),
                ("opencode", "capture-opencode", "OpenCode", ("DeepSeek V4.1 Flash",),
                 137, 2.12, 26.5, 0, 4.2)]
    agents = ("Sisyphus", "Atlas", "Sol")
    with sqlite3.connect(database, timeout=30) as db:
        for provider, account, label, models, count, dollars, millions, failed, phase in accounts:
            weights = [1 + 0.85 * math.sin(index * 0.9 + phase) for index in range(count)]
            scale = sum(weights)
            for index in range(count):
                day = index % 30
                started = now - 600 - day * 86400 - (index * 977) % 80000
                attempt_id = f"capture-{account}-{index}"
                share = weights[index] / scale
                lost = index < failed
                total = 0 if lost else int(millions * 1e6 * share)
                cached = int(total * 0.82)
                output = int(total * 0.016)
                attempt = {
                    "attempt_id": attempt_id, "logical_id": attempt_id, "revision": 1,
                    "logical_started_at": started, "started_at": started, "observed_at": started + 2,
                    "project_id": project_id, "agent_id": agents[index % len(agents)],
                    "operation": "chat_completion", "origin": "chat",
                    "outcome": "failed" if lost else "succeeded",
                    "route": {"provider_id": provider, "account_id": account, "account_label": label,
                              "model_id": models[index % len(models)],
                              "protocol": "openai_chat_completions"},
                    "duration_ms": 1500, "first_token_ms": 220, "generation_ms": 1100,
                    "tokens": {"input": total - output, "output": output, "cached_input": cached,
                               "cache_write": int(total * 0.02), "reasoning": output // 2,
                               "total": total, "cached_input_semantics": "included",
                               "cache_write_semantics": "included", "reasoning_semantics": "included",
                               "source": "capture fixture"},
                    "costs": [] if lost else [{"millionths": int(dollars * 1e6 * share),
                                               "currency": "USD", "basis": "provider_billed",
                                               "source": "capture fixture"}],
                }
                db.execute("""
                    INSERT INTO provider_usage_attempts (
                        attempt_id, logical_id, principal_id, logical_started_at, started_at,
                        observed_at, revision, provider_id, account_id, model_id, project_id,
                        agent_id, operation, origin, outcome, account_label, payload
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                """, (attempt_id, attempt_id, principal_id, started, started, started + 2, 1,
                      provider, account, attempt["route"]["model_id"], project_id,
                      attempt["agent_id"], "chat_completion", "chat", attempt["outcome"], label,
                      json.dumps(attempt)))


def seed_activity(database, chat):
    import sqlite3

    path = "mock/src/desktop/transcript.css"
    check = "bun run test tests/transcript.test.ts"
    output, outcome = command("One check did not pass.", exit_code=1)
    with sqlite3.connect(database, timeout=30) as db:
        def say(role, text):
            return db.execute("insert into messages (chat_id, role, content) values (?, ?, ?)",
                              (chat, role, text)).lastrowid

        def tool(index, name, kind, title, target, text, duration_ms, ok=True, **extra):
            db.execute(
                "insert into messages (chat_id, role, content, tool_name, tool_title, tool_target, "
                "tool_success, provider_payload_json, tool_presentation_json) "
                "values (?, 'tool', ?, ?, ?, ?, ?, ?, ?)",
                (chat, text, name, title, target, int(ok),
                 json.dumps({"tool_call_id": f"activity_{index}"}),
                 presentation(kind, title, target, duration_ms=duration_ms, **extra)))

        say("user", "Keep the chat calm. Details should be there when I need them.")
        seen = say("assistant", "A stable conversation, tabs that do not steal its space, and focused "
                   "dialogs for the details. Returning from Search should restore exactly where you left off."
                   "\n\nMost of the run time goes to the fetch step, which retries slow hosts one at a time. "
                   "Running those retries alongside the rest cuts a full pass from about nine minutes "
                   "to under four without changing the output.")
        say("user", "Tighten the spacing in the reading column.")
        tool(1, "file_read", "read", "Read", path, read_page(".messages { margin: auto; }"), 4000)
        tool(2, "command_run", "command", "Run", check, output, 28000, ok=False,
             project_details={"type": "command", **outcome})
        tool(3, "file_patch", "edit", "Edited", path, "", 4000)
        say("assistant", "The column now keeps 20px between answers and 24px after your messages.")
    return seen


SCREEN_TIMEOUT = 30
SCROLL_TIMEOUT = 90


class CaptureInterrupted(Exception):
    pass


def interrupt_capture(_signum, _frame):
    signal.signal(signal.SIGINT, signal.SIG_IGN)
    signal.signal(signal.SIGTERM, signal.SIG_IGN)
    raise CaptureInterrupted("Couldn't finish the capture recipe. Try again.")


def run(*command, env=None, cwd=None, deadline=None):
    timeout = 30 if deadline is None else min(30, deadline - time.monotonic())
    if timeout <= 0:
        raise subprocess.TimeoutExpired(command, 0)
    return subprocess.run(command, env=env, cwd=cwd, check=True, capture_output=True,
                          text=True, timeout=timeout).stdout.strip()


def near_color_pixels(sample, color, tolerance=24):
    """Count ImageMagick txt: pixels within `tolerance` per channel of `color`.

    Rings and glyphs are antialiased, so their pixels sit near, not exactly on, the token.
    """
    target = [int(color.lstrip("#")[i:i + 2], 16) for i in (0, 2, 4)]
    count = 0
    for match in re.finditer(r"#([0-9A-Fa-f]{6})", sample):
        value = match.group(1)
        if all(abs(int(value[i * 2:i * 2 + 2], 16) - target[i]) <= tolerance for i in range(3)):
            count += 1
    return count


# The header's small type can turn the space in "1 of 2" into a false zero.
# Accept the observed joined token, not a separate "10 of 2".
QUESTION_FIRST_OF_TWO = re.compile(r"\b1(?:\s*of|0of)\s*2\b")


def marker_matches(text, marker, exact=False):
    if isinstance(marker, re.Pattern):
        return bool(marker.fullmatch(text.strip()) if exact else marker.search(text))
    # OCR may insert spaces in small labels, but must find the surface's own words. Inter's
    # capital I is a plain bar, which OCR reads as "|" or "l", and its single-storey a (cv11)
    # often reads as "o", so each of those groups counts as one letter.
    normalize = lambda value: "".join(
        c for c in value.casefold().translate(str.maketrans("|io", "lla")) if c.isalnum())
    if exact:
        return normalize(marker) == normalize(text) or any(
            normalize(marker) == normalize(" ".join(text.split()[prefix:]))
            for prefix in range(1, min(3, len(text.split())))
        )
    return normalize(marker) in normalize(text)


def marker_span(words, marker):
    """Find the matching words, not every control OCR put on the same line."""
    for exact in (True, False):
        for length in range(1, len(words) + 1):
            for start in range(len(words) - length + 1):
                end = start + length
                if marker_matches(" ".join(words[start:end]), marker, exact=exact):
                    return start, end
    return None


def stop(process):
    try:
        os.killpg(process.pid, signal.SIGTERM)
    except ProcessLookupError:
        pass
    try:
        process.wait(timeout=15)
    except subprocess.TimeoutExpired:
        try:
            os.killpg(process.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        process.wait(timeout=5)


def stop_provider(provider):
    errors = []

    def shutdown():
        try:
            provider.stop()
        except Exception as error:
            errors.append(error)

    thread = threading.Thread(target=shutdown, daemon=True)
    thread.start()
    thread.join(timeout=6)
    if thread.is_alive():
        raise RuntimeError("Provider shutdown timed out")
    if errors:
        raise errors[0]


def capture(args, state):
    from capture_inputs import write_private_bus_config
    from fixture_ports import managed_loopback_port

    env = {key: value for key, value in os.environ.items()
           if not key.startswith(("KANTO_", "DIOXUS_", "DX_"))
           and not key.lower().endswith("_proxy")}
    for key in ("DISPLAY", "WAYLAND_DISPLAY", "DBUS_SESSION_BUS_ADDRESS"):
        env.pop(key, None)
    # The one Kanto setting a capture may choose: the browser streams layers, not video.
    if os.environ.get("KANTO_BROWSER_LAYERS") == "1":
        env["KANTO_BROWSER_LAYERS"] = "1"
    for key, directory in (("HOME", "home"), ("XDG_CONFIG_HOME", "config"),
                           ("XDG_DATA_HOME", "data"), ("XDG_CACHE_HOME", "cache"),
                           ("XDG_STATE_HOME", "state"), ("XDG_RUNTIME_DIR", "run")):
        path = state / directory
        path.mkdir(mode=0o700)
        env[key] = str(path)
    # The app draws with the Inter and JetBrains Mono faces built into it. A private config keeps
    # the builder's font cache out of the capture; fallbacks come from the system fonts.
    system = env.get("FONTCONFIG_FILE", "/etc/fonts/fonts.conf")
    (state / "fonts.conf").write_text(
        f'<?xml version="1.0"?><fontconfig><include ignore_missing="yes">{escape(system)}</include>'
        f'<cachedir>{escape(str(state / "cache/fontconfig"))}</cachedir>'
        '</fontconfig>')
    env["FONTCONFIG_FILE"] = str(state / "fonts.conf")
    # Avoid a pool of OCR threads for each image on the shared builder.
    env["OMP_THREAD_LIMIT"] = "1"
    if args.mock_parity:
        # Every key the window gets, with where focus was, for the leader and Escape checks.
        env["KANTO_KEY_TRACE"] = "1"
    if args.surface_selection:
        env["KANTO_CAPTURE_BROWSER_FRAMES"] = "1"
    if args.desk2_failures and "editor-terminal" in args.settings:
        tools = state / "lsp-bin"
        tools.mkdir()
        server = tools / "rust-analyzer"
        fake_server = (Path(__file__).resolve().parents[1] /
                       "backend/runtime/src/projects/language/fake_server.py")
        server.write_text(f"#!{sys.executable}\nimport runpy, sys\nsys.argv = "
                          f"[{str(fake_server)!r}, '--rust-analyzer']\n"
                          f"runpy.run_path({str(fake_server)!r}, run_name='__main__')\n")
        server.chmod(0o700)
        env["PATH"] = str(tools) + os.pathsep + env.get("PATH", "")
    config = state / "config/kanto"
    config.mkdir(mode=0o700)
    # First-run setup opens while setup_seen is false. Only mock-parity shows it (00-setup.png),
    # then skips it; every other recipe starts at the workspace.
    preferences = {"theme": args.theme, "notifications": {"bot_ask": True},
                   "setup_seen": not args.mock_parity}
    if args.mock_parity:
        # The mock's Notifications page: every kind on, the sound off.
        preferences["notifications"] = {kind: True for kind in (
            "completion", "bot_ask", "question", "failure", "schedule", "quota", "reset_expiry")}
    if args.activity_only:
        preferences["tool_calls"] = "minimal"
        preferences["thinking"] = "compressed"
    (config / "desktop-settings.json").write_text(json.dumps(preferences))
    port = managed_loopback_port()
    origin = f"http://localhost:{port}"
    env.update({"KANTO_DATA_DIR": str(state / "data"),
                "KANTO_DAEMON_PORT": str(port),
                "KANTO_DAEMON_EXE": str(args.daemon),
                "LIBGL_ALWAYS_SOFTWARE": "1", "GDK_BACKEND": "x11",
                "GTK_USE_PORTAL": "0", "GIO_USE_VFS": "local",
                "VK_DRIVER_FILES": str(args.vulkan_icd),
                "VK_ICD_FILENAMES": str(args.vulkan_icd)})
    # A private bus without service activation cannot start the user's keyring/portals.
    bus = state / "bus.conf"
    write_private_bus_config(bus, state / "run")
    processes = []
    providers = []
    xvfb = None

    def stop_owned(process):
        if process in processes:
            stop(process)
            processes.remove(process)

    if args.picker_notices:
        # A directory at the destination makes the real atomic save fail.
        (config / "desktop-favorite-models.json").mkdir()
    try:
        with (state / "daemon.log").open("w") as log:
            daemon = subprocess.Popen([str(args.daemon), "--managed-daemon"],
                                      cwd=state, env=env, stdout=log, stderr=log,
                                      start_new_session=True)
        processes.append(daemon)
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}),
                    urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))

        headers = {"Content-Type": "application/json", "Origin": origin}

        def post(path, data, method="POST"):
            request = urllib.request.Request(origin + path, json.dumps(data).encode(), headers, method=method)
            try:
                with opener.open(request, timeout=10) as response:
                    return json.load(response)
            except urllib.error.HTTPError as error:
                # Every "not started/saved: {error}" line then says why the runtime refused.
                body = error.read()[:600].decode("utf-8", "replace").strip()
                error.msg = f"{error.msg} {path}: {body}" if body else f"{error.msg} {path}"
                raise

        token = state / "data/initialization-token"
        deadline = time.monotonic() + 90
        while time.monotonic() < deadline:
            if daemon.poll() is not None:
                raise RuntimeError("Daemon exited during startup")
            if token.is_file():
                try:
                    post("/api/auth/status", {})
                    break
                except (urllib.error.URLError, TimeoutError):
                    pass
            time.sleep(.2)
        else:
            raise RuntimeError("Daemon did not become ready")
        post("/api/provider/setup/complete", {"request": {
            "initialization_token": token.read_text().strip(),
            "username": "capture", "password": secrets.token_urlsafe(24)}})
        binding = post("/api/auth/status", {})["binding"]
        headers.update({"x-kanto-runtime": binding["runtime_id"],
                        "x-kanto-principal": binding["principal_id"],
                        "x-kanto-session": binding["session_id"]})
        # The mock's projects live in ~/projects, so their paths read ~/projects/research-lab.
        project = (state / "home/projects/research-lab" if args.mock_parity
                   else state / "Screenshot project")
        project.mkdir(mode=0o700, parents=True)
        (project / "README.md").write_text("# Screenshot project\n\nDisposable GPUI capture workspace.\n")
        if args.sidebar_only or args.mock_parity:
            branch = "research/sample-integrity" if args.mock_parity else "capture-main"
            run("git", "init", f"--initial-branch={branch}", cwd=project, env=env)
            run("git", "add", "README.md", cwd=project, env=env)
            run("git", "-c", "user.name=Capture fixture", "-c", "user.email=capture@localhost",
                "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null",
                "commit", "-m", "Seed the capture checkout", cwd=project, env=env)
        if args.transcript:
            tools_chat = post("/api/app/chat/create", {"title": "Sample-size guard review"})
            script_chat = post("/api/app/chat/create", {"title": "Script review"})
            seed_transcript(state / "data/kanto.sqlite3", tools_chat, script_chat)
        if args.new_divider:
            import sqlite3
            divider_title = "Tighten the window guard and rerun the checks"
            divider_chat = post("/api/app/chat/create", {"title": divider_title})
            with sqlite3.connect(state / "data/kanto.sqlite3", timeout=30) as db:
                seen = db.execute(
                    "insert into messages (chat_id, role, content) values (?, 'user', ?)",
                    (divider_chat, divider_title),
                ).lastrowid
                db.execute(
                    "insert into messages (chat_id, role, content) values (?, 'assistant', ?)",
                    (divider_chat, ANSWER),
                )
                last = db.execute(
                    "insert into messages (chat_id, role, content) values (?, 'assistant', ?)",
                    (divider_chat, "Background work has finished: Atlas has returned its findings; "
                     "`pytest` finished with exit code 0."),
                ).lastrowid
            post(f"/api/chats/{divider_chat}/read", {"through": seen}, method="PUT")
        chat = post("/api/app/chat/create", {
            "title": ("Review the research pipeline" if args.questions or args.mock_parity
                      else "Screenshot chat")})
        opened_project = post("/api/projects/open", {"target": {"Create": {
            "title": "Research lab" if args.mock_parity else "Screenshot project",
            "path": str(project)}}, "chat_id": chat})
        if args.sidebar_only:
            project_id = opened_project["selection"]["record"]["id"]
            for title in ("Project notes", "Research checklist", "Review results",
                          "Weekly sample review", "Fix the plotting script", "Summarize the field notes",
                          "Compare the two methods", "Draft the lab update"):
                leaf = post("/api/app/chat/create", {"title": title})
                post("/api/projects/open", {"target": {"Saved": project_id}, "chat_id": leaf})
            empty_project = state / "personal"
            empty_project.mkdir()
            post("/api/projects/open", {"target": {"Create": {
                "title": "Personal", "path": str(empty_project)}}, "chat_id": None})
        if args.subagent_bar:
            waiting_chat = post("/api/app/chat/create", {"title": "Waiting for a review"})
            post("/api/projects/open", {"target": {"Saved": opened_project["selection"]["record"]["id"]},
                                        "chat_id": waiting_chat})
        if args.surface_selection:
            (project / "pipeline.py").write_text(
                "def summarize(observations):\n"
                "    window = observations[-30:]\n"
                "    return sum(window)\n"
            )
        if args.quote_selection or args.surface_selection:
            import sqlite3
            with sqlite3.connect(state / "data/kanto.sqlite3", timeout=30) as db:
                db.executemany("insert into messages (chat_id, role, content) values (?, ?, ?)", [
                    (chat, "user", "Review the research pipeline."),
                    (chat, "assistant", "I found one edge case worth tightening: incomplete windows.\n\nThe checks are complete."),
                ])
        if args.composer_mentions:
            import sqlite3
            for path in ("research/pipeline.py", "src/research/pipeline.py",
                         "tests/test_pipeline.py", "data/samples/river.csv"):
                file = project / path
                file.parent.mkdir(parents=True, exist_ok=True)
                file.touch()
            config_view = post("/api/app/configuration/load", {})
            main_agent = next(agent for agent in config_view["agents"] if agent["is_main_agent"])
            config_view["agents"].append(dict(main_agent, id="vega", name="Vega",
                                              is_main_agent=False, is_subagent=True))
            post("/api/app/configuration/save", {"configuration": config_view})
            with sqlite3.connect(state / "data/kanto.sqlite3", timeout=30) as db:
                db.executemany("insert into messages (chat_id, role, content) values (?, ?, ?)", [
                    (chat, "user", "Review the research pipeline. Have another agent check the data assumptions "
                     "and one verify the tests. Keep the changes small."),
                    (chat, "assistant", "The checks are complete."),
                ])
        if args.composer_recall:
            import sqlite3
            with sqlite3.connect(state / "data/kanto.sqlite3", timeout=30) as db:
                db.executemany("insert into messages (chat_id, role, content) values (?, ?, ?)", [
                    (chat, "user", "Check the first draft."),
                    (chat, "user", "Review the research pipeline. Have another agent check the data assumptions "
                     "and one verify the tests. Keep the changes small."),
                    (chat, "assistant", "The checks are complete."),
                ])
        if args.composer_paste:
            import sqlite3
            with sqlite3.connect(state / "data/kanto.sqlite3", timeout=30) as db:
                db.executemany("insert into messages (chat_id, role, content) values (?, ?, ?)", [
                    (chat, "user", "Look at [`research/pipeline.py`#L12-20] and ask **`@Vega`** to check it."),
                    (chat, "assistant", "The checks are complete."),
                    (chat, "user", "> **Quote** — Is this still true?\n"
                     "> I found one edge case worth tightening: incomplete windows\n\nExplain this part."),
                    (chat, "assistant", "I'll review it."),
                    (chat, "user", "> **Pasted**\n> ```\n> Tests passed\n> No warnings\n> ```\n\nCheck these results."),
                ])
        if args.activity_only:
            activity_chat = post("/api/app/chat/create", {"title": "Refine the reading experience"})
            seen = seed_activity(state / "data/kanto.sqlite3", activity_chat)
            post(f"/api/chats/{activity_chat}/read", {"through": seen}, method="PUT")
            live_chat = post("/api/app/chat/create", {"title": "Tighten the window guard"})
        if args.activity_only or args.run_notices:
            failed_chat = post("/api/app/chat/create", {"title": "Compare the source material"})
        if args.run_notices:
            for title in ("Check the docs links", "Draft the release notes"):
                post("/api/app/chat/create", {"title": title})
        worker_rows = args.parity_panels or args.worker_rows or args.subagent_bar
        run_fixture = (args.active_run or args.activity_only or args.run_notices
                       or args.pickers_only or args.shell_only or args.output.name.startswith("full")
                       or args.picker_notices or worker_rows or args.composer_dialogs
                       or args.questions or args.surface_selection or args.quote_selection
                       or args.motion_only or args.mock_parity or args.browser_scroll)
        model_label = "DeepSeek V4.1 Flash" if args.mock_parity else "Research model"
        if (run_fixture or args.settings_failures or args.settings_avatars
                or "models" in (args.settings or ())):
            from tests.native_app_fixture import LoopbackReasoningProvider, MODEL_ID
            from tests.thinking_fixture import sse_data, sse_event

            started_held_workers = False
            started_fast_worker = False

            def worker_response(body):
                nonlocal started_held_workers, started_fast_worker
                tools = [tool["function"]["name"] for tool in body.get("tools", [])]
                if any(message["role"] == "user" and "Check the waiting note" in json.dumps(message.get("content"))
                       for message in body["messages"]):
                    return [sse_event({"content": "Checking."}),
                            sse_event({}, "stop"), sse_data("[DONE]")], True
                if any(message["role"] == "user" and "Wait for one review" in json.dumps(message.get("content"))
                       for message in body["messages"]):
                    tasks = [("check_waiting", "Check the waiting note", False)]
                elif not started_fast_worker:
                    started_fast_worker = True
                    # Wait for the first child via the real tool before starting the held workers.
                    tasks = [("check_fast", "Check the first note", False)]
                elif not started_held_workers and any(
                    message.get("tool_call_id") == "check_fast"
                    for message in body["messages"] if message["role"] == "tool"
                ):
                    started_held_workers = True
                    tasks = [("check_running", "Check the second note", True),
                             ("check_stopped", "Check the third note", True)]
                else:
                    return [sse_event({"content": "Review complete."}),
                            sse_event({}, "stop"), sse_data("[DONE]")], started_held_workers
                if "subagent_start" not in tools:
                    raise RuntimeError(f"Subagent tool missing; offered {tools!r}")
                calls = [{"index": i, "id": call_id, "type": "function", "function": {
                    "name": "subagent_start",
                    "arguments": json.dumps({"agent_id": worker["id"], "task": task, "background": background})
                }} for i, (call_id, task, background) in enumerate(tasks)]
                chunks = [sse_event({"tool_calls": [call]}) for call in calls]
                return chunks + [sse_event({}, "tool_calls"), sse_data("[DONE]")], False

            def question_response(body):
                turn = len(provider.requests)
                if turn == 1:
                    questions = [
                        {"question": "Two windows are just under the minimum. What should happen to them?",
                         "options": [{"label": "Mark them provisional", "description": "Keep the data and flag it for review."},
                                     {"label": "Drop them"}, {"label": "Keep them as final"}]},
                        {"question": "Where should the rule be noted?",
                         "options": [{"label": "research/NOTES.md"}, {"label": "README.md"}]},
                    ]
                elif turn == 2:
                    questions = [{"question": "Which sample should the regression check use?",
                                  "options": [{"label": "The 2025 holdout"}, {"label": "A fresh 2026 split"}]}]
                elif turn == 3:
                    questions = [{"question": "Which notes should I review?",
                                  "options": [{"label": "Research notes"}, {"label": "Project notes"}]}]
                elif turn == 4:
                    questions = [{"question": "Should I record the check?",
                                  "options": [{"label": "Record it"}, {"label": "Do not record it"}]}]
                else:
                    return [sse_event({"content": "Review complete."}),
                            sse_event({}, "stop"), sse_data("[DONE]")], False
                assert any(tool["function"]["name"] == "ask_user" for tool in body.get("tools", []))
                call = {"index": 0, "id": f"question_{turn}", "type": "function",
                        "function": {"name": "ask_user", "arguments": json.dumps({"questions": questions})}}
                return [sse_event({"tool_calls": [call]}), sse_event({}, "tool_calls"), sse_data("[DONE]")], False

            def selection_response(_):
                return [sse_event({"content": "I'll check the selected lines."}),
                        sse_event({}, "stop"), sse_data("[DONE]")], False

            def stop_response(_):
                return [sse_event({"reasoning_content": "I’ll check the assumptions first."}),
                        sse_event({"content": "The checks are complete."}),
                        sse_event({}, "stop"), sse_data("[DONE]")], True

            response = (worker_response if worker_rows else question_response if args.questions
                        else stop_response if args.active_run
                        else selection_response if args.surface_selection or args.quote_selection else None)
            # Mock parity holds its bots' runs for half an hour, so every one is still going when
            # the Dashboard is taken.
            hold = (1800 if args.mock_parity else True) if run_fixture and response is None else False
            # The mock's DeepSeek V4.1 Flash has four efforts; its Kanto bot runs at Medium.
            provider = LoopbackReasoningProvider(
                response=response, name=model_label, model_id=MODEL_ID, hold=hold,
                **({"efforts": ("low", "medium", "high", "max")} if args.mock_parity else {}))
            providers.append(provider)
            provider.start()
            retry_account = post("/api/provider/accounts/connect", {"request": {
                "operation_id": "capture-provider", "expected_revision": None, "id": "",
                "provider_id": "custom",
                "label": "Personal" if args.settings_failures or args.mock_parity else "Owned fixture",
                "credential": provider.credential()}})
        if args.settings_failures:
            env["KANTO_CAPTURE_SETTINGS_FAILURES"] = "1"
            if "models" in (args.settings or ()):
                configuration = post("/api/app/configuration/load", {})
                configuration["default_runtime"] = {
                    "agent_id": "", "provider_id": "custom", "model_id": MODEL_ID,
                    "thinking_variant": "Default"}
                post("/api/app/configuration/save", {"configuration": configuration})
                post("/api/provider/pools/save", {"request": {
                    "pool_id": None, "expected_revision": 0,
                    "draft": {"slug": "personal-pool", "label": "Personal pool", "description": "",
                              "paused": False, "members": [], "aliases": [], "strategy": "quota_aware",
                              "max_alternates": 2,
                              "limits": {"concurrent_operations": 1, "physical_attempts": None,
                                         "reserved_tokens": None}}}})
        if run_fixture:
            configuration = post("/api/app/configuration/load", {})
            agents = post("/api/app/agents", {})
            agent = next(agent for agent in agents if agent["is_main_agent"])
            if worker_rows:
                # Agent names are unique and the built-in reviewer starts as "Reviewer".
                next(a for a in configuration["agents"] if a["id"] == "reviewer")["name"] = "Auto review"
                worker = dict(agent, id="note-reviewer", name="Reviewer", is_main_agent=False,
                              is_subagent=True, provider="custom", model=MODEL_ID,
                              default_thinking_variant="Default", model_selection=None, tail=None,
                              tools=None)
                configuration["agents"].append(worker)
                configuration["preferences"]["subagents_enabled"] = True
            # The mock's pill reads Sisyphus · DeepSeek V4.1 Flash · High.
            configuration["default_runtime"] = {
                "agent_id": agent["id"], "provider_id": "custom", "model_id": MODEL_ID,
                "thinking_variant": "High" if args.mock_parity else "Default"}
            post("/api/app/configuration/save", {"configuration": configuration})
            if args.mock_parity or args.questions or worker_rows:
                snapshot = post("/api/app/model-rules/load", {})
                defaults = snapshot["rules"].setdefault("*", {})
                if args.mock_parity:
                    # The mock's Defaults for every model: DeepSeek V4.1 Flash writes the summaries.
                    defaults["summary_model"] = {
                        "kind": "model", "provider_id": "custom", "model_id": MODEL_ID}
                if args.questions or worker_rows:
                    # Codemode is a model rule (default Only, which offers just exec); these
                    # fixtures call ask and subagent_start directly.
                    defaults["codemode"] = "off"
                post("/api/app/model-rules/save", {"snapshot": snapshot})
            def start_run(chat_id, prompt):
                return post("/api/v2/agent/run/start", {"request": {
                    "chat_id": chat_id, "prompt": prompt, "access_scope": "read_only",
                    "agent_id": agent["id"], "preferred_provider_id": "custom",
                    "preferred_model_id": MODEL_ID}})
            if args.active_run or args.questions:
                start_run(chat, "Review the research pipeline" if args.questions else "Wait for Stop")
        if args.settings_avatars:
            # The private desktop registry has one paired, offline peer alongside the local machine.
            env["KANTO_CLIENT_DIR"] = str(state / "data")
            profiles = state / "data/client-profiles.json"
            profiles.write_text(json.dumps([{
                "profile": {"id": "research", "label": "Research VPS", "endpoint_id": "",
                            "endpoint_fingerprint": "", "device_id": "", "user_id": "", "role": "owner"},
                "endpoint_ticket": "",
            }]))
            profiles.chmod(0o600)
            configuration = post("/api/app/configuration/load", {})
            configuration["machine_name"] = "studio"
            agent = next(agent for agent in configuration["agents"] if agent["name"] == "Sisyphus")
            agent_id = agent["id"]
            agent["is_subagent"] = True
            post("/api/app/configuration/save", {"configuration": configuration})
            post("/api/bots/create", {"draft": {"name": "Kanto", "agent_id": agent_id,
                                              "avatar_seed": "kanto",
                                              "instructions": "Be clear, helpful, and precise."}})
        if args.desk2_failures and "bots" in args.settings:
            configuration = post("/api/app/configuration/load", {})
            agent = next(agent for agent in configuration["agents"] if agent["is_main_agent"])
            post("/api/bots/create", {"draft": {"name": "Reviewer", "agent_id": agent["id"]}})
        if args.desk2_failures:
            env["KANTO_CAPTURE_SETTINGS_FAILURES"] = "1"
        if args.mock_parity:
            # The mock's fixtures: three projects, chats in and outside them, a transcript, two
            # bots, a day of usage and a second machine.
            import sqlite3
            research_id = opened_project["selection"]["record"]["id"]
            guard_chat = post("/api/app/chat/create", {"title": "Sample-size guard review"})
            post("/api/projects/open", {"target": {"Saved": research_id}, "chat_id": guard_chat})
            kanto_dir = state / "home/projects/kanto"
            kanto_dir.mkdir()
            branch_chat = post("/api/app/chat/create", {"title": "Push the reading-rhythm branch"})
            kanto_project = post("/api/projects/open", {"target": {"Create": {
                "title": "Kanto", "path": str(kanto_dir)}}, "chat_id": branch_chat})
            reading_chat = post("/api/app/chat/create", {"title": "Refine the reading experience"})
            post("/api/projects/open", {"target": {"Saved": kanto_project["selection"]["record"]["id"]},
                                        "chat_id": reading_chat})
            # Not state/"home" itself: that is $HOME for the app.
            home_dir = state / "home/projects/home"
            home_dir.mkdir()
            home_project = post("/api/projects/open", {"target": {"Create": {
                "title": "Home", "path": str(home_dir)}}, "chat_id": None})
            # The mock's skills, in the folders the daemon reads: personal ones in its own skills
            # folder, ~/.claude/skills and ~/.agents/skills, project ones in .agents or .claude.
            research_dir = state / "home/projects/research-lab"
            for folder, name, description in (
                    (state / "home/.claude/skills", "pdf", "Read, fill, split and merge PDF files"),
                    (state / "data/skills", "frontend-design",
                     "Build web pages that avoid stock template looks"),
                    (state / "data/skills", "commit-messages",
                     "Write short commit messages in the repo’s own style"),
                    (state / "home/.agents/skills", "release-notes",
                     "Draft release notes from merged pull requests"),
                    (research_dir / ".agents/skills", "sensor-windows",
                     "Summarize sensor windows with the lab’s integrity checks"),
                    (research_dir / ".claude/skills", "pdf",
                     "Read lab reports and pull tables out of PDF appendices"),
                    (kanto_dir / ".agents/skills", "svelte-mock",
                     "Change the design mock and screenshot it headless"),
                    (kanto_dir / ".agents/skills", "vps-build",
                     "Run cargo builds and tests on the build server")):
                skill_dir = folder / name
                skill_dir.mkdir(parents=True, exist_ok=True)
                (skill_dir / "SKILL.md").write_text(
                    f"---\nname: {name}\ndescription: {description}\n---\n\n# {name}\n\n{description}.\n",
                    encoding="utf-8")
            post("/api/settings/skills/enable", {"request": {"name": "release-notes", "enabled": False}})
            # The mock's everyday chats outside any project, with its ages in minutes.
            loose = [("Fetch the 2024 figures", 23), ("Plan the Lisbon trip", 60),
                     ("Regex for ISO dates", 3 * 60), ("Reply to the landlord", 24 * 60),
                     ("Why is this query slow?", 25 * 60), ("Books like Piranesi", 3 * 24 * 60),
                     ("Sourdough timings", 4 * 24 * 60)]
            loose_ids = [(post("/api/app/chat/create", {"title": title}), age) for title, age in loose]
            # The research chat is the mock's showcase: agents, reads, edits and checks, with the
            # changed files in the project for its Editor.
            seed_transcript(state / "data/kanto.sqlite3", chat)
            for path, text in (("research/pipeline.py", GUARDED), ("tests/test_pipeline.py", TESTS),
                               ("research/NOTES.md", NOTES)):
                (project / path).parent.mkdir(parents=True, exist_ok=True)
                (project / path).write_text(text)
            with sqlite3.connect(state / "data/kanto.sqlite3", timeout=30) as db:
                read_through = db.execute("select max(id) from messages where chat_id=?", (chat,)).fetchone()[0]
                # The branch chat has a reply you haven't read: its row wears the blue dot.
                db.execute("insert into messages (chat_id, role, content) values (?, 'user', ?)",
                           (branch_chat, "Push the reading-rhythm branch."))
                db.execute("insert into messages (chat_id, role, content) values (?, 'assistant', ?)",
                           (branch_chat, "Pushed reading-rhythm; the checks are running."))
            seed_mock_usage(state / "data/kanto.sqlite3", binding["principal_id"],
                            str(research_id), int(time.time()))
            seed_mock_memory(state / "data/kanto.sqlite3", binding["principal_id"], int(time.time()))
            # The mock's paired device: the Kanto app. It never connects, so its secret is a stand-in.
            with sqlite3.connect(state / "data/kanto.sqlite3", timeout=30) as db:
                db.execute(
                    "insert into iroh_devices (id, endpoint_id, user_id, device_name, auth_secret_hash,"
                    " enabled, created_at, last_seen_at) values (?, ?, ?, 'Kanto app', ?, 1, ?, ?)",
                    ("mock-device-app", secrets.token_hex(32), binding["principal_id"],
                     secrets.token_hex(32), int(time.time()) - 86400, int(time.time()) - 3600))
            env["KANTO_CLIENT_DIR"] = str(state / "data")
            profiles = state / "data/client-profiles.json"
            # The mock's machines: Research VPS and the Xiaomi phone. With no endpoint they are
            # offline here; the mock's Research VPS is online.
            profiles.write_text(json.dumps([{
                "profile": {"id": machine_id, "label": label, "endpoint_id": "",
                            "endpoint_fingerprint": "", "device_id": "", "user_id": "", "role": "owner"},
                "endpoint_ticket": "",
            } for machine_id, label in (("research", "Research VPS"), ("xiaomi", "Xiaomi"))]))
            profiles.chmod(0o600)
            configuration = post("/api/app/configuration/load", {})
            configuration["machine_name"] = "studio"
            # The mock's General page: "Your name" is studio.
            configuration["preferences"]["display_name"] = "studio"
            # The mock's two subagents beside Sisyphus.
            sisyphus = next(agent for agent in configuration["agents"] if agent["is_main_agent"])
            # Sisyphus as the mock has it: its own model, effort and prompt, and no description.
            sisyphus.update(
                provider="custom", model=MODEL_ID, model_selection=None, description="",
                default_thinking_variant="High",
                prompt="Work carefully. Keep me posted without narrating every lookup.\n"
                       "When a step fails, say what you tried and what you will try next.")
            for agent_id, name, description, prompt, effort in (
                    ("atlas", "Atlas", "Researches and cites sources",
                     "You research for other agents. Return findings, where sources disagree, and links.\n"
                     "Stop at five good sources.", "Medium"),
                    ("sol", "Sol", "Checks work on its own",
                     "You check work on your own. Never change the code you are checking.\n"
                     "Say *pass* or *fail* first, then why.", "High")):
                if all(agent["id"] != agent_id and agent["name"] != name
                       for agent in configuration["agents"]):
                    configuration["agents"].append(dict(
                        sisyphus, id=agent_id, name=name, description=description, prompt=prompt,
                        is_main_agent=False, is_subagent=True, provider="custom", model=MODEL_ID,
                        default_thinking_variant=effort, model_selection=None, tail=None, tools=None))
            post("/api/app/configuration/save", {"configuration": configuration})
            # The mock's Media & voice: the microphone records from the system default.
            media = post("/api/settings/media/load", {})
            media = media.get("Ok", media)
            media["settings"]["privacy"]["allow_microphone"] = True
            post("/api/settings/media/save", {"request": {
                "expected_revision": media["revision"], "settings": media["settings"]}})
            # The mock's prompt library: Kanto's compaction prompt plus these eleven.
            sample_prompts = [
                ("be-brief", "Be brief", "Answer short first, then the detail.\nOffer more; don\u2019t dump it.\nNo preamble, no recap of the question."),
                ("ask-first", "Ask before guessing", "If you\u2019re not sure what I mean, ask **one** short question before you start.\nNever guess at money, dates or names."),
                ("research-rigor", "Research rigor", "Keep findings apart from guesses.\nSay how sure you are, in plain words: \u201csure\u201d, \u201clikely\u201d, \u201ca hunch\u201d.\nWhen two sources disagree, show both."),
                ("code-reviewer", "Code reviewer", "Read the diff twice before you comment.\nRun the tests before you say it works.\nBugs first, then risks, then style. Skip nits unless asked."),
                ("write-like-pm", "Write like a PM", "Lead with the decision, then why, then what happens next.\nDates as {{today}}-style ISO dates. One page at most."),
                ("stay-in-budget", "Stay in budget", "This chat has {{budget}} to spend.\nIf the next step would pass it, stop and ask first."),
                ("house-charts", "House chart style", "Tables over charts unless the trend is the point.\nDates as YYYY-MM-DD, money in USD, one decimal.\nLabel every axis."),
                ("mock-first", "Mock first", "In {{project}}, change the design mock before any app code.\nScreenshot it headless at 1440 and 390, dark and light, and look at every shot."),
                ("codemode-guide", "Codemode guide", "You have one tool, exec, which runs JavaScript with every other tool available as a function: await file.read(path), await shell.run(cmd), await user.ask(question).\nBatch related calls in one script and return only what you need."),
                ("cite-sources", "Cite sources", "Link every claim to the page it came from.\nNo link, no claim."),
                ("support-voice", "Support voice", "Warm, plain and short. Use the customer\u2019s name once.\nSay what happens next and when.\nSign off as {{bot}} from the help desk."),
            ]
            library = post("/api/app/prompts/list", {})
            library = library.get("Ok", library)
            for prompt_id, name, body in sample_prompts:
                library = post("/api/app/prompts/save", {"request": {
                    "expected_revision": library["revision"], "id": prompt_id, "name": name,
                    "kind": "system", "body": body, "everyone": [],
                }})
                library = library.get("Ok", library)
            main_agent = next(agent for agent in configuration["agents"] if agent["is_main_agent"])
            # The mock's seven bots, newest first as Settings lists them. Each but Nova has its own
            # chat running the work its row names, with the replies you haven't read; three group
            # chats sit between them. Ages are a minute or so under the mock's, for the time the
            # capture takes to reach the Bots list.
            sample_bots = [("Orion", "Update the launch checklist", 0, 2, ["BUFFER_TOKEN"]),
                           ("Research companion", "Sum up this week's leakage papers", 6, 1,
                            ["SEMANTIC_SCHOLAR_KEY"]),
                           ("Forge", "Fix the Safari toggle jump", 39, 0, ["BUILD_BOX_SSH_KEY"]),
                           ("Juno", "Answer the refund request #4821", 10, 1, ["SUPPORT_MAIL_LOGIN"]),
                           ("Kanto", "Check the build after the Rust update", 10, 1, []),
                           ("Scout", "Rival prices", 0, 2, ["NORTHWIND_LOGIN"]),
                           ("Nova", None, None, 0, [])]
            # The mock's secrets: seven of yours, the Acme namespace's two (given to no project) and
            # Kanto's own GitHub token. Your GitHub token runs out in three days and five hours,
            # the Buffer one in forty days.
            kanto_directory = kanto_project["selection"]["directory"]["id"]
            acme = post("/api/settings/secrets/spaces/save", {"id": None, "name": "Acme"})
            acme = acme.get("Ok", acme)
            yours = {"kind": "you"}
            in_acme = {"kind": "space", "id": acme["id"]}
            in_kanto = {"kind": "project", "id": kanto_directory}
            sample_secrets = [("GITHUB_TOKEN", {"kind": "token"}, yours),
                              ("NORTHWIND_LOGIN", {"kind": "account", "username": "scout@acme.dev", "note": ""}, yours),
                              ("SEMANTIC_SCHOLAR_KEY", {"kind": "token"}, yours),
                              ("BUFFER_TOKEN", {"kind": "token"}, yours),
                              ("SUPPORT_MAIL_LOGIN", {"kind": "account", "username": "support@acme.dev", "note": ""}, yours),
                              ("BUILD_BOX_SSH_KEY", {"kind": "ssh"}, yours),
                              ("SLACK_TOKEN", {"kind": "token"}, yours),
                              ("ACME_API_KEY", {"kind": "token"}, in_acme),
                              ("ACME_ADMIN_LOGIN", {"kind": "account", "username": "ops@acme.dev", "note": ""}, in_acme),
                              ("GITHUB_TOKEN", {"kind": "token"}, in_kanto)]
            saved_secrets = {}
            expiry = {"GITHUB_TOKEN": int(time.time()) + 3 * 86400 + 5 * 3600,
                      "BUFFER_TOKEN": int(time.time()) + 40 * 86400}
            # Secrets list by id, so the ids keep the mock's order.
            for index, (name, metadata, owner) in enumerate(sample_secrets):
                try:
                    saved = post("/api/settings/secrets/save", {"request": {
                        "id": f"secret-{index:04x}{secrets.randbits(112):028x}", "expected_revision": None,
                        "definition": {"name": name, "metadata": metadata, "owner": owner,
                                       "consumers": [],
                                       "expires_at": expiry.get(name) if owner is yours else None},
                        "replacement": "capture-" + secrets.token_hex(8)}})
                    saved = saved.get("Ok", saved)
                    if owner is yours:
                        saved_secrets[name] = saved["reference"]["id"]
                    # The mock gives your Semantic Scholar key to Research lab.
                    if owner is yours and name == "SEMANTIC_SCHOLAR_KEY":
                        post("/api/settings/secrets/projects/grant", {"request": {
                            "reference": saved["reference"],
                            "project": {"project_id": research_id,
                                        "directory_id": opened_project["selection"]["directory"]["id"]},
                            "granted": True}})
                except urllib.error.HTTPError as error:
                    print(f"secret {name} not saved: {error}", flush=True)
            # bot-sample.ts: Scout and Forge run in Podman with a desktop, the rest in the default
            # sandbox; each is given the projects of yours the mock gives it (the projects bots
            # made themselves need a bot run to exist, so they are left out), and Kanto any project.
            research_directory = opened_project["selection"]["directory"]["id"]
            podman = {"kind": "container", "network": True, "desktop": True}
            bot_engines = {"Scout": podman, "Forge": podman}
            bot_projects = {"Scout": [research_directory, kanto_directory],
                            "Forge": [kanto_directory, research_directory],
                            "Kanto": [kanto_directory, research_directory],
                            "Orion": [kanto_directory],
                            "Juno": [kanto_directory]}
            bot_ids = {}
            bot_chats = []
            bot_chat_of = {}
            for rank, (name, work, age, unread, needs) in enumerate(sample_bots):
                bot = post("/api/bots/create", {"draft": {
                    "name": name, "agent_id": main_agent["id"],
                    # The mock's Kanto bot runs Sisyphus at Medium.
                    **({"thinking_variant": "Medium"} if name == "Kanto" else {}),
                    "secrets": [{"id": saved_secrets[need]} for need in needs if need in saved_secrets],
                    **({"engine": bot_engines[name]} if name in bot_engines else {}),
                    "projects": [{"projectId": directory} for directory in bot_projects.get(name, [])],
                    "anyProject": name == "Kanto",
                    "avatar_seed": name.lower().replace(" ", "-")}})
                bot_ids[name] = bot["id"]
                with sqlite3.connect(state / "data/kanto.sqlite3", timeout=30) as db:
                    db.execute("update bots set created_at=created_at-? where id=?", (rank * 1000, bot["id"]))
                if work is None:
                    continue
                # The mock names two of these chats apart from the work they run.
                title = {"Orion": "Launch week", "Scout": "Morning price check"}.get(name, work)
                bot_chat = post("/api/app/chat/create", {"title": title})
                with sqlite3.connect(state / "data/kanto.sqlite3", timeout=30) as db:
                    db.execute("insert into chat_bots (chat_id, bot_id, position) values (?, ?, 0)",
                               (bot_chat, bot["id"]))
                    asked = db.execute(
                        "insert into messages (chat_id, role, content) values (?, 'user', ?)",
                        (bot_chat, work + ".")).lastrowid
                    db.executemany(
                        "insert into messages (chat_id, role, content, bot_id) values (?, 'assistant', ?, ?)",
                        [(bot_chat, f"Update {n + 1} on: {work}.", bot["id"]) for n in range(unread)])
                post(f"/api/chats/{bot_chat}/read", {"through": asked}, method="PUT")
                bot_chats.append((bot_chat, work, age))
                bot_chat_of[name] = bot_chat
            groups = [("Launch team", ("Orion", "Scout", "Forge", "Kanto"), "Orion",
                       "Will do. I'll post it here by 20:00.", 16),
                      ("Release notes", ("Juno", "Forge"), "Juno",
                       "Draft is in the doc. Forge checked the version numbers.", 6 * 60),
                      ("Pricing check", ("Scout", "Juno", "Research companion"), "Scout",
                       "Two prices changed since Monday.", 3 * 60)]
            for title, members, speaker, line, age in groups:
                group_chat = post("/api/app/chat/create", {"title": title})
                with sqlite3.connect(state / "data/kanto.sqlite3", timeout=30) as db:
                    db.executemany("insert into chat_bots (chat_id, bot_id, position) values (?, ?, ?)",
                                   [(group_chat, bot_ids[member], index)
                                    for index, member in enumerate(members)])
                    said = db.execute(
                        "insert into messages (chat_id, role, content, bot_id) values (?, 'assistant', ?, ?)",
                        (group_chat, line, bot_ids[speaker])).lastrowid
                post(f"/api/chats/{group_chat}/read", {"through": said}, method="PUT")
                bot_chats.append((group_chat, None, age))
            # The projects the mock's bots made. A bot makes its projects in its own home folder
            # (data/bots/<id>/home); runs refuse a bot-made project anywhere else.
            made = {}
            for title, folder, maker in (("Competitor watch", "competitor-watch", "Scout"),
                                         ("Reading list", "reading-list", "Research companion"),
                                         ("Launch plan", "launch-plan", "Orion"),
                                         ("Help center", "help-center", "Juno")):
                bot_home = state / "data/bots" / bot_ids[maker] / "home"
                bot_home.mkdir(mode=0o700, parents=True, exist_ok=True)
                folder_path = bot_home / folder
                folder_path.mkdir()
                opened = post("/api/projects/open", {"target": {"Create": {
                    "title": title, "path": str(folder_path)}}, "chat_id": None})
                with sqlite3.connect(state / "data/kanto.sqlite3", timeout=30) as db:
                    db.execute("update projects set made_by=? where id=?",
                               (bot_ids[maker], opened["selection"]["record"]["id"]))
                    # The maker's chat works there, so its Dashboard row reads "Competitor watch ·
                    # asked by Scout". A bot-made project stays out of the sidebar's Projects.
                    if maker in bot_chat_of:
                        db.execute("update chats set project_id=? where id=?",
                                   (opened["selection"]["record"]["id"], bot_chat_of[maker]))
                made[title] = opened["selection"]["directory"]["id"]
            directories = {"Research lab": opened_project["selection"]["directory"]["id"],
                           "Kanto": kanto_directory, **made}
            # The mock's schedules: yours, then each bot's, as bot-sample.ts lists them.
            week = ("sunday", "monday", "tuesday", "wednesday", "thursday", "friday", "saturday")
            sample_schedules = [
                ("Morning research review", "Summarize yesterday's findings and open questions.",
                 None, "Research lab", "09:00", None, "ask_each_time"),
                ("Evening paper digest", "List today's new papers on holdout leakage with one line each.",
                 "Research companion", "Research lab", "16:30", None, "run_by_itself"),
                ("Docs link check", "Check the documentation links and report any broken URLs.",
                 None, "Kanto", "08:00", None, "run_by_itself"),
                ("Weekly reading pass", "Read the chat screens on a phone and a laptop and list what feels cramped.",
                 None, "Kanto", "17:00", [1], "ask_each_time"),
                ("Morning price check", "Check the four pricing pages and add anything new to the log.",
                 "Scout", "Competitor watch", "07:00", None, "run_by_itself"),
                ("Weekly price report", "Write the week's price changes to #market-watch.",
                 "Scout", "Competitor watch", "08:30", [1], "run_by_itself"),
                ("Nightly tests", "Run the full test suite and fix anything that broke.",
                 "Forge", "Kanto", "02:00", None, "run_by_itself"),
                ("Update dependencies", "Update dependencies and open a PR if the tests pass.",
                 "Forge", "Kanto", "18:00", [5], "run_by_itself"),
                ("Check the nightly tests", "Read the nightly test report and fix what broke.",
                 "Kanto", "Kanto", "08:00", None, "run_by_itself"),
                ("Weekly digest", "Sum up the week's merged PRs and open questions.",
                 "Kanto", "Research lab", "17:00", [5], "run_by_itself"),
                ("Sort the reading list", "Sort new papers into the reading list by topic.",
                 "Research companion", "Reading list", "10:00", [0], "run_by_itself"),
                ("Launch stand-up notes", "Collect what moved on the checklist and post it in #launch.",
                 "Orion", "Launch plan", "09:30", [1, 2, 3, 4, 5], "run_by_itself"),
                ("Go or no-go check", "Check every launch item is done and say go or no-go.",
                 "Orion", "Launch plan", "09:00", [4], "run_by_itself"),
                ("Sort the support inbox", "Tag new support mail and draft replies to the easy ones.",
                 "Juno", "Help center", "08:00", [1, 2, 3, 4, 5], "run_by_itself"),
                ("Weekly FAQ update", "Add the week's most asked questions to the FAQ.",
                 "Juno", "Help center", "16:00", [4], "run_by_itself"),
            ]
            # In the mock Docs link check failed this morning and Morning research review waits for
            # your OK. Both are first due a few seconds from now, Docs link check while the provider
            # refuses, then move back to their own times before the bots' runs start.
            early_schedules = []
            def schedule_request(schedule_id, revision, name, prompt, bot, project, time_of_day,
                                 days, approval):
                hour, minute = (int(part) for part in time_of_day.split(":"))
                clock = {"timezone": "UTC", "hour": hour, "minute": minute,
                         "ambiguous": "earlier", "gap": "next_valid"}
                timing = ({"kind": "weekly", "days": [week[day] for day in days], **clock}
                          if days else {"kind": "daily", **clock})
                return {"request": {
                        "id": schedule_id, "expected_revision": revision, "definition": {
                            "name": name, "prompt": prompt,
                            "project_directory_id": directories[project],
                            "approval": approval, "bot_id": bot_ids[bot] if bot else None,
                            "agent_id": None,
                            "selection": {"kind": "direct", "provider_id": "custom",
                                          "account_id": retry_account["id"], "model_id": MODEL_ID},
                            "access_scope": "auto_review", "timing": timing,
                            "overlap": "skip_while_active", "missed": {"kind": "skip"},
                            "limits": {"model_attempts": 4, "tool_calls": 8, "parallel_workers": 1,
                                       "elapsed_seconds": 300},
                            "paused": False}}}
            soon = time.gmtime((int(time.time()) + 15) // 60 * 60 + 60)
            for index, sample in enumerate(sample_schedules):
                # Schedules list by id, so ids in the mock's order keep its order at equal times.
                schedule_id = str(uuid.UUID(int=(index << 96) | (uuid.uuid4().int & ((1 << 96) - 1))))
                due = sample
                if sample[0] in ("Docs link check", "Morning research review"):
                    due = (*sample[:4], f"{soon.tm_hour:02d}:{soon.tm_min:02d}", *sample[5:])
                try:
                    view = post("/api/settings/schedules/save", schedule_request(schedule_id, 0, *due))
                    if due is not sample:
                        provider.fault = lambda: (400, "invalid_request", None)
                        early_schedules.append((schedule_id, view.get("Ok", view)["revision"], sample))
                except urllib.error.HTTPError as error:
                    print(f"schedule {sample[0]!r} not saved: {error}", flush=True)
            # The mock's prompt stacks, so the library cards say who uses each prompt. Its memory
            # blocks have no counterpart here.
            def own():
                return {"id": "own", "part": "system", "on": True, "kind": "own"}
            def linked(block_id, prompt_id, part="system"):
                return {"id": block_id, "part": part, "on": True, "kind": "linked", "prompt_id": prompt_id}
            def copied(block_id, prompt_id, body, source=None):
                return {"id": block_id, "part": "system", "on": True, "kind": "copy",
                        "prompt_id": prompt_id, "body": body, "from": source}
            def text(block_id, name, body, part="system"):
                return {"id": block_id, "part": part, "on": True, "kind": "text",
                        "name": name, "body": body, "from": None}
            sample_stacks = [
                ({"kind": "agent", "id": sisyphus["id"]}, 3, [
                    own(), linked("sis-ask", "ask-first"),
                    text("sis-plan", "Check the plan", "Look at the plan. Is the next step still the right "
                         "one? If not, say so before you go on.", "reminder")]),
                ({"kind": "agent", "id": "atlas"}, 1, [
                    own(), linked("atlas-rigor", "research-rigor"), linked("atlas-cite", "cite-sources"),
                    text("atlas-open", "Open questions", "List what is still unsure before you finish.",
                         "reminder")]),
                ({"kind": "agent", "id": "sol"}, 1, [
                    own(), linked("sol-review", "code-reviewer"),
                    text("sol-tests", "Run the tests", "Run the tests before you say it works.", "reminder")]),
                ({"kind": "bot", "id": bot_ids["Scout"]}, 5, [
                    linked("scout-rigor", "research-rigor"),
                    copied("scout-cite", "cite-sources", "Link every price to the page it came from, with "
                           "the date you saw it.\nNo link, no claim."),
                    own(), linked("scout-budget", "stay-in-budget", "reminder")]),
                ({"kind": "bot", "id": bot_ids["Forge"]}, 2, [
                    own(), copied("forge-review", "code-reviewer", "Read the diff twice before you comment.\n"
                                  "Run the tests before you say it works, in the Podman box, not on the host.\n"
                                  "Bugs first, then risks, then style.", "Sol"),
                    text("forge-tests", "Tests still green", "Before you say a step is done, run the tests "
                         "that cover it.", "reminder")]),
                ({"kind": "bot", "id": bot_ids["Orion"]}, 1, [
                    own(), linked("orion-pm", "write-like-pm"),
                    text("orion-date", "Launch date", "The launch is Friday 10:00. Check every plan "
                         "against it.", "reminder")]),
                ({"kind": "bot", "id": bot_ids["Juno"]}, 0, [
                    linked("juno-voice", "support-voice"), own(), linked("juno-ask", "ask-first")]),
                ({"kind": "bot", "id": bot_ids["Research companion"]}, 1, [
                    own(), linked("rc-rigor", "research-rigor"),
                    copied("rc-charts", "house-charts", "Tables over charts.\nDates as YYYY-MM-DD."),
                    linked("rc-cite", "cite-sources", "reminder")]),
            ]
            for owner, remind_every, blocks in sample_stacks:
                try:
                    view = post("/api/app/prompts/stack/read", {"owner": owner})
                    view = view.get("Ok", view)
                    post("/api/app/prompts/stack/save", {"request": {
                        "expected_revision": view["revision"], "owner": owner,
                        "stack": {"blocks": blocks, "remind_every": remind_every}}})
                except urllib.error.HTTPError as error:
                    print(f"prompt stack for {owner} not saved: {error}", flush=True)
            # The mock's pool: Opus 5.5, tried in order.
            try:
                post("/api/provider/pools/save", {"request": {
                    "pool_id": None, "expected_revision": 0,
                    "draft": {"slug": "opus-5-5", "label": "Opus 5.5", "description": "",
                              "paused": False, "aliases": [], "strategy": "ordered",
                              "members": [{"provider_id": "custom", "account_id": retry_account["id"],
                                           "enabled": True, "priority": 0, "weight": 1}],
                              "max_alternates": 2,
                              "limits": {"concurrent_operations": 1, "physical_attempts": None,
                                         "reserved_tokens": None}}}})
            except urllib.error.HTTPError as error:
                print(f"pool not saved: {error}", flush=True)
            # The mock's language servers: rust-analyzer and the TypeScript server.
            try:
                for server_id, language, command, server_args, extensions in (
                        ("rust-analyzer", "rust", "/usr/bin/rust-analyzer", [], ["rs"]),
                        ("typescript-language-server", "typescript",
                         "/usr/bin/typescript-language-server", ["--stdio"], ["ts", "tsx"])):
                    post("/api/lsp/register", {"config": {
                        "id": server_id, "language_id": language, "command": command, "args": server_args,
                        "env": {}, "file_extensions": extensions}, "if_absent": True})
                configuration = post("/api/app/configuration/load", {})
                configuration["preferences"]["editor"]["language_servers"] = [
                    {"language": "rust", "server_id": "rust-analyzer", "formatting": True,
                     "diagnostics": True},
                    {"language": "typescript", "server_id": "typescript-language-server",
                     "formatting": False, "diagnostics": True}]
                post("/api/app/configuration/save", {"configuration": configuration})
            except urllib.error.HTTPError as error:
                print(f"language servers not saved: {error}", flush=True)
            # The mock's Run commands may start only git, so its row reads "Limited".
            try:
                policy = post("/api/settings/permissions/load", {})
                policy = policy.get("Ok", policy)
                rules = [rule for rule in policy["policy"]["rules"] if rule["tool"] != "command_run"]
                rules.append({"tool": "command_run", "approval": "default", "projects": None,
                              "paths": None, "programs": ["/usr/bin/git"], "hosts": None})
                post("/api/settings/permissions/save", {"request": {
                    "expected_revision": policy["revision"],
                    "policy": {"rules": rules, "internet": policy["policy"]["internet"]}}})
            except (urllib.error.HTTPError, KeyError) as error:
                print(f"command rule not saved: {error}", flush=True)
            # The mock's first browser profile is named Default.
            try:
                roster = post("/api/browser/profiles", {})["Ok"]
                post("/api/browser/profiles/change", {"request": {
                    "expected_revision": roster["revision"],
                    "change": {"action": "rename", "id": roster["profiles"][0]["id"],
                               "name": "Default"}}})
            except (urllib.error.HTTPError, KeyError, IndexError) as error:
                print(f"browser profile not renamed: {error}", flush=True)
            if early_schedules:
                def settled(schedule_id, sample):
                    if sample[0] == "Docs link check":
                        now = int(time.time())
                        page = post("/api/runs/list", {"request": {
                            "from": now - 3600, "to": now + 60, "limit": 50}})
                        return any(run["origin"].get("type") == "schedule" and run["status"] == "failed"
                                   for run in page.get("Ok", page)["runs"])
                    view = post("/api/settings/schedules/load", {"id": schedule_id})
                    last = view.get("Ok", view).get("last") or {}
                    return last.get("state") == "pending_confirmation"
                deadline = time.monotonic() + 100
                waiting = list(early_schedules)
                while waiting and time.monotonic() < deadline:
                    waiting = [row for row in waiting if not settled(row[0], row[2])]
                    if waiting:
                        time.sleep(.5)
                provider.fault = None
                for _, _, sample in waiting:
                    print(f"schedule {sample[0]!r} did not come due in time", flush=True)
                for schedule_id, _, sample in early_schedules:
                    try:
                        current = post("/api/settings/schedules/load", {"id": schedule_id})
                        revision = current.get("Ok", current)["revision"]
                        post("/api/settings/schedules/save",
                             schedule_request(schedule_id, revision, *sample))
                    except urllib.error.HTTPError as error:
                        print(f"schedule {sample[0]!r} not moved back: {error}", flush=True)
                        continue
                    # Moving it back skips the run that waits for your OK; the mock's still waits,
                    # so its "Needs approval" shows at 9:00.
                    if sample[6] == "ask_each_time":
                        with sqlite3.connect(state / "data/kanto.sqlite3", timeout=30) as db:
                            db.execute(
                                "update prompt_schedule_occurrences set state='pending_confirmation',"
                                " reason=null, schedule_revision=(select revision from prompt_schedules"
                                " where id=?1) where id=(select id from prompt_schedule_occurrences"
                                " where schedule_id=?1 order by sequence desc limit 1)", (schedule_id,))
            # The mock's "Fetch the 2024 figures" failed: its sidebar row has the red mark and the
            # failure is in Needs you.
            fetch_chat = loose_ids[0][0]
            provider.fault = lambda: (400, "invalid_request", None)
            try:
                start_run(fetch_chat, "Fetch the 2024 figures")
                deadline = time.monotonic() + 30
                while (time.monotonic() < deadline
                       and post("/api/agent/run/active", {"chat_id": fetch_chat}) is not None):
                    time.sleep(.25)
            except urllib.error.HTTPError as error:
                print(f"failed run not started: {error}", flush=True)
            finally:
                provider.fault = None
            # The fixture holds every run, so each bot's chat stays running like the mock's.
            # Orion's Launch week run fails first, as in the mock: it is what Needs you and the
            # footer's dot show. The provider refuses only while that run is going; then Orion
            # starts it again and keeps working, as the mock's Running and Bots rows show.
            for bot_chat, work, _ in sorted(bot_chats, key=lambda row: row[1] != "Update the launch checklist"):
                if work is None:
                    continue
                failing = work == "Update the launch checklist"
                if failing:
                    provider.fault = lambda: (400, "invalid_request", None)
                try:
                    start_run(bot_chat, work)
                    if failing:
                        deadline = time.monotonic() + 30
                        while (time.monotonic() < deadline
                               and post("/api/agent/run/active", {"chat_id": bot_chat}) is not None):
                            time.sleep(.25)
                except urllib.error.HTTPError as error:
                    print(f"bot run for {work!r} not started: {error}", flush=True)
                finally:
                    provider.fault = None
                if failing:
                    try:
                        start_run(bot_chat, work)
                    except urllib.error.HTTPError as error:
                        print(f"bot run for {work!r} not restarted: {error}", flush=True)
            # The mock's one hook: the tests run before a push, as a command, and it is on. It is
            # for everywhere, so it runs in the project of whichever run pushes, with that run's
            # access. It is saved after the seeded runs start: a required hook for everywhere
            # can't run in a run without a project, so admission refuses those (the loose chats).
            try:
                hook = post("/api/hooks/save", {"request": {
                    "id": "tests-before-push", "expected_revision": 0,
                    "mutation_id": "capture-tests-before-push", "draft": {
                        "schema_version": 1, "name": "Tests before push", "event": "before_tool",
                        "scope": {"kind": "machine"},
                        "filter": {"tool_kinds": [], "file_globs": [], "outcomes": [],
                                   "command_patterns": ["git push*"]},
                        "action": {"kind": "command", "command": {
                            "executable": "/usr/bin/bun", "arguments": ["test"],
                            "cwd": ".", "secrets": []}},
                        # Command hooks allow 1-30 seconds; only checks get five minutes.
                        "timeout_seconds": 30, "failure_policy": "required", "order": 0}}})
                hook = hook.get("Ok", hook)
                if not hook["enabled"]:
                    post("/api/hooks/enable", {"request": {
                        "id": hook["id"], "expected_revision": hook["revision"],
                        "mutation_id": "capture-tests-before-push-on", "enabled": True}})
            except urllib.error.HTTPError as error:
                print(f"hook not saved: {error}", flush=True)
            # The mock's ask to push a branch. Only a bot's run asks here, so Forge's held run does;
            # the row in Needs you reads "Wants to run git push origin ui/reading-rhythm".
            deadline = time.monotonic() + 15
            while True:
                with sqlite3.connect(state / "data/kanto.sqlite3", timeout=30) as db:
                    forge_run = db.execute(
                        "select id from agent_runs where chat_id=? and parent_run_id is null"
                        " and lifecycle_status='running' order by rowid desc limit 1",
                        (bot_chat_of["Forge"],)).fetchone()
                if forge_run or time.monotonic() > deadline:
                    break
                time.sleep(.25)
            with sqlite3.connect(state / "data/kanto.sqlite3", timeout=30) as db:
                if forge_run:
                    db.execute(
                        "insert into bot_asks (id, run_id, bot_id, chat_id, call_id, scope, action,"
                        " command, command_truncated, created_at) values (?, ?, ?, ?, null,"
                        " 'commands', 'Run a command', ?, 0, ?)",
                        (str(uuid.uuid4()), forge_run[0], bot_ids["Forge"], bot_chat_of["Forge"],
                         "git push origin ui/reading-rhythm", int(time.time()) - 60))
                else:
                    print("Forge's run is not running; no ask seeded", flush=True)
            post(f"/api/chats/{chat}/read", {"through": read_through}, method="PUT")
            # The mock's order and ages: Kanto, Research lab, then Home; each chat's age in minutes.
            ages = {"projects": [(kanto_project["selection"]["record"]["id"], 2),
                                 (research_id, 3), (home_project["selection"]["record"]["id"], 9 * 24 * 60)],
                    "chats": [(branch_chat, 1), (reading_chat, 3 * 24 * 60), (guard_chat, 59), (chat, 301),
                              *loose_ids, *((row, age) for row, _, age in bot_chats)]}
            with sqlite3.connect(state / "data/kanto.sqlite3", timeout=30) as db:
                for table, rows in ages.items():
                    db.executemany(
                        f"update {table} set updated_at=datetime('now', ?) where id=?",
                        [(f"-{minutes} minutes", row) for row, minutes in rows])
        if args.sidebar_only:
            # One bot and a chat outside any project, so the Bots view and Recent chats show rows.
            post("/api/bots/create", {"draft": {"name": "Reviewer", "agent_id": "default"}})
            post("/api/app/chat/create", {"title": "Loose chat"})
        with (state / "xvfb.log").open("w") as log:
            # The Nix xvfb-run wrapper supplies Xvfb even when it is not on PATH.
            # Parallel builder sandboxes can have separate lock files but share
            # X11 abstract sockets. Avoid their common :99 display.
            xvfb = subprocess.Popen(["xvfb-run", f"--server-num={secrets.randbelow(40000) + 10000}",
                      f"--server-args=-screen 0 1440x{1240 if args.preference_failures else 900}x24 -nolisten tcp -noreset",
                      "sh", "-c", 'printf "%s\\n" "$DISPLAY"; exec sleep infinity'],
                      env=env, stdout=subprocess.PIPE, stderr=log, start_new_session=True)
        processes.append(xvfb)
        if not select.select([xvfb.stdout], [], [], 15)[0]:
            raise RuntimeError("Xvfb did not initialize")
        display = xvfb.stdout.readline().decode().strip()
        if not display.startswith(":") or not display[1:].isdecimal():
            raise RuntimeError("Xvfb did not return a display number")
        env["DISPLAY"] = display
        def start_app():
            with (state / "app.log").open("w") as log:
                app = subprocess.Popen(["dbus-run-session", f"--config-file={bus}",
                                        "--", str(args.app)], cwd=state, env=env,
                                        stdout=log, stderr=log, start_new_session=True)
            processes.append(app)
            deadline = time.monotonic() + 60
            while time.monotonic() < deadline:
                if app.poll() is not None:
                    raise RuntimeError("GPUI app exited during startup")
                windows = subprocess.run(["xdotool", "search", "--onlyvisible", "--name", "^Kanto$"],
                                         env=env, capture_output=True, text=True, timeout=5)
                if windows.returncode == 0:
                    for candidate in windows.stdout.splitlines():
                        # A closing window from the previous app may have no pid yet/anymore.
                        try:
                            pid = run("xdotool", "getwindowpid", candidate, env=env)
                            owned = os.getpgid(int(pid)) == app.pid
                        except (ProcessLookupError, ValueError,
                                subprocess.CalledProcessError):
                            owned = False
                        if owned:
                            window = candidate
                            break
                    else:
                        time.sleep(.2)
                        continue
                    break
                time.sleep(.2)
            else:
                raise RuntimeError("No visible Kanto window")
            run("xdotool", "windowsize", "--sync", window, "1440", "900", env=env)
            run("xdotool", "windowmove", window, "0", "0", env=env)
            run("xdotool", "windowfocus", "--sync", window, env=env)
            time.sleep(4)
            return app, window

        # A bad read in disposable storage exercises the real startup path, not a UI override.
        startup_obstacle = state / "data/native-session.json"
        if args.startup_only:
            startup_obstacle.mkdir()
        app, window = start_app()

        def key(text):
            run("xdotool", "windowfocus", "--sync", window, env=env)
            run("xdotool", "key", "--clearmodifiers", text, env=env)
            time.sleep(.3)

        def type_text(value):
            run("xdotool", "type", "--clearmodifiers", value, env=env)

        def runtime_pickers():
            key("ctrl+shift+l")
            key("ctrl+shift+m")
            if args.picker_notices:
                wait_marker(model_label, MAIN)
            shot("04-model-picker.png", "Search models", psm=6)
            categories = run(str(args.tesseract), str(state / "marker.png"), "stdout",
                             "-l", "eng", "--psm", "11", env=env)
            if args.picker_notices:
                click_marker("Search models")
                key("ctrl+d")
                wait_marker("Couldn't save the favorite", MAIN)
            key("Escape")
            key("ctrl+shift+a")
            shot("04-agent-picker.png", "Search Agent")
            key("Escape")
            if marker_matches(categories, "Effort"):
                key("ctrl+shift+t")
                # When the runtime popover opens leftward, its search is small
                # and surrounded by other labels. Read its own search row.
                shot("04-effort-picker.png", "Search Effort", "425x100+740+246", psm=11)
                key("Escape")

        def click(x, y):
            run("xdotool", "windowfocus", "--sync", window, env=env)
            run("xdotool", "mousemove", "--window", window, str(x), str(y),
                "click", "1", env=env)
            time.sleep(.3)

        def press_at(x, y):
            # A held click gives GPUI one frame to settle focus and hit regions
            # before release in the tab strip and freshly loaded sidebar list.
            run("xdotool", "windowfocus", "--sync", window, env=env)
            run("xdotool", "mousemove", "--window", window, str(x), str(y),
                "sleep", ".12", "mousedown", "1", "sleep", ".12", "mouseup", "1", env=env)
            time.sleep(.3)

        def toggle_side_panel():
            # The chat's top-right panel button is available regardless of keyboard focus.
            click(1408, 63)

        def choose_surface(name):
            wait_marker("New tab", SIDE_BODY)
            left, top, right, bottom = locate(name, SIDE_BODY, scroll=False)
            click((left + right) // 2, (top + bottom) // 2)
            wait_marker(name, SIDE_HEADER)

        daemon_stopped = False

        def marker_box(tsv, marker, region, navigation, rail, exact):
            # Map boxes from the enlarged OCR crop back to window pixels.
            _, x, y = region.split("+")
            x, y = int(x), int(y)
            lines = {}
            for word in csv.DictReader(io.StringIO(tsv), delimiter="\t", quoting=csv.QUOTE_NONE):
                if not (word.get("text") or "").strip():
                    continue
                left = x + int(word["left"]) // 3
                if (left < rail) == navigation:
                    line = tuple(word[key] for key in ("block_num", "par_num", "line_num"))
                    top = y + int(word["top"]) // 3
                    box = (left, top, left + int(word["width"]) // 3, top + int(word["height"]) // 3)
                    lines.setdefault(line, []).append((word["text"], box))
            matches = [words for words in lines.values()
                       if marker_matches(" ".join(text for text, _ in words), marker, exact=exact)]
            if matches:
                # Secondary links follow the parent's content; don't click a section heading.
                words = max(matches, key=lambda words: words[0][1][1])
                start, end = marker_span([text for text, _ in words], marker) or (0, len(words))
                first, last = words[start][1], words[end - 1][1]
                return first[0], first[1], last[2], first[3]
            return None

        def wait_marker(marker, region, scroll=False, navigation=False, psm=11, exact=False,
                        deadline=None, rail=None, inverse=False, checks=(), pixels=(), absent=(), keep_pointer=False):
            # Finding a later card takes multiple wheel batches interleaved with OCR.
            if deadline is None:
                deadline = time.monotonic() + (SCROLL_TIMEOUT if scroll else SCREEN_TIMEOUT)

            def inspect(*command):
                return run(*command, env=env, deadline=deadline)

            screenshot = state / "current.png"
            cropped = state / "marker.png"
            text = ""
            try:
                while time.monotonic() < deadline:
                    if app.poll() is not None or (daemon.poll() is not None and not daemon_stopped):
                        raise RuntimeError("App or daemon exited during capture")
                    log = (state / "app.log").read_text(errors="replace")
                    if "panicked at" in log or "Panic while rendering" in log:
                        raise RuntimeError("GPUI panicked")
                    if not keep_pointer:
                        inspect("xdotool", "mousemove", "1438", "898")
                    inspect("import", "-window", window, str(screenshot))
                    def ocr(crop, mode, reverse, box=False):
                        # Primary buttons invert the page's text and background.
                        polarity = ["-negate"] if (args.theme == "dark") != reverse else []
                        inspect("convert", str(screenshot), "-crop", crop, "+repage",
                                "-colorspace", "Gray", *polarity, "-resize", "300%", str(cropped))
                        return inspect(str(args.tesseract), str(cropped), "stdout", "-l", "eng",
                                       "--psm", str(mode), *(("tsv",) if box else ()))

                    text = ocr(region, psm, inverse, rail is not None)
                    if rail is None:
                        markers = (marker,) if isinstance(marker, str) else marker
                        if (all(marker_matches(text, label) for label in markers)
                                and not any(marker_matches(text, label) for label in absent)):
                            for label, crop, mode in checks:
                                text = ocr(crop, mode, False)
                                alternatives = ((label,) if isinstance(label, (str, re.Pattern))
                                                else label)
                                if not any(marker_matches(text, spelling) for spelling in alternatives):
                                    break
                            else:
                                for crop, color in pixels:
                                    sample = inspect("convert", str(screenshot), "-crop", crop,
                                                     "+repage", "-depth", "8", "txt:-")
                                    if near_color_pixels(sample, color) < 16:
                                        text = f"Missing {color} status glyph in {crop}"
                                        break
                                else:
                                    return screenshot
                    else:
                        box = marker_box(text, marker, region, navigation, rail, exact)
                        if box is not None:
                            return box
                    if scroll:
                        across = (("260" if rail == SETTINGS_RAIL else "120") if navigation
                                  else "870")
                        inspect("xdotool", "mousemove", "--window", window, across, "400",
                                "click", "--repeat", "10" if scroll == "up" else "3",
                                "4" if scroll == "up" else "5")
                    time.sleep(min(.25, max(0, deadline - time.monotonic())))
            except subprocess.TimeoutExpired:
                pass
            # Keep the last frame, so a missed marker can be looked at.
            try:
                run("import", "-window", window, str(args.output / "unmatched.png"), env=env,
                    deadline=time.monotonic() + 5)
            except (subprocess.SubprocessError, OSError):
                pass  # The diagnostic must not hide the failed assertion.
            raise RuntimeError(f"Screen marker {marker!r} not visible in {region}: {text[-2000:]!r}")

        def shot(name, marker, region=MAIN, psm=11, *, checks=(), pixels=(), absent=(),
                 keep_pointer=False):
            print(f"Capturing {name}", flush=True)
            # One budget includes animation settling and checking the actual saved image.
            ready_by = time.monotonic() + SCREEN_TIMEOUT
            assertions = dict(psm=psm, checks=checks, pixels=pixels, absent=absent,
                              keep_pointer=keep_pointer)
            wait_marker(marker, region, deadline=ready_by, **assertions)
            time.sleep(args.settle_seconds)
            # A late first match must still leave the settled re-check a real budget.
            confirm_by = max(ready_by, time.monotonic() + 8) + args.settle_seconds
            screenshot = wait_marker(marker, region, deadline=confirm_by, **assertions)
            shutil.copyfile(screenshot, args.output / name)
            print(f"{name}: {marker}", flush=True)

        def locate(marker, region, navigation=False, rail=RAIL, scroll=True, psm=11, exact=False,
                   inverse=False):
            return wait_marker(marker, region, scroll=scroll, navigation=navigation, psm=psm,
                               exact=exact, rail=rail, inverse=inverse)

        def click_in(marker, region, *, psm=6, exact=True, scroll=False, inverse=False,
                     navigation=False, rail=RAIL):
            left, top, right, bottom = locate(marker, region, navigation=navigation, rail=rail,
                                             exact=exact, psm=psm, scroll=scroll, inverse=inverse)
            click((left + right) // 2, (top + bottom) // 2)

        def click_primary_next_to(label, anchor, region):
            _, top, right, bottom = locate(anchor, region, scroll=False, psm=11)
            y = (top + bottom) // 2
            click_in(label, f"56x22+{right+13}+{y-11}", psm=7, inverse=True)

        def click_modal_primary(label):
            # Anchor to Cancel since a validation message can move the footer.
            _, top, _, bottom = locate("Cancel", "90x440+790+230",
                                        scroll=False, psm=11)
            y = (top + bottom) // 2
            click_in(label, f"53x22+884+{y-11}", psm=7, inverse=True)

        def click_marker(marker, navigation=False, rail=RAIL):
            if navigation:
                if rail == SETTINGS_RAIL:
                    # Don't match the outgoing sidebar's Chats while Settings is opening.
                    wait_marker("Settings", SETTINGS_TITLE)
                region = SETTINGS_NAV if rail == SETTINGS_RAIL else f"{RAIL}x860+0+40"
            else:
                region = SETTINGS_PAGE if rail == SETTINGS_RAIL else MAIN
            left, top, right, bottom = locate(marker, region, navigation, rail,
                                             exact=navigation and rail == SETTINGS_RAIL)
            click((left + right) // 2, (top + bottom) // 2)

        def open_saved_files():
            # The "+" sits under the composer's placeholder: 10px right of its first letter and
            # 43px below its middle. A click picks files; a right-click opens Saved files.
            left, top, _, bottom = locate("Message...", MAIN, scroll=False)
            run("xdotool", "windowfocus", "--sync", window, env=env)
            run("xdotool", "mousemove", "--window", window, str(left + 10),
                str((top + bottom) // 2 + 43), "click", "3", env=env)
            time.sleep(.3)
            wait_marker(("Saved", "Project files"), MAIN)

        def click_dashboard():
            # 34px icon buttons at the foot of the fixed 320px rail:
            # Dashboard, Usage, Settings. Dashboard no longer has a text label.
            click(221, 874)

        if args.dashboard_only:
            click_dashboard()
            shot("sidebar-dashboard.png", "Dashboard", MAIN)
            return

        if args.startup_only:
            # Capture the actual starting state, not whichever frame window discovery returned.
            shot("startup-quiet.png", "Starting Kanto", "1440x900+0+0")
            shot("startup-retry.png", "Can't reach Kanto on this computer.", "1440x900+0+0")
            startup_obstacle.rmdir()
            click_marker("Try again")
            chat_rail = "307x230+0+199"
            shot("startup-recovered.png", "Screenshot chat", chat_rail, psm=6)
            # Repeat with a short-lived bad read: startup recovers without a click.
            stop_owned(app)
            saved = startup_obstacle.read_bytes()
            startup_obstacle.unlink()
            startup_obstacle.mkdir()
            app, window = start_app()
            startup_obstacle.rmdir()
            startup_obstacle.write_bytes(saved)
            startup_obstacle.chmod(0o600)
            shot("startup-auto-recovered.png", "Screenshot chat", chat_rail, psm=6)
            print("STARTUP CAPTURE PASS: quiet wait, Try again, automatic recovery", flush=True)
            return

        sidebar_body = f"{RAIL}x646+0+209"
        sidebar_tabs = f"{RAIL}x44+0+166"

        def click_sidebar_tab(label):
            # Each crop contains just one tab, never the list or Dashboard.
            x = {"Bots": 11, "Projects": 112, "Chats": 212}[label]
            left, top, right, bottom = locate(label, f"98x38+{x}+168",
                                              navigation=True, scroll=False, psm=7)
            press_at((left + right) // 2, (top + bottom) // 2)

        def open_chats_tab():
            click_sidebar_tab("Chats")

        def project_chevron(title):
            _, top, _, bottom = locate(title, sidebar_body, navigation=True, scroll=False)
            press_at(271, (top + bottom) // 2)

        def capture_projects():
            click_sidebar_tab("Projects")
            wait_marker("New project", sidebar_body)
            # New workspace trees start expanded. Exercise both transitions and
            # only look for the seeded chat once the branch is expanded again.
            project_chevron("Screenshot project")
            wait_marker(("Screenshot project", "New project"), sidebar_body,
                        absent=("Screenshot chat",))
            project_chevron("Screenshot project")
            shot("settings-projects.png", ("Screenshot project", "Screenshot chat"),
                 sidebar_body, checks=(("Projects", sidebar_tabs, 7),))

        def open_sidebar_chat(title):
            # A tab may truncate its title; use a unique prefix in the strip.
            prefix = " ".join(title.split()[:3])
            for attempt in range(3):
                left, top, right, bottom = locate(title, "320x600+0+207",
                                                  navigation=True, scroll=False, psm=11)
                press_at((left + right) // 2, (top + bottom) // 2)
                try:
                    wait_marker(prefix, "1112x40+320+0", psm=11,
                                deadline=time.monotonic() + 6)
                    return
                except RuntimeError:
                    if attempt == 2:
                        raise
                    # The initial sidebar refresh can move a row under the pointer.

        def send_in_chat(title, prompt, fault):
            open_sidebar_chat(title)
            provider.fault = fault
            click_marker("Message")
            type_text(prompt)
            key("Return")

        failed_label = "49x22+510+136"
        retry_label = "44x22+588+136"
        model_chip = "160x35+1046+796"

        def await_run_end(chat_id):
            deadline = time.monotonic() + SCREEN_TIMEOUT
            while time.monotonic() < deadline:
                if post("/api/agent/run/active", {"chat_id": chat_id}) is None:
                    return
                time.sleep(.25)
            raise RuntimeError(f"Capture run for chat {chat_id} did not settle")

        def failed_status_glyphs():
            # Working has a presentation hold even after the daemon's run ends.
            # Require the rendered failure mark in the frame we actually save.
            _, top, _, bottom = locate("Compare the source material", "248x400+0+208",
                                       navigation=True, scroll=False, psm=11)
            middle = (top + bottom) // 2
            danger = "#FF9DA6" if args.theme == "dark" else "#A9323B"
            sidebar = (f"20x22+262+{middle - 11}", danger)
            if args.run_notices:
                # The failed chat is the first tab after the scratch tab in this recipe.
                return (sidebar, ("18x24+450+8", danger))
            return (sidebar,)

        def capture_failed(name):
            wait_marker("Retry", retry_label, psm=7)
            await_run_end(failed_chat)
            shot(name, "Failed", failed_label, psm=7, pixels=failed_status_glyphs(),
                 checks=(("Retry", retry_label, 7), (model_label, model_chip, 7)))

        if args.mock_parity:
            # One picture per mock screen, named like the mock's files. Each only waits for its
            # screen to be up; a screen that never comes up still keeps its last frame.
            missed = []
            top_rows = f"{RAIL}x130+0+40"

            def parity(name, marker, region=MAIN, action=None):
                try:
                    if action is not None:
                        action()
                    shot(name, marker, region)
                except RuntimeError as error:
                    missed.append(f"{name}: {str(error)[:200]}")
                    unmatched = args.output / "unmatched.png"
                    if unmatched.is_file():
                        unmatched.replace(args.output / name)

            # The first launch opens setup on its Welcome step. Skip setup marks it seen and selects
            # the empty starting tab, so the recipe goes on from the same state as before.
            parity("00-setup.png", "Welcome to Kanto")
            click_in("Skip setup", "160x40+1270+10", psm=7)
            wait_marker("Chats", f"{RAIL}x860+0+40")
            tab_strip = "1112x40+320+0"

            def key_traces(count=8):
                # The app's KANTO_KEY_TRACE lines: none for a key means it never reached GPUI.
                log = (state / "app.log").read_text(errors="replace")
                return [line for line in log.splitlines() if line.startswith("key-trace:")][-count:]

            def leader_check():
                # Ctrl+Space from the sidebar row just clicked, where the app once dropped the
                # key. A miss is listed with the other missed screens; the recipe goes on.
                key("ctrl+space")
                try:
                    wait_marker("Previous tab", "700x260+370+630")
                except RuntimeError as error:
                    missed.append("leader: Ctrl+Space after clicking a sidebar chat did not "
                                  f"open the leader menu: {str(error)[:160]}; keys seen: "
                                  + " | ".join(key_traces(4)))
                    unmatched = args.output / "unmatched.png"
                    if unmatched.is_file():
                        unmatched.replace(args.output / "leader-check.png")
                key("Escape")

            def close_tab(title, next_title):
                # A tab's own close control: its last child, 20px wide and 6px in from its right
                # end, where the next tab's box starts 12px before that tab's title.
                click_in(title, tab_strip, psm=11, exact=False)
                left, top, _, bottom = locate(next_title, tab_strip, scroll=False, psm=11)
                press_at(left - 12 - 16, (top + bottom) // 2)

            # The mock's starting state, which every Settings picture sits over: the research
            # chat's tab, then a new chat in its project. The empty starting tab is the first;
            # it closes with its own close control, and Home folds shut.
            open_sidebar_chat("Review the research pipeline")
            leader_check()
            close_tab("New chat", "Review the research")
            wait_marker("Review the research", tab_strip, psm=11, absent=("New chat",))
            project_chevron("Home")
            click_in("New chat", top_rows, navigation=True, psm=11, exact=False)
            wait_marker("What's next", MAIN)

            # Settings first, over that state, as the mock takes them.
            key("ctrl+comma")
            for number, (_, title) in enumerate(SETTINGS, 1):
                slug = re.sub("[^a-z]+", "-", title.lower())
                parity(f"s{number:02d}-{slug}.png", title, SETTINGS_HEADER,
                       lambda title=title: click_marker(title, navigation=True, rail=SETTINGS_RAIL))
            # The mock's bot page pictures: a bot with its agent, and a new bot. The breadcrumb's
            # "Bots" leads from the bot back to the list.
            bots_crumb = "300x44+430+50"
            # The page list is still scrolled to Data & updates; the mock's bot shots start with it
            # at the top, App showing.
            parity("bot-agent.png", "Instructions", SETTINGS_PAGE, lambda: (
                wait_marker("App", SETTINGS_NAV, scroll="up", navigation=True, rail=SETTINGS_RAIL,
                            exact=True),
                click_marker("Bots", navigation=True, rail=SETTINGS_RAIL),
                click_marker("Kanto", rail=SETTINGS_RAIL)))
            def reminder_on():
                # The mock's "on": the new bot's reminder prompt switched on. Its switch ends the
                # Reminder prompt row, at the page's right edge.
                _, top, _, bottom = locate("Reminder prompt", SETTINGS_PAGE, scroll=False)
                click(1250, (top + bottom) // 2)
                wait_marker("Sent every", SETTINGS_PAGE)

            parity("d2-new-on.png", "Instructions", SETTINGS_PAGE, lambda: (
                click_in("Bots", bots_crumb, psm=11, exact=False),
                click_marker("Add bot", rail=SETTINGS_RAIL),
                reminder_on()))
            # The new bot has a change (its reminder is on), so Escape asks "Discard this bot?"
            # and a second Escape only keeps editing, as in the mock. The question gets the
            # usual wait: g14's 5-second one ran out before OCR read it, and the next Escape
            # then answered Keep editing. Discard shows the Bots list; Escape closes Settings.
            key("Escape")
            wait_marker("Discard this bot?", SETTINGS_PAGE)
            # OCR misses the quiet Keep editing button, so click the Discard button itself: the
            # exact "Discard" line, the lowest match, not the "Discard this bot?" title.
            left, top, right, bottom = locate("Discard", SETTINGS_PAGE, scroll=False, exact=True)
            click((left + right) // 2, (top + bottom) // 2)
            wait_marker("Add bot", SETTINGS_PAGE,
                        absent=("Discard this bot?", "Keep editing", "Name your bot"))
            key("Escape")
            try:
                wait_marker("What's next", MAIN)
            except RuntimeError as error:
                error.add_note("keys seen: " + " | ".join(key_traces()))
                raise

            # The daemon runs Git only from fixed system paths; without one there the
            # composer cannot name the branch, so say why the mock's branch chip is missing.
            if not any(Path(directory, "git").is_file()
                       for directory in ("/run/current-system/sw/bin", "/usr/bin", "/bin")):
                print("CHIP branch NOT CAPTURED: the runtime has no system Git", flush=True)
            parity("h01-home-projects.png", "What's next", MAIN)
            # The model half of the agent | model pill opens the model panel (the agent half opens
            # the agent list).
            parity("h02-model-picker.png", "Search models", MAIN,
                   lambda: click_marker("DeepSeek"))
            key("Escape")
            # The project | access pill says "Write"; it opens the project and access panel.
            parity("h03-access-menu.png", ("Read only", "Full access"), MAIN,
                   lambda: click_marker("Write"))
            key("Escape")
            parity("h04-plus-menu.png", ("Saved", "Project files"), MAIN, open_saved_files)
            key("Escape")
            for tab, marker in (("Bots", "Scout"), ("Chats", "Plan the Lisbon trip"),
                                ("Projects", "Research lab")):
                parity(f"h05-sidebar-{tab.lower()}.png", marker, sidebar_body,
                       lambda tab=tab: click_sidebar_tab(tab))
            # The palette's placeholder sits under the caret, which OCR misreads; its heading doesn't.
            parity("h06-search.png", "Recent chats", MAIN, lambda: click_in(
                "Search chats", top_rows, navigation=True, psm=11, exact=False))
            key("Escape")
            parity("h07-scheduled.png", "Scheduled", MAIN, lambda: click_in(
                "Scheduled", top_rows, navigation=True, psm=11, exact=False))
            parity("h08-dashboard.png", "Dashboard", "1112x90+320+40", click_dashboard)
            parity("h09-usage-button.png", "Usage", SETTINGS_HEADER, lambda: click(257, 874))
            key("Escape")
            def chat_with_editor():
                # The mock's chat beside its Editor, with the three changed files open and a
                # Terminal tab after it. In the narrow pane the tree goes away once a file opens.
                open_sidebar_chat("Review the research pipeline")
                toggle_side_panel()
                choose_surface("Editor")
                click_in("research", f"222x200+{SIDE_LEFT + 381}+135", psm=11)
                click_in("pipeline.py", f"222x240+{SIDE_LEFT + 381}+135", psm=11, exact=False)
                for path in ("tests/test_pipeline.py", "research/NOTES.md"):
                    key("ctrl+p")
                    # Go to file lists project paths in full; the tree and tabs show bare names.
                    # Its placeholder sits under the caret, which OCR misreads.
                    wait_marker("research/NOTES.md", SIDE_BODY)
                    type_text(path)
                    wait_marker(path.rsplit("/", 1)[1], SIDE_BODY)
                    key("Return")
                # The panel's + follows its one tab, which is at its 180px widest. It opens a menu
                # under it (Browser, Terminal, Editor, Desktop), not the New tab page.
                click(SIDE_LEFT + 215, 71)
                surface_menu = f"280x180+{SIDE_LEFT - 40}+92"
                wait_marker("Terminal", surface_menu)
                left, top, right, bottom = locate("Terminal", surface_menu, scroll=False)
                click((left + right) // 2, (top + bottom) // 2)
                wait_marker("Terminal", SIDE_HEADER)
                click_in("Editor", SIDE_HEADER, psm=11, exact=False)
                wait_marker("NOTES.md", SIDE_BODY)
                click_in("pipeline.py", f"600x40+{SIDE_LEFT}+88", psm=11, exact=False)

            parity("h10-chat.png", "nothing is committed", MAIN, chat_with_editor)
            # Escape first: a menu h10 left open would take this click.
            parity("h11-machine-menu.png", "Add machine", "320x220+0+640",
                   lambda: (key("Escape"), click(100, 874)))
            key("Escape")
            if missed:
                raise RuntimeError("Mock parity screens not up: " + "; ".join(missed))
            return
        if args.run_notices:
            open_chats_tab()
            send_in_chat("Compare the source", "Pull the 2024 figures again and compare.",
                         lambda: (400, "invalid_request", None))
            capture_failed("05-failed-turn-row.png")
            capture_failed("failed-turn-try-again.png")
            def set_retry_account(account, enabled):
                return post("/api/provider/accounts/update", {"request": {
                    "operation_id": f"capture-retry-{enabled}", "expected_revision": account["revision"],
                    **{name: account[name] for name in ("id", "provider_id", "label", "method", "region")},
                    "enabled": enabled,
                }})
            retry_account = set_retry_account(retry_account, False)
            assert not retry_account["enabled"]
            requests_before_retry = len(provider.requests)
            assert requests_before_retry > 0
            settled_glyphs = failed_status_glyphs()
            click_in("Retry", retry_label, psm=7)
            # Pin the first frame that contains the brief toast, unchanged
            # failed row and resolved model together.
            rejected = wait_marker(
                "Couldn't retry", "275x62+1142+808", pixels=settled_glyphs,
                checks=(("Failed", failed_label, 7), ("Retry", retry_label, 7),
                        (model_label, model_chip, 7)))
            shutil.copyfile(rejected, args.output / "failed-turn-retry-rejected.png")
            assert len(provider.requests) == requests_before_retry

            retry_account = set_retry_account(retry_account, True)
            assert retry_account["enabled"]
            provider.fault = None
            provider.response = selection_response
            # The same visible action must admit the next deliberate retry.
            click_in("Retry", retry_label, psm=7)
            shot("failed-turn-retry-accepted.png", "I'll check the selected lines.")
            assert len(provider.requests) > requests_before_retry


            send_in_chat("Check the docs links", "Check the docs links under a rate limit",
                         lambda: (429, "rate_limit_exceeded", 12))
            shot("10-retry-line-1.png", "retrying in")
            provider.fault = lambda: (429, "rate_limit_exceeded", 0)
            shot("13-retries-failed-row.png", "Failed", failed_label, psm=7)

            send_in_chat("Draft the release notes", "Draft the release notes until the usage limit",
                         lambda: (429, "insufficient_quota", 180))
            shot("14-usage-limit-row.png", "Resume at reset")
            shot("sidebar-tabs-several-states.png", "Usage limit reached")
            click_marker("Resume at reset")
            shot("15-usage-limit-resume-on.png", "Use another account")
            # OCR groups the buttons and notice into one line in the light theme.
            click_in("Use another account", "755x140+496+100", psm=11, exact=False)
            shot("16-use-another-account-empty.png", "No other account")
            run("xdotool", "key", "Escape", env=env)

            # A separate owned peer will accept the continuation and hold it open.
            alternate = LoopbackReasoningProvider(hold=True)
            providers.append(alternate)
            alternate.start()
            post("/api/provider/accounts/connect", {"request": {
                "operation_id": "capture-alternate", "expected_revision": None, "id": "",
                "provider_id": "custom", "label": "Personal", "credential": alternate.credential()}})
            click_in("Use another account", "755x140+496+100", psm=11, exact=False)
            shot("16-use-another-account-menu.png", "Personal")
            click_marker("Personal")
            shot("18-resumed-on-other-account.png", "Resumed on Custom Provider · Personal")
            return

        if args.activity_only:
            open_chats_tab()
            open_sidebar_chat("Refine the reading")
            shot("activity-folded.png", "Worked for")
            click_marker("Worked for")
            shot("activity-open.png", "Edited mock/src/desktop/transcript.css")
            held = start_run(live_chat, "Tighten the window guard and rerun the checks")
            open_sidebar_chat("Tighten the window guard")
            shot("activity-live.png", "Thinking")
            shot("sidebar-tabs-working.png", "Thinking")
            # Release the held request before exercising a second run on the same account.
            post("/api/agent/run/cancel", {"run_id": held["run_id"]})
            await_run_end(live_chat)
            send_in_chat("Compare the source", "Compare the source material.",
                         lambda: (400, "invalid_request", None))
            capture_failed("activity-failed.png")
            return

        if args.new_divider:
            page_request = {"request": {"group": "All", "query": "", "after": None, "limit": 100}}
            click(259, 187)  # Keep the status column and its time visible.
            shot("sidebar-chat-unread.png", "Tighten the window guard", "320x680+0+210")
            click_marker("Tighten the window guard", navigation=True)
            shot("new-divider.png", "New")
            chats = post("/api/conversations/page", page_request)["chats"]
            summary = next(chat for chat in chats if chat["id"] == divider_chat)
            assert summary["seen_through"] == last

            click_marker("Screenshot chat", navigation=True)
            shot("sidebar-tabs-seen.png", "Screenshot chat", "1112x48+320+0")
            with sqlite3.connect(state / "data/kanto.sqlite3", timeout=30) as db:
                for reply in ["The new results are ready.", *([ANSWER] * 21)]:
                    last = db.execute(
                        "insert into messages (chat_id, role, content) values (?, 'assistant', ?)",
                        (divider_chat, reply),
                    ).lastrowid
            click_marker("Tighten the window guard", navigation=True)
            # Read only the top of the transcript; keep the full frame for comparison.
            transcript_top = "800x95+480+65"
            wait_marker("The new results are ready.", transcript_top)
            shot("new-divider-reopened.png", "New", transcript_top)
            chats = post("/api/conversations/page", page_request)["chats"]
            summary = next(chat for chat in chats if chat["id"] == divider_chat)
            assert summary["seen_through"] == last
            print("NEW DIVIDER CAPTURE PASS: divider visible and chat marked seen on open and return",
                  flush=True)
            return

        if args.transcript:
            def views(tools, thinking, codemode):
                (config / "desktop-settings.json").write_text(json.dumps({
                    "theme": args.theme, "tool_calls": tools, "thinking": thinking,
                    "codemode_calls": codemode, "setup_seen": True}))
            def transcript_start():
                # Wait for the opening request, not a guessed number of rows or wheel events.
                wait_marker(USER, MAIN, scroll="up")
                # Once the complete request is visible, clamp the small remaining offset to zero.
                run("xdotool", "mousemove", "--window", window, "870", "400",
                    "click", "--repeat", "10", "4", env=env)

            # Each view from a fresh start, then the shortcuts on the open chat.
            click_marker("Chats", navigation=True)
            click_marker("Sample-size guard review", navigation=True)
            click_marker("Worked for")
            # Native worker rows show the assignment, not the generic tool title.
            transcript_start()
            shot("t-tools-minimal.png", ("Compare the source evidence", "sample size validation methodology"))
            key("ctrl+t")
            transcript_start()
            shot("t-thinking-compressed.png", "Thought")
            key("ctrl+t")
            key("ctrl+o")
            click_marker("Worked for")
            transcript_start()
            shot("t-tools-compressed.png", "Thought", "760x240+490+65", psm=6)
            key("ctrl+o")
            run("xdotool", "mousemove", "--window", window, "870", "400",
                "click", "--repeat", "80", "5", env=env)
            shot("t-tools-full.png", "Background work has finished")
            # The turn's start: the agent's tag, the search's links and the file panel.
            transcript_start()
            shot("t-tools-full-top.png", "Raw output")
            shot("transcript-latest.png", "Latest")
            wait_marker("Edited research/pipeline.py", MAIN, scroll="down")
            run("xdotool", "mousemove", "--window", window, "870", "400",
                "click", "--repeat", "8", "5", env=env)
            shot("t-tools-edit.png", "Copy exact source")
            stop_owned(app)
            views("minimal", "full", "script")
            app, window = start_app()
            click_marker("Chats", navigation=True)
            click_marker("Script review", navigation=True)
            wait_marker("Find the callers of summarize", MAIN, scroll="up")
            click_marker("Worked for")
            # The script card shows its calls and what it returned; its head opens the code.
            shot("t-codemode-script.png", ("Script", "A window needs at least 12 observations"),
                 checks=(("Find the callers of summarize", "770x120+490+60", 11),))
            click_marker("calls")
            wait_marker("sample-windows", MAIN, scroll=True)
            shot("t-codemode-script-open.png", ("sample-windows", "A window needs at least 12 observations"))
            key("ctrl+comma")
            click_marker("Chat", navigation=True, rail=SETTINGS_RAIL)
            shot("settings-chat.png", "Show scripts as", SETTINGS_PAGE)
            return
        if not args.settings:
            if args.questions:
                click_marker("Review the research pipeline", navigation=True)
                card = "715x303+520+440"
                editor = "650x30+512+748"
                transcript = "775x200+490+127"
                placeholder = (("Type your own answer", editor, 7), ("selected option", editor, 7))
                q1 = "Two windows are just under the minimum"
                q2 = "Where should the rule be noted?"
                dismiss_title = ("Which notes should I review?", "Which notes should | review?")

                shot("question-1.png", ("Sisyphus", QUESTION_FIRST_OF_TWO, "Mark them provisional", "flag it for review",
                                       "Something else"), card, checks=placeholder)
                key("1")
                shot("question-selected.png", ("Mark them provisional", "Something else"), card)
                # The fold control is the first icon to the left of Dismiss.
                _, top, _, bottom = locate("asks", card, scroll=False, psm=11, exact=False)
                click(1169, (top + bottom) // 2)
                shot("question-collapsed.png", ("Sisyphus", QUESTION_FIRST_OF_TWO, q1), card,
                     absent=("Mark them provisional", "Something else"), checks=placeholder)
                key("1")  # Number keys reopen the folded options.
                wait_marker("Something else", card)
                key("Return")
                shot("question-2.png", (q2, "Back"), card, checks=placeholder)
                click_in("Back", card, psm=11, exact=False)
                wait_marker("Mark them provisional", card)
                key("Return")
                wait_marker(q2, card)
                key("3")
                shot("question-other.png", q2, card, checks=placeholder)
                type_text("docs/results.md")
                shot("question-custom-typed.png", q2, card, checks=(("docs/results.md", editor, 7),))
                # The composer Answer pill (not Stop) handles the pending question.
                click_in("Answer", "75x30+1170+797", psm=7, exact=False)
                wait_marker("Which sample should the regression check use?", card)
                key("1")
                key("Return")
                shot("question-answered.png", ("The 2025 holdout", "docs/results.md"), transcript,
                     checks=((dismiss_title, card, 11),))
                key("Escape")
                shot("question-dismissed.png", "Dismissed", transcript,
                     checks=((dismiss_title, transcript, 6), ("Should I record the check?", card, 11)))
                # Answer replaces the send/stop control. Stop through the real command palette.
                key("ctrl+shift+p")
                type_text("Stop")
                wait_marker("Stop generating", "560x480+440+210")
                key("Return")
                shot("question-stopped.png", ("Not answered", "Should I record the check?"), transcript)
                await_run_end(chat)
                return
            # Sidebar's nine-chat fixture hides the original chat outside the
            # preview. Open one of the three visible leaves for initial setup.
            if args.sidebar_only:
                click_sidebar_tab("Projects")
                open_sidebar_chat("Draft the lab update")
            else:
                click_marker("Screenshot chat", navigation=True)
            # The empty chat has no heading; the composer's placeholder shows it is drawn.
            if args.active_run:
                wait_marker("Thinking", MAIN)
                shot("chat-active.png", "Wait for Stop", USER_PROMPT, psm=7)
                key("ctrl+shift+p")
                shot("02-palette.png", "Stop generating", "560x480+440+210")
                assert post("/api/agent/run/active", {"chat_id": chat}) is not None
                key("Escape")
                assert post("/api/agent/run/active", {"chat_id": chat}) is not None
                key("ctrl+shift+p")
                run("xdotool", "type", "--clearmodifiers", "Stop", env=env)
                shot("02-palette-filtered.png", "Stop generating")
                key("Return")
                time.sleep(args.settle_seconds)
                assert post("/api/agent/run/active", {"chat_id": chat}) is None
                print("Stop palette: dismissal kept the run active; command cancelled it", flush=True)
                # A user-started goal save fails at the existing action notice,
                # while background reads remain quiet. Only owned state is stopped.
                stop_owned(daemon)
                daemon_stopped = True
                click_marker("Message...")
                run("xdotool", "type", "--clearmodifiers", "/goal Keep this", env=env)
                key("Return")
                shot("chat-goal-failure.png", "Couldn't save the goal.")
                key("ctrl+a")
                key("BackSpace")
                shot("chat-notice-cleared.png", "Wait for Stop", USER_PROMPT, psm=7)
                return
            if args.quote_selection:
                quote = "I found one edge case worth tightening: incomplete windows"
                click_marker("Message...")
                key("ctrl+shift+e")
                # Save the first frame: the notice can close while the standard shot settles.
                shutil.copyfile(wait_marker("Select some text first", "760x200+498+650", psm=6),
                                args.output / "27-quote-no-selection.png")
                def select_answer():
                    left, top, right, bottom = locate(quote, MAIN)
                    y = (top + bottom) // 2
                    run("xdotool", "mousemove", "--window", window, str(left), str(y),
                        "mousedown", "1", "sleep", ".2", "mousemove", "--window", window,
                        str(right), str(y), "sleep", ".2", "mouseup", "1", env=env)
                select_answer()
                shot("27-quote-button.png", ("Quote", "Ctrl+Shift+E"), "770x360+490+45")
                click_marker("Quote")
                peek = "772x138+496+665"
                note = "400x26+518+760"
                # Clicking outside this peek dismisses it; the note already has focus.
                shot("28-quote-chip-empty-note.png", (quote, "Remove"), peek, psm=11,
                     checks=(("Add a note", note, 7),))
                run("xdotool", "type", "--clearmodifiers", "Is this still true?", env=env)
                shot("28-quote-chip-note.png", "Is this still true", note, psm=7)
                key("Return")
                type_text("Explain this part.")
                # The message belongs in the main input, not the note behind it.
                wait_marker("Explain this part", "760x34+500+749", psm=7)
                key("Return")
                shot("29-sent-with-chips.png", "Explain this part",
                     checks=(("Quote", "70x24+688+250", 7),
                             ("Is this still true", "540x90+836+239", 11)))
                select_answer()
                key("ctrl+shift+e")
                wait_marker("Remove", peek)
                run("xdotool", "type", "--clearmodifiers", "Check this again.", env=env)
                shot("28-quote-shortcut.png", "Check this again", note, psm=7)
                key("Escape")
                key("ctrl+comma")
                click_marker("Shortcuts", navigation=True, rail=SETTINGS_RAIL)
                wait_marker("Add to chat", SETTINGS_PAGE, scroll=True)
                shot("settings-add-to-chat.png", "Add to chat", SETTINGS_PAGE)
                return
            if args.surface_selection:
                def click_side(marker):
                    left, top, right, bottom = locate(marker, SIDE_BODY)
                    click((left + right) // 2, (top + bottom) // 2)

                chat_region = "505x850+320+41"
                composer_region = "505x185+320+705"
                toggle_side_panel()
                wait_marker("New tab", SIDE_BODY)
                terminal_error = None
                if not args.skip_terminal:
                    click(1128, 491)
                    wait_marker("Terminal", SIDE_HEADER)
                    try:
                        # Drive the supervised shell, not a prefilled terminal view.
                        user_bus = Path(f"/run/user/{os.getuid()}/bus")
                        if not user_bus.is_socket():
                            raise RuntimeError(f"Terminal cannot access the systemd user bus at {user_bus}")
                        time.sleep(4)
                        click(1100, 300)
                        subprocess.run(["xclip", "-selection", "clipboard", "-i"],
                                       input="printf '%s\\n' 'Sample output' 'Window ready' 'Checks passed'",
                                       text=True, env=env, check=True, timeout=30,
                                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                        key("ctrl+shift+v")
                        key("Return")
                        # The last match is printed output rather than the command echo.
                        x, top, _, _ = locate("Sample output", SIDE_BODY)
                        _, end_top, right, end_bottom = locate("Checks passed", SIDE_BODY)
                        run("xdotool", "mousemove", "--window", window, str(x), str(top + 5),
                            "mousedown", "1", "sleep", ".2", "mousemove", "--window", window,
                            str(right + 3), str((end_top + end_bottom) // 2),
                            "sleep", ".2", "mouseup", "1", env=env)
                        shot("30-terminal-add-to-chat.png", "Add to chat", SIDE_BODY)
                        click_side("Add to chat")
                        shot("31-terminal-chip-in-composer.png", ("Terminal", "3 lines"), composer_region)
                    except (RuntimeError, OSError) as error:
                        terminal_error = error
                        run("import", "-window", window, str(args.output / "terminal-before-editor.png"), env=env)
                        print(f"Terminal selection capture: {error}", flush=True)
                    click(SIDE_LEFT + 173, 64)
                    wait_marker("New tab", SIDE_BODY)
                choose_surface("Editor")
                click_in("pipeline.py", "222x120+1207+135", psm=11, exact=False)
                # Wait for the buffer contents, not just the editor tab.
                # The second line establishes the painted buffer. The first is
                # exactly one fixed-height editor row above it.
                left, top, right, bottom = locate(
                    "observations", "305x18+893+144", scroll=False, psm=7)
                click((left + right) // 2, (top + bottom) // 2 - 19)
                key("Home")
                key("shift+Down")
                key("shift+Down")
                shot("32-editor-add-to-chat.png", "Add to chat", SIDE_BODY)
                if args.theme == "dark":
                    click_side("Add to chat")
                else:
                    key("ctrl+shift+e")
                shot("33-editor-chip-in-composer.png", ("pipeline.py", "L1–2"), composer_region)
                run("xdotool", "type", "--clearmodifiers", "Why is this check here?", env=env)
                key("Return")
                sent_markers = ("pipeline.py", "L1–2", "Why is this check here")
                if terminal_error is None and not args.skip_terminal:
                    shot("34-sent-editor-terminal-chips.png", sent_markers + ("Terminal",), chat_region)
                else:
                    shot("34-sent-editor-only.png", sent_markers, chat_region)
                # A browser page we own: select the document text using its keyboard.
                from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
                from threading import Thread
                class QuotePage(BaseHTTPRequestHandler):
                    def do_GET(self):
                        body = (
                            b"<!doctype html><title>Local selection test</title>"
                            b"<style>body{font:20px system-ui;color:#171717;background:white}</style>"
                            b"<p>Browser selection fixture</p>"
                        )
                        self.send_response(200)
                        self.send_header("Content-Type", "text/html; charset=utf-8")
                        self.send_header("Content-Length", str(len(body)))
                        self.end_headers()
                        self.wfile.write(body)

                with ThreadingHTTPServer(("127.0.0.1", 0), QuotePage) as page:
                    Thread(target=page.serve_forever, daemon=True).start()
                    try:
                        click(SIDE_LEFT + 173, 64)
                        wait_marker("New tab", SIDE_BODY)
                        choose_surface("Browser")
                        press_at(1060, 107)
                        key("ctrl+a")
                        type_text(f"http://127.0.0.1:{page.server_port}/")
                        key("Return")
                        wait_marker("Local selection test", SIDE_HEADER, psm=7)
                        # The loopback document is white in both themes. Read
                        # the actual streamed text before sending page input.
                        browser_document = "595x700+830+132"
                        page_marker = "Browser selection fixture"
                        left, top, right, bottom = locate(
                            page_marker, browser_document, scroll=False,
                            psm=11, inverse=args.theme == "dark")
                        # The pill's left edge sits on the pointer; it opens 34px above
                        # it unless that would leave the view, then 8px below. OCR only
                        # its label, so the white page never shares the crop.
                        x, y = (left + right) // 2, (top + bottom) // 2
                        press_at(x, y)
                        key("ctrl+a")
                        view_top = 128
                        pill_top = y - 34 if y - 34 - view_top >= 4 else y + 8
                        pill_label = f"72x17+{x + 24}+{pill_top + 4}"
                        shot("browser-add-to-chat.png", "Add to chat", pill_label, psm=7)
                        click_in("Add to chat", pill_label, psm=7)
                        shot("browser-quote-in-composer.png", "Browser selection fixture", composer_region)
                    finally:
                        page.shutdown()
                if terminal_error is not None:
                    raise terminal_error
                return
            if args.composer_mentions:
                wait_marker("The checks are complete", MAIN)
                click_marker("Message...")
                def type_text(text):
                    run("xdotool", "type", "--clearmodifiers", "--delay", "70", text, env=env)
                type_text("Look at @pipe")
                shot("19-mention-menu.png", "test_pipeline.py")
                type_text("#12-20")
                shot("20-mention-lines.png", "L12")
                key("Down")
                key("Up")
                key("Return")
                wait_marker("pipeline.py", "740x38+505+747")
                type_text("and ask @ve")
                shot("21-mention-agent.png", ("Vega", "river.csv"))
                key("Tab")
                type_text("to check it.")
                shot("22-chips-in-draft.png", ("Vega", "to check it"))
                key("ctrl+a")
                type_text("@ve")
                wait_marker("Subagent", MAIN)
                click_marker("Vega")
                wait_marker("Vega", "740x38+505+747")
                key("BackSpace")
                # The caret overlaps the placeholder in OCR. Check the empty field visually.
                shot("mentions-backspace-after.png", "Workspace write")
                run("xdotool", "windowsize", "--sync", window, "1440", "600", env=env)
                type_text("Look at @pipe")
                shot("19-mention-menu-short.png", ("pipeline.py", "test_pipeline.py"), "1112x552+320+40")
                key("ctrl+a")
                key("BackSpace")
                run("xdotool", "windowsize", "--sync", window, "1440", "900", env=env)
                key("ctrl+comma")
                click_marker("Shortcuts", navigation=True, rail=SETTINGS_RAIL)
                wait_marker(("After a chip", "Backspace"), SETTINGS_PAGE, scroll=True)
                shot("mentions-shortcuts.png", ("Mention a file or agent", "Backspace"), SETTINGS_PAGE)
                return
            if args.composer_paste:
                field = "740x176+508+611"

                def click_in(label, region):
                    left, top, right, bottom = locate(label, region)
                    click((left + right) // 2, (top + bottom) // 2)

                # Isolate the pill from the rest of the draft's OCR line.
                pill = "300x38+937+749"
                # The two chips belong to separate sent messages. Their text
                # stays independently legible when sparse OCR merges compact labels.
                wait_marker("Is this still true", "720x140+530+125", psm=6)
                wait_marker("Pasted", "198x68+1040+385", psm=6)
                shot("29-sent-with-chips.png", ("Explain this part", "Check these results"))
                click_marker("Message...")
                key("Up")
                key("Up")
                shot("26-recall-up.png", ("Explain this part", "edge case"), field)
                key("Up")
                shot("26-recall-mentions.png", ("pipeline.py", "Vega"), field)
                key("End")
                contents = "\n".join(
                    f"tests/test_pipeline.py::test_window_{i} PASSED [ {i * 100 // 42:2}%]"
                    for i in range(42)
                )
                def paste():
                    subprocess.run(["xclip", "-selection", "clipboard", "-i"], input=contents,
                                   text=True, env=env, check=True, timeout=30,
                                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                    key("ctrl+v")
                paste()
                shot("23-paste-chip.png", "42 lines", field)
                click_in("42 lines", pill)
                shot("24-paste-peek.png", ("Expand", "Remove", "PASSED"))
                click_in("Expand", "63x68+1118+499")
                shot("24-paste-expanded.png", ("test_window", "PASSED"), field)
                key("ctrl+a")
                key("BackSpace")
                key("Up")
                key("Up")
                key("Up")
                key("End")
                paste()
                click_in("42 lines", pill)
                click_in("Remove", "65x68+1181+499")
                shot("25-remove-chip.png", ("pipeline.py", "Vega"), field)
                paste()
                click_in("42 lines", pill)
                run("xdotool", "windowsize", "--sync", window, "1440", "600", env=env)
                shot("24-paste-peek-short.png", ("Expand", "Remove", "PASSED"), "1112x552+320+40")
                return
            if not args.composer_recall:
                shot("01-chat.png", "Message...")
            if args.pickers_only or args.picker_notices:
                runtime_pickers()
                if args.picker_notices:
                    # The isolated empty chat is centered at 1440×900 in both themes.
                    click(560, 512)
                    shot("06-project-menu.png", "Let the agent pick")
                if args.picker_notices and args.theme == "dark":
                    stop_owned(daemon)
                    daemon_stopped = True
                    click_marker("Let the agent pick")
                    shot("06-project-choice-failure.png",
                         ("Couldn't switch the project.", "Screenshot project"),
                         "370x155+492+359", psm=6)
                return
            if args.composer_recall:
                wait_marker("The checks are complete", MAIN)
                field = "720x47+512+744"
                click(549, 768)
                key("Up")
                shot("composer-recall-up.png", "Have another agent check the data assumptions", field, psm=6)
                return
            if args.composer_dialogs:
                open_saved_files()
                shot("composer-saved.png", ("Saved", "Project files"), MAIN, psm=11)
                key("Escape")
                return
            if args.browser_scroll:
                # Record the page area while the wheel turns, for scripts/scroll-sequence.py.
                from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
                from threading import Thread
                stripes = (Path(__file__).resolve().parent / "fixtures/scroll-stripes.html").read_bytes()

                class StripesPage(BaseHTTPRequestHandler):
                    def do_GET(self):
                        self.send_response(200)
                        self.send_header("Content-Type", "text/html; charset=utf-8")
                        self.send_header("Content-Length", str(len(stripes)))
                        self.end_headers()
                        self.wfile.write(stripes)

                    def log_message(self, *_):
                        pass

                def record_scroll(directory, mode):
                    directory.mkdir(parents=True)
                    geometry = dict(line.split("=", 1) for line in run(
                        "xdotool", "getwindowgeometry", "--shell", window, env=env).splitlines() if "=" in line)
                    # The page below the browser toolbar, as in the selection recipe.
                    left, top, width, height = 830, 132, 595, 700
                    screen_left, screen_top = int(geometry["X"]) + left, int(geometry["Y"]) + top
                    run("xdotool", "mousemove", "--window", window, "1300", "480", env=env)
                    time.sleep(.5)
                    ffmpeg = os.environ.get("CAPTURE_FFMPEG") or shutil.which("ffmpeg")
                    frames, wheels, recorder, stop_loop = [], [], None, []
                    if ffmpeg:
                        source = "ffmpeg x11grab, 60 fps"
                        recorder = subprocess.Popen(
                            [ffmpeg, "-hide_banner", "-loglevel", "error", "-f", "x11grab",
                             "-draw_mouse", "0", "-framerate", "60", "-video_size", f"{width}x{height}",
                             "-i", f"{env['DISPLAY']}+{screen_left},{screen_top}", "-t", "6",
                             "-compression_level", "1", str(directory / "%04d.png")],
                            env=env, stdout=subprocess.DEVNULL,
                            stderr=(directory.parent / "scroll-ffmpeg.log").open("w"))
                        deadline = time.monotonic() + 15
                        while not (directory / "0001.png").exists():
                            if recorder.poll() is not None or time.monotonic() > deadline:
                                raise RuntimeError("ffmpeg did not start recording")
                            time.sleep(.002)
                        started = time.monotonic()
                    else:
                        source = "ImageMagick import loop"

                        def loop():
                            while not stop_loop:
                                name = f"{len(frames) + 1:04d}.png"
                                moment = time.monotonic()
                                subprocess.run(
                                    ["import", "-window", "root", "-crop",
                                     f"{width}x{height}+{screen_left}+{screen_top}", "+repage",
                                     str(directory / name)], env=env, check=True, timeout=10,
                                    stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                                frames.append({"file": name, "t": moment})

                        recorder = Thread(target=loop, daemon=True)
                        recorder.start()
                    time.sleep(.4)
                    for direction, button, count in ((1, "5", 6), (-1, "4", 4)):
                        for _ in range(count):
                            sent = time.monotonic()
                            run("xdotool", "click", button, env=env)
                            # Stamped once the X server has the turn, as the app sees it.
                            wheels.append({"sent": sent, "t": time.monotonic(), "dy": direction})
                            time.sleep(.08)
                        time.sleep(1.2)
                    if isinstance(recorder, Thread):
                        stop_loop.append(True)
                        recorder.join(20)
                    else:
                        recorder.terminate()
                        recorder.wait(20)
                        # x11grab paces frames to the wall clock from the first one.
                        frames = [{"file": path.name, "t": started + index / 60}
                                  for index, path in enumerate(sorted(directory.glob("*.png")))]
                    (directory / "meta.json").write_text(json.dumps(
                        {"source": source, "x": 30, "top": 0, "height": height, "page": mode,
                         # The app sends wheel turns on and the page scrolls itself.
                         "predicts": False, "frames": frames, "wheels": wheels}))
                    print(f"Browser scroll {mode}: {len(frames)} frames by {source}", flush=True)

                with ThreadingHTTPServer(("127.0.0.1", 0), StripesPage) as page:
                    Thread(target=page.serve_forever, daemon=True).start()
                    try:
                        toggle_side_panel()
                        choose_surface("Browser")
                        # A long page, a sticky header, the page's end, a modal that turns
                        # scrolling off and a page that cancels the wheel itself.
                        for mode in ("long", "sticky", "bottom", "lock", "cancel"):
                            press_at(1060, 107)
                            key("ctrl+a")
                            type_text(f"http://127.0.0.1:{page.server_port}/?{mode}")
                            key("Return")
                            wait_marker(f"Scroll stripes {mode}", SIDE_HEADER, psm=7)
                            # Let the first pictures settle at the panel size.
                            time.sleep(3)
                            record_scroll(args.output / f"{mode}-scroll-frames", mode)
                        shot("browser-scroll-end.png", "Scroll stripes cancel", SIDE_HEADER, psm=7)
                    finally:
                        page.shutdown()
                return
            browser_capture_error = None
            if worker_rows and not args.subagent_bar:
                toggle_side_panel()
                wait_marker("New tab", SIDE_BODY)
            if args.parity_panels:
                if not args.skip_terminal:
                    choose_surface("Terminal")
                    time.sleep(4)
                    shot("panel-terminal.png", "Terminal", SIDE_HEADER)
                    click(SIDE_LEFT + 173, 64)
                choose_surface("Browser")
                shot("panel-browser.png", "Google", SIDE_BODY)
                # The placeholder is absent when the address already has a URL.
                click(1060, 107)
                key("ctrl+a")
                type_text("https://")
                key("Return")
                try:
                    shot("panel-browser-failure.png", "Enter a valid web address", f"600x150+{SIDE_LEFT}+41", psm=6)
                    run("xdotool", "windowsize", "--sync", window, "1060", "900", env=env)
                    try:
                        shot("panel-browser-failure-narrow.png", "Enter a valid web address", "424x150+628+41", psm=6)
                    finally:
                        run("xdotool", "windowsize", "--sync", window, "1440", "900", env=env)
                except RuntimeError as error:
                    browser_capture_error = error
                # Wait for GPUI to lay out the restored window; X11 can acknowledge the
                # resize before the Browser close control moves back to its wide position.
                wait_marker("Browser", f"195x47+{SIDE_LEFT}+41")
                click(SIDE_LEFT + 173, 64)
                shot("panel-browser-closed.png", "New tab", SIDE_BODY)

            if worker_rows:
                from tests.native_app_fixture import wait_for

                # The worker roster polls independently of the transcript. Send from the
                # open chat so the native composer attaches to this turn's run events.
                click_marker("Message...")
                type_text("Review three notes")
                key("Return")

                def child(assignment, status):
                    return next((row for row in post("/api/agent/workers", {"chat_id": chat})["workers"]
                                 if row["assignment"] == assignment and row["status"] == status), None)

                third = wait_for(lambda: child("Check the third note", "running"), 25)
                finished = wait_for(lambda: child("Check the first note", "completed"), 15)
                if not third or not finished:
                    rows = post("/api/agent/workers", {"chat_id": chat})["workers"]
                    import sqlite3
                    with sqlite3.connect(state / "data/kanto.sqlite3") as db:
                        results = db.execute(
                            "select substr(content, 1, 500) from messages where chat_id=? and role='tool'",
                            (chat,)).fetchall()
                    raise RuntimeError(f"Workers did not reach the capture states: {rows!r}; tool results: {results!r}")
                if args.subagent_bar:
                    bar_region = "756x215+496+600"
                    picker_region = "756x405+496+475"
                    shot("subagent-bar-working.png", "2 agents working", bar_region)
                    click_in("2 agents working", bar_region, psm=11, exact=False)
                    shot("subagent-picker-main.png", ("Check the second note", "Check the third note", "Previous agents"),
                         picker_region)
                    # Register both states against the same live row. The trailing slot is
                    # bounded by the panel's right edge, not the truncated task text.
                    worker_task = "Check the second note"
                    _, top, _, bottom = locate(worker_task, picker_region, scroll=False, psm=11)
                    middle = (top + bottom) // 2
                    timestamp = re.compile(r"\b(?:\d+:\d{2}|\d+\s*s)\b")
                    tail = f"52x22+1194+{middle - 11}"
                    shot("subagent-picker-timestamp.png", worker_task, picker_region,
                         checks=((timestamp, tail, 7),))
                    run("xdotool", "mousemove", "--window", window, "800", str(middle), env=env)
                    shot("subagent-picker-hover-stop.png", worker_task, picker_region,
                         pixels=((f"13x14+1224+{middle - 7}",
                                  "#A1A1A1" if args.theme == "dark" else "#5C5C5C"),),
                         keep_pointer=True)
                    key("Escape")
                    click_marker("Message...")
                    key("ctrl+x")
                    shot("subagent-bar-armed.png", ("next", "parent"), bar_region)
                    key("Down")
                    shot("subagent-bar-talking.png", "Talking to Reviewer", bar_region)
                    click_in("Talking to Reviewer", bar_region, psm=11, exact=False)
                    shot("subagent-picker-inside.png",
                         ("Screenshot chat", "Talking to Reviewer", "Check the third note", "Previous agents"),
                         picker_region)
                    click_in("Screenshot chat", picker_region, psm=11, exact=True)
                    wait_marker("2 agents working", bar_region)
                    click_in("2 agents working", bar_region, psm=11, exact=False)
                    click_in("Previous agents", picker_region, psm=11, exact=False)
                    shot("subagent-previous.png", ("Check the first note", "Done"), SIDE_BODY)

                    open_chats_tab()
                    open_sidebar_chat("Waiting for a review")
                    click_marker("Message...")
                    type_text("Wait for one review")
                    key("Return")
                    held = wait_for(lambda: next((row for row in
                        post("/api/agent/workers", {"chat_id": waiting_chat})["workers"]
                        if row["assignment"] == "Check the waiting note" and row["status"] == "running"),
                        None), 25)
                    if not held:
                        raise RuntimeError("Blocking worker did not reach Running")
                    shot("subagent-bar-waiting.png", "Waiting on 1 agent", bar_region,
                         checks=(("Stop", "64x58+1190+692", 11),
                                 ("Waiting for a", "1112x40+320+0", 11)))
                    return
                post("/api/agent/run/cancel", {"run_id": third["run_id"]})
                stopped = wait_for(lambda: child("Check the third note", "cancelled"), 20)
                rows = post("/api/agent/workers", {"chat_id": chat})["workers"]
                if not stopped or not child("Check the second note", "running"):
                    raise RuntimeError(f"Worker states did not settle after stopping the third: {rows!r}")
                choose_surface("Subagents")
                shot("panel-subagents.png", ("Running", "Done", "Stopped"), SIDE_BODY)
                shot("agent-faces-workers.png", ("Reviewer", "Check the first note"), SIDE_BODY)
                shot("agent-faces-spawned.png", "Check the second note", "505x670+320+40")
                click_dashboard()
                shot("agent-faces-dashboard.png", "Reviewer", MAIN)
                if browser_capture_error:
                    raise browser_capture_error
                return
            if not (args.sidebar_only or args.focus_only or args.editor_terminal_failures):
                # The composer's project and access menus; a press beside a menu closes it.
                left, top, right, bottom = locate("Screenshot project", COMPOSER_PROJECT, scroll=False, psm=7)
                click((left + right) // 2, (top + bottom) // 2)
                shot("06-project-menu.png", "Let the agent pick")
                click(700, 200)
                click_marker("Workspace write")
                shot("07-access-menu.png", (
                    "Read only", "Changes nothing", "Workspace write", "Only inside the project",
                    "Auto-review", "A reviewer blocks risky steps", "Full access", "No limits",
                ))
                click(700, 200)
            if args.sidebar_only:
                sidebar = f"{RAIL}x860+0+40"
                # Use a real checkout: a non-git project would not render a branch chip.
                # The daemon runs Git only from fixed system paths; without one there,
                # it cannot name the branch, so say so instead of failing on a missing chip.
                strip = "840x80+456+485"
                chips = [("project", "Screenshot project", "Let the agent pick")]
                if any(Path(directory, "git").is_file()
                       for directory in ("/run/current-system/sw/bin", "/usr/bin", "/bin")):
                    chips.append(("branch", "capture-main", "Main checkout"))
                else:
                    print("CHIP branch NOT CAPTURED: the runtime has no system Git", flush=True)
                for chip, label, menu_marker in chips:
                    left, top, right, bottom = locate(label, strip, scroll=False, psm=11)
                    x, y = (left + right) // 2, (top + bottom) // 2
                    marker = f"{right - left + 8}x24+{left - 4}+{y - 12}"
                    shot(f"chip-{chip}-rest.png", label, marker, psm=7)
                    run("xdotool", "mousemove", "--window", window, str(x), str(y), env=env)
                    shot(f"chip-{chip}-hover.png", label, marker, psm=7, keep_pointer=True)
                    press_at(x, y)
                    shot(f"chip-{chip}-open.png", label, marker, psm=7,
                         checks=((menu_marker, "840x500+456+42", 11),))
                    key("Escape")

                project_chevron("Personal")
                shot("sidebar-projects.png", ("Screenshot project", "Show all 9", "Personal", "Recent chats"), sidebar)
                project_chevron("Screenshot project")
                shot("sidebar-projects-collapsed.png", ("Screenshot project", "New project", "Recent chats"),
                     sidebar, absent=("Show all 9", "Draft the lab update"))
                project_chevron("Screenshot project")
                click_in("Show all 9", sidebar_body, psm=11, navigation=True)
                shot("sidebar-project-open.png",
                     ("Screenshot project", "Screenshot chat", "Review results", "Show less",
                      "New project", "Recent chats"), sidebar,
                     absent=("Show all 9",), checks=(("Projects", sidebar_tabs, 7),))
                open_sidebar_chat("Screenshot chat")
                wait_marker("Show less", sidebar_body)
                click_in("Show less", sidebar_body, psm=11, navigation=True)
                shot("sidebar-projects-again.png", ("Show all 9", "Recent chats"), sidebar,
                     absent=("Show less", "Review results", "Screenshot chat"))
                # The expanded leaf opened a chat in the workspace, not another sidebar page.
                wait_marker("Screenshot chat", "1112x40+320+0", psm=11)

                click_sidebar_tab("Bots")
                shot("sidebar-bots.png", "Reviewer", sidebar)
                key("Left")
                shot("sidebar-tab-bots-focused.png", "Reviewer", sidebar)
                key("Right")
                shot("sidebar-tab-projects-focused.png", "Recent chats", sidebar)
                key("End")
                key("Right")
                shot("sidebar-tab-chats-focused.png", "Loose chat", sidebar)
                key("Home")
                key("space")
                key("Return")
                shot("sidebar-tab-home-focused.png", "Reviewer", sidebar)
                # The pointer right of the bot's name: its face turns to look at it.
                left, top, right, bottom = locate("Reviewer", sidebar, navigation=True)
                run("xdotool", "mousemove", "--window", window, str(right + 80),
                    str((top + bottom) // 2), env=env)
                time.sleep(1)
                run("import", "-window", window, str(args.output / "sidebar-bots-hover.png"), env=env)
                print("sidebar-bots-hover.png: pointer on the Reviewer row", flush=True)
                click_sidebar_tab("Chats")
                shot("sidebar-chats.png", "Loose chat", sidebar)
                page_request = {"request": {"group": "All", "query": "", "after": None, "limit": 100}}
                before = post("/api/conversations/page", page_request)["chats"]
                moved = before[1]
                click_marker(moved["title"], navigation=True)
                key("alt+Up")
                shot("sidebar-chats-key-up.png", moved["title"], sidebar)
                after = post("/api/conversations/page", page_request)["chats"]
                assert [row["id"] for row in after] == [
                    row["id"] for row in [before[1], before[0], *before[2:]]], (before, after)
                # No click: Down must still reach the moved row after the listing reload.
                key("alt+Down")
                shot("sidebar-chats-key-down.png", moved["title"], sidebar)
                def order(rows):
                    return [row["id"] for row in rows]

                restored = post("/api/conversations/page", page_request)["chats"]
                assert order(restored) == order(before), (restored, before)
                key("alt+Up")
                time.sleep(args.settle_seconds)
                assert order(post("/api/conversations/page", page_request)["chats"]) == order(after)
                stop_owned(app)
                app, window = start_app()
                click_sidebar_tab("Chats")
                shot("sidebar-chats-reopened.png", "Loose chat", sidebar)
                assert order(post("/api/conversations/page", page_request)["chats"]) == order(after)
                print("Sidebar Alt+Up/Down: order persisted, focus retained, reopen passed", flush=True)
                # The machine switcher fills the left of the footer.
                click(100, 874)
                shot("sidebar-machine-menu.png", "Add machine", "320x220+0+640")
                click(700, 200)
                click_dashboard()
                shot("sidebar-dashboard.png", "Dashboard", "1112x90+320+40")
                def back_to_dashboard():
                    # Escape closes the settings window over the dashboard.
                    key("Escape")
                    wait_marker("Dashboard", "1112x90+320+40")

                click(257, 874)
                shot("sidebar-usage-empty.png", "No usage yet", SETTINGS_PAGE,
                     checks=(("Usage", SETTINGS_HEADER, 11),))
                back_to_dashboard()
                now = int(time.time())
                seed_usage_history(state / "data/kanto.sqlite3", binding["principal_id"],
                                   str(project_id), now)
                report = post("/api/provider/usage/report", {"query": {
                    "from": now - 86400, "until": now, "granularity": "hour",
                    "utc_offset_minutes": 0, "search": "", "page_size": 50}})
                summary = report["summary"]
                assert (summary["logical_requests"], summary["physical_attempts"],
                        summary["costs"][0]["millionths"]) == (24, 24, 57600), summary
                click(257, 874)
                wait_marker("24 requests", SETTINGS_PAGE, checks=(("Usage", SETTINGS_HEADER, 11),))
                click_in("Past 24h", SETTINGS_HEADER, psm=11, rail=SETTINGS_RAIL)
                shot("sidebar-usage.png", "24 requests", SETTINGS_PAGE,
                     checks=(("Usage", SETTINGS_HEADER, 11),), absent=("No usage yet",))
                back_to_dashboard()
                # Lose only this capture's disposable daemon. The machine picker
                # and loaded lists must stay usable without adding failure rows.
                stop_owned(daemon)
                daemon_stopped = True
                time.sleep(args.settle_seconds)
                click(100, 874)
                shot("sidebar-machine-menu-missed-read.png", "Add machine", "320x220+0+640")
                click(700, 200)
                for name, marker in (("Bots", "Reviewer"),
                                     ("Projects", "Recent chats"),
                                     ("Chats", "Loose chat")):
                    click_sidebar_tab(name)
                    if name == "Bots":
                        # Keep the bot face out of the OCR line; the row remains in the PNG.
                        shot("sidebar-bots-missed-read.png", marker, "160x30+72+232", psm=7)
                    else:
                        shot(f"sidebar-{name.lower()}-missed-read.png", marker, sidebar)
                return
            if args.motion_only:
                # Exercise shell controls only; do not open any right-panel surface.
                def add_menu_point():
                    left, top, _, bottom = locate(
                        "Workspace write", "190x36+538+455", scroll=False, psm=7)
                    # The access label sits 44px to the right of the plus center.
                    return left - 44, (top + bottom) // 2

                x, y = add_menu_point()
                run("xdotool", "mousemove", "--window", window, str(x), str(y),
                    "sleep", ".15", "mousedown", "1", env=env)
                time.sleep(.2)
                run("import", "-window", window, str(args.output / "motion-pressed-add.png"), env=env)
                run("xdotool", "mouseup", "1", env=env)
                wait_marker("Upload files", "295x92+501+487", psm=6)
                key("Escape")
                # Focus the selected Projects tab, not its content heading.
                left, top, right, bottom = locate("Projects", "98x38+112+168",
                                                  navigation=True, scroll=False, psm=7)
                press_at((left + right) // 2, (top + bottom) // 2)
                key("Home")
                tab_panel = "315x285+0+205"
                shot("motion-bots.png", "No bots yet", tab_panel, psm=11)
                key("End")
                shot("motion-chats.png", "Screenshot chat", tab_panel, psm=11)
                key("ctrl+shift+p")
                shot("02-palette.png", "commands", PALETTE_SEARCH, psm=7)
                run("xdotool", "type", "--clearmodifiers", "Search", env=env)
                # Filtering to one result recenters the shorter palette.
                wait_marker("Search", "530x48+445+394", psm=7)
                search_result = "190x30+458+460"
                shot("motion-palette-filtered.png", "Search chats", search_result, psm=7)
                # Activate the command from the palette; a field may consume Ctrl+F.
                click_in("Search chats", search_result, psm=7)
                # In dark mode the caret and Inter's 'a' can split the OCR word "Search".
                shot("motion-search.png", "Screenshot chat", "330x32+463+463", psm=7,
                     checks=((("Search chats", "|Sec|rch chats"), "375x42+444+397", 7),))
                key("Escape")
                # Close/reopen the actual chat tab, keeping the existing draft owner.
                # The tab's close button sits just after its title, at the tab's right end.
                _, top, right, bottom = locate("Screenshot chat", "1112x40+320+0")
                click(right + 14, (top + bottom) // 2)
                click_marker("Screenshot chat", navigation=True)
                shot("motion-tab-reopened.png", "Screenshot chat", "1112x89+320+0")
                press_at(*add_menu_point())
                shot("motion-add-menu.png", "Upload files", "295x92+501+487", psm=6)
                return
            if not args.focus_only and not args.editor_terminal_failures:
                key("ctrl+shift+p")
                shot("02-palette.png", "commands", PALETTE_SEARCH, psm=7)
                key("Escape")
                key("ctrl+space")
                shot("03-ctrl-space.png", ("General", "All commands", "Settings"),
                     "132x228+722+656", psm=6)
                key("Escape")
                runtime_pickers()
                click(700, 200)
                click(700, 200)
            key("ctrl+space")
            key("p")
            shot("05-panel-empty.png", "New tab", SIDE_BODY)
            # Start each surface from the empty picker and click its row by its label.
            for name in ("browser", "terminal", "editor", "desktop", "subagents"):
                if args.skip_terminal and name == "terminal":
                    continue
                if args.focus_only and name != "terminal":
                    continue
                if args.editor_terminal_failures and name not in ("editor", "terminal"):
                    continue
                wait_marker("New tab", SIDE_BODY)
                click_in(name.capitalize(), SIDE_BODY, psm=11)
                wait_marker(name, SIDE_HEADER)
                if name == "terminal":
                    # Let supervised startup finish before sending input, and retain its
                    # visible failure too when the capture host cannot start a shell.
                    time.sleep(4)
                    shot("panel-terminal.png", name, SIDE_HEADER)
                    if args.editor_terminal_failures:
                        wait_marker("Restart", SIDE_BODY)
                        moved = state / "moved-project"
                        project.rename(moved)
                        try:
                            click_marker("Restart")
                            shot("panel-terminal-restart-failure.png", "start the terminal", SIDE_BODY)
                        finally:
                            moved.rename(project)
                    if args.check_terminal:
                        terminal_error = None
                        try:
                            # The supervised shell uses this address regardless of the capture bus.
                            user_bus = Path(f"/run/user/{os.getuid()}/bus")
                            try:
                                bus_available = user_bus.is_socket()
                            except PermissionError:
                                bus_available = False
                            if not bus_available:
                                raise RuntimeError(f"Terminal cannot access the systemd user bus at {user_bus}")
                            # Exercise the real focused GPUI input -> daemon PTY -> painted output.
                            click(1100, 300)
                            run("xdotool", "type", "--clearmodifiers", "--delay", "80", "pwd", env=env)
                            key("Return")
                            shot("panel-terminal-running.png", str(project), SIDE_BODY)
                        except RuntimeError as error:
                            terminal_error = error
                        if args.focus_only:
                            if not terminal_error:
                                run("xdotool", "type", "--clearmodifiers", "exit", env=env)
                                key("Return")
                            wait_marker("Restart", SIDE_BODY)
                            click(1100, 300)
                            key("a")
                            shot("panel-terminal-input-refused.png", "send to the terminal", SIDE_BODY)
                            # Removing the disposable project makes this start fail definitively.
                            # Keep the daemon running so this isn't an ambiguous network failure.
                            project.rename(state / "moved-project")
                            click_marker("Restart")
                            shot("panel-terminal-restart-failure.png", "Couldn't start the terminal.", SIDE_BODY)
                            if terminal_error:
                                raise terminal_error
                            return
                        if terminal_error:
                            raise terminal_error
                        print("Terminal boundary: pwd rendered the project directory", flush=True)
                if name != "terminal":
                    shot(f"panel-{name}.png", name, SIDE_HEADER)
                if name == "editor":
                    # Remove the file after Explorer lists it, then exercise retry and a save conflict.
                    readme = project / "README.md"
                    text = readme.read_text()
                    left, top, right, bottom = locate("README.md", SIDE_BODY)
                    file_x, file_y = (left + right) // 2, (top + bottom) // 2
                    readme.unlink()
                    click(file_x, file_y)
                    shot("panel-editor-open-failure.png", "open the file", SIDE_BODY)
                    readme.write_text(text)
                    click(file_x, file_y)
                    shot("panel-editor-open.png", "capture workspace", SIDE_BODY)
                    click(SIDE_LEFT + 80, 165)
                    run("xdotool", "type", "--clearmodifiers", "Draft", env=env)
                    readme.write_text("Changed on disk\n")
                    key("ctrl+s")
                    shot("panel-editor-save-conflict.png", "Check the file on disk",
                         "218x28+837+128", psm=7, checks=(("Draft", "350x90+845+152", 6),))
                    assert readme.read_text() == "Changed on disk\n"
                    readme.write_text(text)
                if args.editor_terminal_failures and name == "editor":
                    if args.skip_terminal:
                        print("Terminal checks skipped (--skip-terminal).", flush=True)
                    return
                if name == "browser":
                    # The active fill wins on pointer hover/press; keyboard focus uses hover fill.
                    left, top, right, bottom = locate("Browser", SIDE_HEADER)
                    run("xdotool", "mousemove", "--window", window,
                        str((left + right) // 2), str((top + bottom) // 2), env=env)
                    time.sleep(.3)
                    run("import", "-window", window, str(args.output / "panel-tab-active-hover.png"), env=env)
                    run("xdotool", "mousedown", "1", env=env)
                    time.sleep(.3)
                    run("import", "-window", window, str(args.output / "panel-tab-active-pressed.png"), env=env)
                    run("xdotool", "mouseup", "1", env=env)
                    # The separator takes focus; Tab traverses root and then the tab.
                    click(SIDE_LEFT - 1, 300)
                    key("Tab")
                    key("Tab")
                    run("xdotool", "mousemove", "1438", "898", env=env)
                    time.sleep(.3)
                    run("import", "-window", window, str(args.output / "panel-tab-keyboard-focus.png"), env=env)
                # The single 180px tool tab has its close button at this position.
                click(SIDE_LEFT + 173, 64)
                wait_marker("New tab", SIDE_BODY)
            key("ctrl+space")
            key("p")
            if args.focus_only:
                return
            click_dashboard()
            shot("09-dashboard.png", "Dashboard", "1112x90+320+40")
            click_marker("Scheduled", navigation=True)
            wait_marker("Scheduled", "260x70+320+42", psm=6)
            # The fresh daemon has no schedules: one card, "Nothing scheduled yet" over Add schedule.
            scheduled_add = "600x130+330+105"
            shot("10-scheduled.png", "Add schedule", scheduled_add, psm=6)
            if args.shell_only:
                return
            click_in("Add schedule", scheduled_add, psm=6)
            shot("schedule-editor.png", ("New schedule", "Task", "Where", "Name", "Prompt"),
                 "820x650+310+125")
            key("Escape")
        if args.desk2_failures and "chat" in args.settings:
            with block_preference(config / "desktop-settings.json"):
                key("ctrl+o")
                shot("chat-tool-view-save-rejected.png", "Couldn't save the Tool calls setting.",
                     "375x70+1065+830")
        def open_capture_settings():
            if args.settings and "shortcuts" in args.settings:
                # A fresh process has only New chat. Establish the tab we must
                # get back to before Settings has a chance to change it.
                click_marker("Screenshot chat", navigation=True)
                wait_marker("Screenshot chat", "1112x40+320+0", psm=11)
            key("ctrl+comma")

        open_capture_settings()
        skipped = []
        captured_page = False
        for slug, title in SETTINGS:
            if args.settings and slug not in args.settings:
                continue
            try:
                if app.poll() is not None or (args.settings and captured_page):
                    # Start each focused page without another page's focus or scroll state.
                    stop_owned(app)
                    app, window = start_app()
                    open_capture_settings()
                captured_page = True
                if slug == "projects":
                    # The sidebar's Projects tab first, then the Settings page listing them.
                    key("Escape")
                    wait_marker(("Bots", "Projects", "Chats"), sidebar_tabs, psm=6)
                    capture_projects()
                    key("ctrl+comma")
                    wait_marker("Settings", SETTINGS_TITLE)
                    click_marker(title, navigation=True, rail=SETTINGS_RAIL)
                    shot("settings-projects-list.png",
                         ("Projects", "Screenshot project", "Personal", "Add project"),
                         SETTINGS_PAGE)
                    # A project's row opens its own page; Escape closes it again.
                    click_in("Screenshot project", SETTINGS_PAGE, psm=11, exact=False)
                    shot("settings-projects-detail.png",
                         ("Screenshot project", "Folder", "Chats", "Screenshot chat"),
                         SETTINGS_PAGE, absent=("Add project",))
                    key("Escape")
                    wait_marker("Add project", SETTINGS_PAGE)
                    continue
                click_marker(title, navigation=True, rail=SETTINGS_RAIL)
                # Check the page's own title row, never the rail's same-named link.
                if args.preference_failures and slug == "appearance":
                    run("xdotool", "windowsize", "--sync", window, "1440", "1240", env=env)
                if args.settings_failures and slug == "providers":
                    wait_marker("Personal", SETTINGS_PAGE)
                if args.settings_avatars and slug != "general":
                    # The local label only appears when the machine tabs do. OCR can miss
                    # the deliberately dimmed label of the offline machine.
                    wait_marker("studio", SETTINGS_MACHINE)
                shot(f"settings-{slug}.png", title, SETTINGS_HEADER)
                if args.preference_failures and slug == "appearance":
                    shot("settings-appearance-tall.png",
                         ("Color scheme", "Chat background", "Typography"),
                         SETTINGS_TALL_PAGE)
                if args.settings_avatars:
                    if slug == "general":
                        left, top, right, bottom = locate("Last used", SETTINGS_PAGE, scroll=False)
                        click((left + right) // 2, (top + bottom) // 2)
                        shot("settings-general-startup-machine.png", "Research VPS", SETTINGS_PAGE)
                    if slug == "machines":
                        shot("settings-machines-list.png",
                             ("Machines", "studio", "Research VPS", "Add machine", "Paired devices",
                              "Add device"), SETTINGS_PAGE)
                        # A machine's row opens its own page; Escape closes it again.
                        click_in("Research VPS", SETTINGS_PAGE, psm=11, exact=False)
                        shot("settings-machines-detail.png", ("Research VPS", "Connection"),
                             SETTINGS_PAGE, absent=("Paired devices",))
                        key("Escape")
                        wait_marker(("Paired devices", "Add device"), SETTINGS_PAGE)
                        click_in("Add device", SETTINGS_PAGE, psm=11, exact=False)
                        shot("settings-machines-add-device.png",
                             ("Add device", "Pairing code", "Paste it on the new device", "Copy"),
                             SETTINGS_PAGE)
                        key("Escape")
                        wait_marker("Add machine", SETTINGS_PAGE)
                        click_in("Add machine", SETTINGS_PAGE, psm=11, exact=False)
                        shot("settings-machines-add-machine.png",
                             ("Add machine", "Pairing code", "Cancel", "Next"), SETTINGS_PAGE)
                        key("Escape")
                    if slug == "agents":
                        click_marker("Sisyphus", rail=SETTINGS_RAIL)
                        left, top, _, bottom = locate(
                            "Primary coding agent", SETTINGS_PAGE, scroll=False)
                        click(left + 10, (top + bottom) // 2)
                        key("ctrl+a")
                        description = "Reviews code after a change"
                        run("xdotool", "type", "--clearmodifiers", description, env=env)
                        shot("settings-agents-editor.png", description, SETTINGS_PAGE)
                        # An added agent saves itself after a typing pause.
                        deadline = time.monotonic() + SCREEN_TIMEOUT
                        while True:
                            configuration = post("/api/app/configuration/load", {})
                            agent = next(agent for agent in configuration["agents"] if agent["id"] == agent_id)
                            if agent["description"] == description or time.monotonic() > deadline:
                                break
                            time.sleep(0.2)
                        assert agent["description"] == description, agent["description"]
                        print("Agent description saved and read back", flush=True)
                    if slug == "bots":
                        click_marker("Kanto", rail=SETTINGS_RAIL)
                        shot("settings-bot-detail.png", "Instructions", SETTINGS_PAGE)
                        secrets_area = SETTINGS_PAGE
                        wait_marker("No saved secrets yet", secrets_area, scroll=True)
                        shot("settings-bot-detail-secrets.png", "No saved secrets yet", secrets_area)
                    continue
                if args.settings and slug == "providers":
                    dialog = "478x655+481+120"

                    def pick_in_dialog(label, region=dialog, psm=11):
                        left, top, right, bottom = locate(label, region, scroll=False, psm=psm)
                        click((left + right) // 2, (top + bottom) // 2)

                    def choose_claude(capture_picker=False):
                        click_marker("Add provider", rail=SETTINGS_RAIL)
                        if capture_picker:
                            shot("settings-providers-add-provider.png", "Claude", "140x24+492+301", psm=7)
                        pick_in_dialog("Claude", "140x24+492+301", psm=7)
                        click(910, 677)  # Add in the provider picker footer.

                    choose_claude(capture_picker=True)
                    wait_marker("Connect with", dialog)
                    shot("settings-providers-add-method.png", "Name", "92x26+494+512", psm=7)
                    pick_in_dialog("API key", "85x180+495+400")
                    shot("settings-providers-key.png", "Name", "125x100+495+450")
                    if args.settings_failures or args.desk2_failures:
                        # The labels are above their fields. Enter a key only in the disposable build.
                        _, top, _, bottom = locate("Name", "135x105+495+450", scroll=False)
                        click(555, (top + bottom) // 2 + 24)
                        type_text("Personal")
                        _, top, _, bottom = locate("API key", "120x100+495+500", scroll=False)
                        click(555, (top + bottom) // 2 + 24)
                        type_text("capture-key")
                        click(906, 654)  # API-key dialog's Connect button.
                        shot("settings-providers-key-rejected.png", "Couldn't connect.", dialog)
                    click(1200, 650)

                if args.settings_failures and slug == "providers":
                    # Locate only the account row, not the previous dialog's Name field.
                    _, top, _, bottom = locate("Personal", "146x24+509+121", psm=7, exact=True)
                    press_at(1212, (top + bottom) // 2 + 9)
                    shot("settings-providers-switch-rejected.png", "Couldn't save the account.",
                         "220x26+971+129", psm=7)
                    click_in("Personal", "146x24+509+121", psm=7)
                    account_dialog = "480x280+480+302"
                    wait_marker(("Account", "Personal", "Refresh"), account_dialog, psm=6)
                    click_in("Refresh", "66x37+496+456", psm=7)
                    shot("settings-providers-detail-rejected.png", "Couldn't refresh the account.",
                         account_dialog, psm=6)
                    # Click the backdrop, not a control that can move when the error appears.
                    click(1200, 650)

                    choose_claude()
                    wait_marker("Connect with", dialog)
                    click(911, 606)  # Sign in in the connect-method footer.
                    _, top, _, bottom = locate("Paste the address here", SETTINGS_PAGE, scroll=False)
                    click(555, (top + bottom) // 2)
                    address = "https://example.com/sign-in"
                    type_text(address)
                    shot("settings-providers-sign-in-link.png", "Sign-in link", SETTINGS_PAGE)
                    left, top, right, bottom = locate("Finish", SETTINGS_PAGE, scroll=False)
                    click(right - 5, (top + bottom) // 2)
                    shot("settings-providers-sign-in-ended.png", "Couldn't sign in to the account.",
                         SETTINGS_PAGE)
                    pick_in_dialog("Close", SETTINGS_PAGE)

                if args.settings_failures and slug == "models":
                    _, top, _, bottom = locate("Agent", "80x390+483+290",
                                               scroll=False, exact=True, psm=11)
                    click(1080, (top + bottom) // 2)  # Agent selector
                    click_marker("Sisyphus", rail=SETTINGS_RAIL)
                    shot("settings-models-default-rejected.png", "Couldn't save defaults",
                         SETTINGS_PAGE)

                    click_marker("Personal pool", rail=SETTINGS_RAIL)
                    wait_marker("Personal pool", SETTINGS_HEADER)
                    wait_marker("Slug", "768x300+472+80", scroll="up", psm=6)
                    _, _, _, bottom = locate("Slug", "768x225+472+80", scroll=False, psm=6, exact=True)
                    click(615, bottom + 18)
                    key("ctrl+a")
                    type_text("bad slug")  # Nonempty, but rejected by the pool API.
                    wait_marker("bad slug", "768x225+472+80", psm=6)
                    left, top, right, bottom = locate("Save", "768x49+472+843", scroll=False)
                    click((left + right) // 2, (top + bottom) // 2)
                    shot("settings-models-pool-rejected.png", "Couldn't save pool",
                         "768x49+472+843")
                    left, top, right, bottom = locate("Close", "768x49+472+843", scroll=False)
                    click((left + right) // 2, (top + bottom) // 2)

                if args.desk2_failures and slug == "agents":
                    click_marker("Add agent", rail=SETTINGS_RAIL)
                    shot("settings-agents-add-rejected.png", "Couldn't add the agent.", SETTINGS_PAGE)
                    click_marker("Sisyphus", rail=SETTINGS_RAIL)
                    shot("settings-agents-editor.png", "Use in chats", SETTINGS_PAGE)
                    # The name heads the page; typing saves after a pause, and the save fails.
                    left, top, right, bottom = locate("Sisyphus", "768x60+472+110", scroll=False, psm=7)
                    click(right - 4, (top + bottom) // 2)
                    key("End")
                    type_text(" draft")
                    shot("settings-agents-save-rejected.png", "Couldn't save this agent.", SETTINGS_PAGE)
                    # Duplicate sits in the ⋯ menu at the end of the name row.
                    click(1226, (top + bottom) // 2)
                    click_marker("Duplicate", rail=SETTINGS_RAIL)
                    shot("settings-agents-duplicate-rejected.png", "Couldn't duplicate the agent.", SETTINGS_PAGE)
                    continue
                if args.desk2_failures and slug == "memory":
                    wait_marker("How agents remember", SETTINGS_PAGE)
                    # The first "Memory agent" is the switch row; its switch ends the row.
                    _, top, _, bottom = locate("Memory agent", SETTINGS_PAGE, scroll=False)
                    click(1211, (top + bottom) // 2)
                    shot("settings-memory-mode-rejected.png", "Couldn't save memory.", SETTINGS_PAGE)
                    continue
                if args.desk2_failures and slug == "media":
                    _, top, _, bottom = locate("Read replies aloud", SETTINGS_PAGE, scroll=False)
                    click(1212, (top + bottom) // 2)
                    wait_marker("Unsaved changes", "160x45+472+520")
                    click(1208, 543)  # Save in the media footer.
                    shot("settings-media-save-rejected.png", "Couldn't save the media settings.", SETTINGS_PAGE)
                    continue
                if args.desk2_failures and slug == "editor-terminal":
                    dialog = "478x655+481+120"
                    # The shell fields sit inline and save shortly after typing stops.
                    _, top, _, bottom = locate("System default", SETTINGS_PAGE, scroll=False)
                    click(700, (top + bottom) // 2)
                    type_text("bash")
                    # A failed save is a toast centred near the window's bottom edge.
                    shot("settings-editor-save-rejected.png", "Couldn't save the editor settings.",
                         "700x70+370+800", psm=6)
                    for _ in range(4):
                        key("BackSpace")
                    click_marker("Add language", rail=SETTINGS_RAIL)
                    shot("settings-editor-language.png", "Language server", dialog)
                    known = post("/api/lsp/known-servers", {})
                    assert any(item["id"] == "rust-analyzer" and item["path"] ==
                               str(state / "lsp-bin/rust-analyzer") for item in known), known
                    click_in("Use for Rust", dialog, psm=11, exact=False)
                    # The detected-server action fills the Rust row and first
                    # attempts registration. Wait for its refusal before retrying
                    # explicitly from the populated language editor.
                    trust_error = "Couldn't set up the language server."
                    wait_marker(trust_error, "305x22+494+543", psm=7,
                                checks=(("Trust and register", "142x23+495+331", 7),))
                    left, top, right, bottom = locate("Trust and register", dialog, scroll=False)
                    trust_y = (top + bottom) // 2
                    press_at((left + right) // 2, trust_y)
                    # The modal re-centers when the error moves from the detected
                    # server into the selected row. Locate the action again.
                    wait_marker(trust_error, f"310x85+495+{trust_y - 25}", psm=11)
                    _, top, _, bottom = locate("Trust and register", dialog, scroll=False)
                    shot("settings-editor-trust-rejected.png", ("Trust and register", "Cancel", "Save"),
                         dialog, checks=((trust_error, f"310x44+495+{bottom + 4}", 11),))
                    continue
                if args.desk2_failures and slug == "models":
                    click_marker("Defaults for every model", rail=SETTINGS_RAIL)
                    wait_marker("Codemode", SETTINGS_PAGE)
                    click_in("Off", SETTINGS_PAGE, psm=11, rail=SETTINGS_RAIL)
                    shot("settings-models-rule-rejected.png", "Couldn't save these settings",
                         SETTINGS_PAGE)
                    continue
                if args.desk2_failures and slug == "appearance":
                    run("xdotool", "mousemove", "--window", window, "860", "810", env=env)
                    time.sleep(args.settle_seconds)
                    run("import", "-window", window,
                        str(args.output / "settings-appearance-picker-hover.png"), env=env)
                    continue
                if args.desk2_failures and slug == "bots":
                    # Read the bot's label independently of its face and subtitle.
                    click_in("Reviewer", "236x22+521+236", psm=7)
                    click(660, 153)
                    key("End")
                    type_text(" draft")
                    # The scrollable editor also has a "No saved secrets" row.
                    left, top, right, bottom = locate("Save", "100x40+1140+846",
                                                       scroll=False, psm=7, exact=True)
                    click((left + right) // 2, (top + bottom) // 2)
                    shot("settings-bot-save-rejected.png", "Couldn't save the bot.", SETTINGS_PAGE)
                    click_marker("Remove bot", rail=SETTINGS_RAIL)
                    click(910, 500)
                    shot("settings-bot-remove-rejected.png", "Couldn't remove the bot.", SETTINGS_PAGE)
                    continue
                if args.preference_failures and slug in ("general", "notifications", "chat"):
                    # Refuse persistence in this capture's disposable home.
                    with block_preference(config / "desktop-settings.json"):
                        label = {"general": "Confirm before delete",
                                 "notifications": "Run finished", "chat": "Paste files as attachments"}[slug]
                        _, top, _, bottom = locate(label, SETTINGS_PAGE)
                        click(1212, (top + bottom) // 2)
                        message = {
                            "general": "Couldn't save the general settings.",
                            "notifications": "Couldn't save the notifications.",
                            "chat": "Couldn't save the chat settings.",
                        }[slug]
                        shot(f"settings-{slug}-write-rejected.png", message, SETTINGS_PAGE)
                if args.preference_failures and slug == "appearance":
                    tall_page = SETTINGS_TALL_PAGE
                    # The tall view shows the full drop area without scrolling.
                    left, top, right, bottom = locate("Your picture", "180x32+1000+796", psm=7,
                                                      scroll=False)
                    x, y = (left + right) // 2, (top + bottom) // 2 - 26
                    run("xdotool", "mousemove", "--window", window, str(x), str(y), env=env)
                    time.sleep(.3)
                    run("import", "-window", window,
                        str(args.output / "settings-appearance-picker-hover.png"), env=env)
                    bad_image = state / "not-an-image.png"
                    bad_image.write_text("This is not an image.")
                    click(x, y)
                    try:
                        run("xdotool", "search", "--onlyvisible", "--name", "Choose image or GIF",
                            env=env)
                    except subprocess.CalledProcessError:
                        pass  # Some headless desktops reject the file prompt itself.
                    else:
                        run("xdotool", "key", "ctrl+l", env=env)
                        run("xdotool", "type", str(bad_image), env=env)
                        run("xdotool", "key", "Return", env=env)
                    shot("settings-appearance-open-rejected.png",
                         "Couldn't open the image. Choose it again.",
                         "385x27+481+828", psm=7)

                    # Use a local picture; no server state is involved in a background write.
                    picture = state / "background.png"
                    run("convert", "-size", "900x200", "gradient:#2c617d-#d08b65", str(picture),
                        env=env)
                    (config / "desktop-background.json").write_text(json.dumps({
                        "image": base64.b64encode(picture.read_bytes()).decode(), "opacity": 30,
                    }))
                    stop_owned(app)
                    app, window = start_app()
                    key("ctrl+comma")
                    click_marker(title, navigation=True, rail=SETTINGS_RAIL)
                    run("xdotool", "windowsize", "--sync", window, "1440", "1240", env=env)
                    wait_marker("Remove", tall_page)
                    shot("settings-appearance-with-image.png", "Opacity", tall_page)
                    with block_preference(config / "desktop-background.json"):
                        left, top, right, bottom = locate("75%", "245x100+1000+1020")
                        click((left + right) // 2, (top + bottom) // 2)
                        shot("settings-appearance-opacity-rejected.png",
                             "Couldn't change the background opacity.", tall_page)
                if args.preference_failures and slug == "agents":
                    click_marker("Sisyphus", rail=SETTINGS_RAIL)
                    shot("settings-agents-editor.png", ("Use in chats", "Use as a subagent"), SETTINGS_PAGE)
                if args.preference_failures and slug == "models":
                    click_marker("Defaults for every model", rail=SETTINGS_RAIL)
                    shot("settings-models-rule.png", ("Codemode", "System prompt"),
                         SETTINGS_PAGE)
                if slug == "bots":
                    click_marker("Add bot", rail=SETTINGS_RAIL)
                    wait_marker("Instructions", SETTINGS_PAGE,
                                deadline=time.monotonic() + SCROLL_TIMEOUT)
                    shot("settings-bot-new.png", "Instructions", SETTINGS_PAGE)
                    run("xdotool", "mousemove", "--window", window, "870", "400",
                        "click", "--repeat", "4", "5", env=env)
                    shot("settings-bot-new-2.png", "No saved secrets yet", SETTINGS_PAGE)
                    click_marker("Add project", rail=SETTINGS_RAIL)
                    key("Down")
                    shot("settings-bot-project-menu.png", "Add project", SETTINGS_PAGE)
                    key("Return")
                    # A new grant works in a copy and can message the project's agent.
                    shot("settings-bot-project-granted.png",
                         ("can message", "All other projects", "Every project without its own row"),
                         SETTINGS_PAGE)
                    # Its access chip opens the level, both switches, Open and Remove.
                    click_marker("can message", rail=SETTINGS_RAIL)
                    shot("settings-bot-project-access.png",
                         ("Access", "Can message its agent", "Ask first", "Open project"),
                         SETTINGS_PAGE)
                    key("Escape")
                    wait_marker("All other projects", SETTINGS_PAGE, absent=("Ask first",))
                    run("xdotool", "mousemove", "--window", window, "870", "400",
                        "click", "--repeat", "20", "4", env=env)
                    # Capture the two keyboard-only focus states on real engine controls.
                    _, top, _, bottom = locate("Engine", SETTINGS_PAGE, rail=SETTINGS_RAIL)
                    click(1100, (top + bottom) // 2)
                    click_marker("Container", rail=SETTINGS_RAIL)
                    click_marker("debian:stable", rail=SETTINGS_RAIL)
                    key("Tab")
                    shot("settings-bot-network-focus.png", "Network", SETTINGS_PAGE)
                    _, top, _, bottom = locate("Engine", SETTINGS_PAGE, rail=SETTINGS_RAIL)
                    click(1100, (top + bottom) // 2)
                    click_marker("Virtual machine", rail=SETTINGS_RAIL)
                    _, top, _, bottom = locate("CPUs", SETTINGS_PAGE, rail=SETTINGS_RAIL)
                    click(1160, (top + bottom) // 2)
                    for _ in range(3):
                        key("shift+Tab")
                    shot("settings-bot-disk-focus.png", "Disk image", SETTINGS_PAGE)
                    if not args.settings:
                        click_marker("Memory", navigation=True, rail=SETTINGS_RAIL)
                        # The discard guard sits at the foot of the page panel.
                        guard = "910x70+401+781"
                        shot("settings-bot-discard.png", ("Discard your changes?", "Keep editing"),
                             guard, psm=11)
                        click_in("Discard", guard, psm=11)
                        wait_marker("Bots", SETTINGS_HEADER)
                        click_marker("Memory", navigation=True, rail=SETTINGS_RAIL)
                        wait_marker("Memory", SETTINGS_HEADER)
                if slug == "shortcuts":
                    dialog = "480x400+480+250"
                    click_marker("Add keybinding", rail=SETTINGS_RAIL)
                    shot("settings-shortcuts-add.png", "Select a command", dialog)
                    left, top, right, bottom = locate("Select a command", dialog,
                                                       rail=SETTINGS_RAIL)
                    click((left + right) // 2, (top + bottom) // 2)
                    shot("settings-shortcuts-commands.png", ("Select a command", "Options"),
                         "480x460+480+400")
                    run("xdotool", "type", "--clearmodifiers", "--delay", "80",
                        "model", env=env)
                    shot("settings-shortcuts-commands-filtered.png", "model", "420x28+516+449")
                    key("Return")
                    shot("settings-shortcuts-command-picked.png", "Choose model", dialog)
                    key("Escape")
                    left, top, right, bottom = locate("Close", "185x761+475+122",
                                                       scroll="up", psm=11, exact=True)
                    press_at((left + right) // 2, (top + bottom) // 2)
                    # Read the modal title and the badge in separate crops.
                    shot("settings-shortcuts-built-in.png", "Default", "96x22+535+463", psm=7,
                         checks=(("Close", "89x24+495+412", 7),))
                    key("Escape")
                    click_in("Leader key", SETTINGS_PAGE, scroll="up", exact=False, psm=11)
                    shot("settings-shortcuts-leader-editor.png", "Press keys to replace")
                    left, top, right, bottom = locate("Press keys to replace", dialog,
                                                      scroll=False, psm=11)
                    press_at((left + right) // 2, (top + bottom) // 2)
                    # Use an ordinary key, not an X11 function-key mapping.
                    key("ctrl+shift+k")
                    wait_marker("Ctrl+Shift+K", "91x24+498+382", psm=7)
                    # Block locking, not the snapshot read: replacing the map
                    # itself exercises concurrent-edit feedback instead.
                    with block_preference(config / "desktop-shortcuts.lock"):
                        click_modal_primary("Save")
                        # A failed save is a toast centred near the window's bottom edge.
                        shot("settings-shortcuts-leader-rejected.png", "Couldn't save the shortcut.",
                             "700x70+370+800", psm=6)
                    click_modal_primary("Save")
                    # The keys sit at the end of the Leader key row, right of its title.
                    _, top, right, bottom = locate("Leader key", SETTINGS_PAGE, rail=SETTINGS_RAIL,
                                                   scroll="up", psm=11)
                    keys = f"{1311 - right - 20}x{bottom - top + 16}+{right + 20}+{top - 8}"
                    shot("settings-shortcuts-leader-saved.png", ("Ctrl", "Shift"), keys, psm=7)
                    bindings = json.loads((config / "desktop-shortcuts.json").read_text())
                    assert bindings["app.leader"] == [{
                        "key": "k", "control": True, "shift": True, "alt": False, "meta": False,
                    }], bindings
                    # Escape closes the settings window.
                    key("Escape")
                    if not args.settings:
                        # The preceding full flow can leave Scheduled selected.
                        click_in("Screenshot chat", "1112x40+320+0", psm=11)
                    wait_marker("Screenshot chat", "1112x40+320+0", psm=11)
                    key("ctrl+shift+k")
                    shot("settings-shortcuts-leader-menu.png", "Previous tab", "700x260+370+630")
                    key("Escape")
                    if not args.settings:
                        key("ctrl+comma")
                if slug == "browser":
                    def browser_click(marker):
                        click_in(marker, SETTINGS_PAGE, psm=11, exact=False)

                    def browser_row_end():
                        # Segments and switches end at the same row edge: Use is the last segment.
                        _, _, right, _ = locate("Use", SETTINGS_PAGE, scroll=False, psm=11)
                        return right - 2

                    def browser_click_row_end(marker):
                        x = browser_row_end()
                        _, top, _, bottom = locate(marker, SETTINGS_PAGE, scroll=False, psm=11)
                        click(x, (top + bottom) // 2)

                    def browser_wait(test, failure):
                        deadline = time.monotonic() + 10
                        while time.monotonic() < deadline:
                            roster = post("/api/browser/profiles", {})["Ok"]
                            if test(roster):
                                return roster
                            time.sleep(.15)
                        raise RuntimeError(failure)

                    def browser_id(roster, name):
                        return next(entry["id"] for entry in roster["profiles"]
                                    if entry["name"] == name)

                    shot("settings-browser-profiles.png",
                         ("Profiles", "Agents can browse", "Clear browsing data"), SETTINGS_PAGE)
                    browser_click("Add profile")
                    shot("settings-browser-add-profile.png",
                         ("Its own cookies and sign-ins", "Agents can"), SETTINGS_PAGE,
                         absent=("Default profile",))
                    type_text("Workbench")
                    # A profile added elsewhere moves the revision on, so the first add is refused.
                    roster = post("/api/browser/profiles", {})["Ok"]
                    post("/api/browser/profiles/change", {"request": {
                        "expected_revision": roster["revision"],
                        "change": {"action": "create", "name": "Travel"},
                    }})
                    browser_click("Add profile")
                    shot("settings-browser-add-rejected.png", "Couldn't add profile", SETTINGS_PAGE)
                    browser_click("Add profile")
                    shot("settings-browser-profile-added.png", ("Workbench", "Travel"), SETTINGS_PAGE,
                         absent=("Its own cookies and sign-ins",))
                    browser_click("Workbench")
                    shot("settings-browser-edit-profile.png", ("Default profile", "Agents can"),
                         SETTINGS_PAGE)
                    key("ctrl+a")
                    type_text("Studio")
                    # A valid name saves after a pause, in place.
                    browser_wait(lambda roster: any(entry["name"] == "Studio"
                                                    for entry in roster["profiles"]),
                                 "Workbench was not renamed to Studio")
                    shot("settings-browser-profile-renamed.png", ("Studio", "Saved"), SETTINGS_PAGE)
                    browser_click_row_end("Default profile")
                    roster = browser_wait(
                        lambda roster: any(entry["name"] == "Studio"
                                           and entry["id"] == roster["default_profile"]
                                           for entry in roster["profiles"]),
                        "Studio did not become the default browser profile")
                    profile_id = browser_id(roster, "Studio")
                    key("Escape")
                    shot("settings-browser-default-profile.png", ("Studio", "Default"), SETTINGS_PAGE,
                         absent=("Its own cookies and sign-ins",))
                    left, _, right, bottom = locate("Sandbox", SETTINGS_PAGE, scroll=False, psm=11)
                    click((left + right) // 2, bottom - 8)
                    picker = f"260x200+{left - 20}+{bottom + 2}"
                    shot("settings-browser-agent-picker.png", ("Studio", "Travel"), picker)
                    click_in("Studio", picker, psm=11, exact=False)
                    browser_wait(lambda roster: roster["agent_profile"] == profile_id,
                                 "Studio did not become the agent profile")
                    shot("settings-browser-agent-profile.png", "Agent profile", SETTINGS_PAGE,
                         absent=("Sandbox",))
                    # Grants are deliberately separate from choosing a profile.
                    _, top, _, bottom = locate("Studio", SETTINGS_PAGE, scroll=False, psm=11)
                    left, _, right, _ = locate("Use", SETTINGS_PAGE, scroll=False, psm=11)
                    click((left + right) // 2, (top + bottom) // 2)
                    browser_wait(lambda roster: any(entry["id"] == profile_id
                                                    and entry["agent_grant"] == "full"
                                                    for entry in roster["profiles"]),
                                 "Studio's full agent access was not saved")
                    shot("settings-browser-agent-access.png", ("Studio", "Use"), SETTINGS_PAGE)
                    browser_click("Clear browsing data")
                    shot("settings-browser-clear-data.png", "Clear browsing data?", SETTINGS_PAGE)
                    click_modal_primary("Clear")
                    shot("settings-browser-cleared.png", "Cleared", SETTINGS_PAGE,
                         absent=("Clear browsing data?",))
                    browser_click("Studio")
                    # The menu sits at the end of the hero, level with the name and its line.
                    x = browser_row_end()
                    _, top, _, _ = locate("Its own cookies and sign-ins", SETTINGS_PAGE,
                                          scroll=False, psm=11)
                    click(x, top - 4)
                    browser_click("Delete profile")
                    shot("settings-browser-delete-profile.png", "Delete Studio", SETTINGS_PAGE)
                    click_modal_primary("Delete")
                    shot("settings-browser-profile-deleted.png", ("Travel", "Sandbox"), SETTINGS_PAGE,
                         absent=("Studio",))
                    profiles = post("/api/browser/profiles", {})["Ok"]["profiles"]
                    assert all(profile["id"] != profile_id for profile in profiles), profiles
                if slug == "secrets":
                    def secrets_click(marker):
                        click_in(marker, SETTINGS_PAGE, psm=11, exact=False)

                    def secrets_wait(test, failure):
                        deadline = time.monotonic() + 10
                        while time.monotonic() < deadline:
                            items = post("/api/settings/secrets/list",
                                         {"project_id": None, "after": None})["Ok"]["items"]
                            if test(items):
                                return items
                            time.sleep(.15)
                        raise RuntimeError(failure)

                    def secrets_named(items, name):
                        return next((item for item in items
                                     if item["definition"]["name"] == name), None)

                    shot("settings-secrets-empty.png", ("No secrets yet", "Add secret"),
                         SETTINGS_PAGE)
                    secrets_click("Add secret")
                    # From the top (or an empty page) New makes a secret or a namespace.
                    shot("settings-secrets-new.png",
                         ("Namespace", "Account login", "SSH key", "Belongs to"), SETTINGS_PAGE)
                    click_modal_primary("Add")
                    shot("settings-secrets-new-problem.png", "Give it a name.", SETTINGS_PAGE)
                    type_text("GITHUB_TOKEN")
                    secrets_click("Paste the token")
                    type_text("ghp_capture_example")
                    click_modal_primary("Add")
                    items = secrets_wait(lambda items: secrets_named(items, "GITHUB_TOKEN"),
                                         "GITHUB_TOKEN was not added")
                    token = secrets_named(items, "GITHUB_TOKEN")
                    # Tokens reach shell commands under their own name.
                    assert {"kind": "tool_environment", "id": "command_run",
                            "slot": "ENVIRONMENT"} in token["definition"]["consumers"], token
                    shot("settings-secrets-added.png", ("Yours", "GITHUB_TOKEN", "Add secret"),
                         SETTINGS_PAGE, absent=("New secret",))
                    secrets_click("GITHUB_TOKEN")
                    shot("settings-secrets-detail.png",
                         ("GITHUB_TOKEN", "Belongs to", "Expires", "Type a new one to replace it"),
                         SETTINGS_PAGE)
                    key("Escape")
                    secrets_click("Add secret")
                    secrets_click("Account login")
                    shot("settings-secrets-new-account.png", ("Login", "Password", "Note"),
                         SETTINGS_PAGE)
                    secrets_click("e.g. Shop login")
                    type_text("Shop login")
                    secrets_click("name@example.com")
                    type_text("me@example.com")
                    key("Tab")
                    type_text("capture-example-password")
                    click_modal_primary("Add")
                    items = secrets_wait(lambda items: secrets_named(items, "Shop login"),
                                         "Shop login was not added")
                    account = secrets_named(items, "Shop login")["definition"]
                    assert account["metadata"] == {"kind": "account", "username": "me@example.com",
                                                   "note": ""}, account
                    assert account["consumers"] == [], account
                    shot("settings-secrets-account.png", ("Shop login", "me@example.com"),
                         SETTINGS_PAGE, absent=("New secret",))

            except (RuntimeError, subprocess.CalledProcessError):
                if app.poll() is None or slug == "shortcuts":
                    raise
                skipped.append(slug)
                print(f"COULD NOT CAPTURE settings-{slug}: app crashed\n"
                      + (state / "app.log").read_text(errors="replace")[-1500:], flush=True)
        if skipped:
            raise RuntimeError("Missing Settings captures: " + ", ".join(skipped))
    except CaptureInterrupted:
        raise
    except Exception:
        for name in ("daemon.log", "xvfb.log", "app.log"):
            path = state / name
            if path.exists():
                print(f"--- {name} ---\n{path.read_text(errors='replace')[-6000:]}", flush=True)
        raise
    finally:
        original = sys.exc_info()[1]
        if args.surface_selection and (state / "app.log").is_file():
            traces = [line for line in (state / "app.log").read_text(errors="replace").splitlines()
                      if line.startswith("browser-frame:")]
            print(f"--- native browser frames ({len(traces)} events) ---", flush=True)
            for line in traces[-240:]:
                print(line, flush=True)
        errors = []

        def cleanup(label, action, *arguments):
            try:
                action(*arguments)
            except Exception as error:
                error.add_note(f"Could not clean up {label}")
                errors.append(error)

        for peer in reversed(providers):
            cleanup("loopback provider", stop_provider, peer)
        for process in reversed(processes):
            cleanup(f"process group {process.pid}", stop, process)
        if xvfb is not None and xvfb.stdout is not None:
            cleanup("display pipe", xvfb.stdout.close)
        if errors:
            if original is None:
                raise ExceptionGroup("Capture cleanup failed", errors)
            for error in errors:
                original.add_note(f"{error.__notes__[-1]}: {error!r}")


def main():
    root = Path(__file__).resolve().parents[1]
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, default=root / "target/gpui-screens",
                        help="Gallery root; each theme and recipe has its own subdirectory")
    parser.add_argument("--no-build", action="store_true", help="Reuse this workspace's built app and daemon package")
    parser.add_argument("--settings", nargs="+", choices=[slug for slug, _ in SETTINGS],
                        help="Limit Settings captures to these pages and their secondary links")
    recipes = parser.add_mutually_exclusive_group()
    recipe_flags = []

    def recipe_flag(flag, help):
        recipe_flags.append(recipes.add_argument(flag, action="store_true", help=help).dest)

    recipe_flag("--preference-failures",
                "Capture rejected writes in disposable desktop settings")
    recipe_flag("--settings-failures",
                "Take screenshots of rejected changes in Providers and Models")
    recipe_flag("--settings-avatars",
                "Capture machine tabs and saved agent and bot avatars")
    recipe_flag("--desk2-failures",
                "Capture local rejection feedback in the selected Settings pages")
    recipe_flag("--startup-only",
                "Capture quiet startup and recovery with a disposable read failure")
    recipe_flag("--shell-only",
                "Capture desktop shell surfaces without Settings")
    recipe_flag("--pickers-only",
                "Capture agent, model and effort shortcuts")
    recipe_flag("--picker-notices",
                "Capture model and project picker notices with disposable state")
    recipe_flag("--parity-panels",
                "Capture the Terminal, Browser and live Subagents panels")
    recipe_flag("--subagent-bar",
                "Capture the open switcher and composer switching with live workers")
    recipe_flag("--worker-rows",
                "Capture Running, Done and Stopped workers together")
    recipe_flag("--mock-parity",
                "Capture one picture per mock screen, named like the mock's files")
    recipe_flag("--composer-dialogs",
                "Capture Saved files (right-click on +)")
    recipe_flag("--editor-terminal-failures",
                "Capture editor and terminal action failures")
    recipe_flag("--quote-selection",
                "Capture the answer selection, quote chip and shortcut")
    recipe_flag("--surface-selection",
                "Capture selections from the terminal and editor before and after sending")
    recipe_flag("--composer-mentions",
                "Capture file and agent mentions in the composer")
    recipe_flag("--composer-paste",
                "Capture the paste chip, peek actions, recall and sent pills")
    recipe_flag("--composer-recall",
                "Capture older prompts recalled in the composer")
    recipe_flag("--questions",
                "Capture answer-by-number, Other, and Dismiss with the owned loopback provider")
    recipe_flag("--active-run",
                "Capture and use Stop with the owned loopback provider")
    recipe_flag("--motion-only",
                "Exercise shell press, sidebar tabs, chat tabs and palette without opening panels")
    recipe_flag("--dashboard-only",
                "Capture the open Dashboard and its tab strip")
    recipe_flag("--sidebar-only",
                "Capture the sidebar's views, the opened project and the machine menu")
    recipe_flag("--focus-only",
                "Capture chat, empty panel and Terminal only")
    recipe_flag("--browser-scroll",
                "Record the Browser panel frame by frame while the wheel scrolls a striped page")
    parser.add_argument("--skip-terminal", action="store_true",
                        help="Skip terminal shots on hosts without a systemd user bus")
    parser.add_argument("--check-terminal", action="store_true",
                        help="Fail unless typing pwd renders the disposable project directory")
    parser.add_argument("--app", type=Path, default=root / "target/debug/kanto-desktop-native")
    parser.add_argument("--daemon", type=Path, help="Use an existing production kanto-daemon package")
    parser.add_argument("--vulkan-icd", type=Path,
                        default=os.environ.get("KANTO_CAPTURE_VULKAN_ICD"))
    recipe_flag("--transcript",
                "Capture recorded tool calls, thinking and a script in each view")
    recipe_flag("--activity-only",
                "Capture folded, open and live run activity")
    recipe_flag("--run-notices",
                "Capture retry and usage limits with the owned loopback provider")
    recipe_flag("--new-divider",
                "Capture a chat opened with unseen messages")
    parser.add_argument("--theme", choices=("dark", "light"), default="dark")
    parser.add_argument("--settle-seconds", type=float, default=2)
    parser.add_argument("--tesseract", type=Path, default=shutil.which("tesseract"),
                        help="OCR executable for visible screen readiness markers")
    args = parser.parse_args()
    recipe = next((flag.replace("_", "-") for flag in recipe_flags if getattr(args, flag)), None)
    if recipe in SETTINGS_RECIPES:
        allowed = SETTINGS_RECIPES[recipe]
        if args.settings is not None and set(args.settings) - allowed:
            parser.error(f"--{recipe} supports these Settings pages: {', '.join(sorted(allowed))}")
        if args.settings is None:
            if recipe in ("settings-avatars", "desk2-failures"):
                parser.error(f"--{recipe} requires --settings")
            args.settings = allowed
    elif args.settings is not None:
        if recipe is not None:
            parser.error(f"--settings cannot be combined with --{recipe}")
        recipe = "settings"
    if args.skip_terminal and (args.check_terminal or args.focus_only):
        parser.error("--skip-terminal cannot be combined with --check-terminal or --focus-only")
    if args.check_terminal and recipe not in (None, "focus-only", "shell-only"):
        parser.error("--check-terminal is only supported with full, --shell-only or --focus-only")
    if args.focus_only:
        args.check_terminal = True
    if not args.vulkan_icd or not args.vulkan_icd.is_file():
        parser.error("Set --vulkan-icd or use the Linux devShell's lavapipe ICD")
    if not 1 <= args.settle_seconds <= 30:
        parser.error("--settle-seconds must be between 1 and 30")
    args.output = args.output.resolve()
    recipe = recipe or "full"
    if args.settings:
        recipe += "-" + "+".join(slug for slug, _ in SETTINGS if slug in args.settings)
    if args.check_terminal:
        recipe += "-terminal-checked"
    elif args.skip_terminal and recipe in (
        "full", "shell-only", "editor-terminal-failures", "parity-panels", "surface-selection",
    ):
        recipe += "-without-terminal"
    args.output = args.output / args.theme / recipe
    args.output.mkdir(parents=True, exist_ok=True)

    import fcntl

    gallery = os.open(args.output, os.O_RDONLY | os.O_DIRECTORY)
    try:
        fcntl.flock(gallery, fcntl.LOCK_EX)
        capture_recipe(args, root)
    finally:
        os.close(gallery)


def capture_recipe(args, root):
    for image in args.output.glob("*.png"):
        image.unlink()
    if args.tesseract is None:
        # Keep the normal capture command self-contained without changing devShells.
        tools = run("nix", "build", "--impure", "--no-link", "--print-out-paths", "--expr",
                    'let flake = builtins.getFlake (toString ./.); '
                    'pkgs = import flake.inputs.nixpkgs { system = "x86_64-linux"; }; '
                    'in pkgs.tesseract', cwd=root)
        args.tesseract = Path(tools) / "bin/tesseract"
    args.tesseract = Path(args.tesseract).resolve(strict=True)
    if not args.no_build:
        build_env = os.environ.copy()
        if args.settings_failures or args.desk2_failures:
            build_env["KANTO_BUILD_SETTINGS_FAILURE_CAPTURE"] = "1"
        subprocess.run(["cargo", "build", "--locked", "-p", "kanto-desktop-native"],
                       cwd=root, env=build_env, check=True, timeout=2400)
        if args.daemon is None:
            package = subprocess.run(["bash", "scripts/package-daemon.sh", "--local"], cwd=root,
                                     check=True, stdout=subprocess.PIPE, text=True, timeout=1800)
            directory = Path(package.stdout.strip())
            link = root / "target/gpui-daemon"
            if link.is_symlink():
                link.unlink()
            link.symlink_to(directory, target_is_directory=True)
    args.app = args.app.resolve(strict=True)
    args.daemon = (args.daemon or root / "target/gpui-daemon/kanto-daemon").resolve(strict=True)
    # Keep socket paths short and private, independently of the builder workspace path.
    signal.signal(signal.SIGTERM, interrupt_capture)
    signal.signal(signal.SIGINT, interrupt_capture)
    with tempfile.TemporaryDirectory(prefix="kanto-gpui-") as directory:
        try:
            capture(args, Path(directory))
        except CaptureInterrupted as error:
            raise SystemExit("\n".join([str(error), *getattr(error, "__notes__", ())])) from None
        finally:
            count = sum(image.name != "unmatched.png" for image in args.output.glob("*.png"))
            print(f"Captured {count} PNGs in {args.output}", flush=True)


if __name__ == "__main__":
    main()
