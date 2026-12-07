"""Goal acceptance on the private startup harness's authenticated real browser."""
from contextlib import closing, contextmanager
import json
import sqlite3
import time

from tests.native_app_fixture import LoopbackReasoningProvider


@contextmanager
def reject_goal_updates(database):
    with closing(sqlite3.connect(database)) as db, db:
        db.execute("create trigger fixture_goal_failure before update on chat_goals begin select raise(abort,'owned fixture denied'); end")
    try:
        yield
    finally:
        with closing(sqlite3.connect(database)) as db, db:
            db.execute("drop trigger fixture_goal_failure")


def exercise(run, evaluate, wait, click, bidi, request, origin, out):
    fixture = LoopbackReasoningProvider(name="Owned goal planning fixture").start()
    try:
        def ok(path, body):
            reply = request(path, body)
            assert reply["status"] == 200, reply
            return json.loads(reply["text"])

        ok("/api/provider/accounts/connect", {"request": {
            "operation_id": "goal-fixture-connect", "expected_revision": None,
            "id": "", "provider_id": "custom", "label": fixture.name,
            "credential": fixture.credential(),
        }})
        config = ok("/api/app/configuration/load", {})
        config["default_runtime"] = {
            "agent_id": next(agent["id"] for agent in config["agents"] if agent["is_main_agent"]),
            "provider_id": "custom", "model_id": fixture.model_id, "thinking_variant": "Default",
        }
        ok("/api/app/configuration/save", {"configuration": config})
        exercise_goals(run, evaluate, wait, click, bidi, ok, origin, out, fixture)
    finally:
        fixture.stop()


def exercise_goals(run, evaluate, wait, click, bidi, ok, origin, out, fixture):
    pending_button = 'button[aria-label="Wait for goal command"]:disabled'
    save_route = "/api/conversations/goal/save"
    save_failure = "Couldn't save the goal."
    paths = list((out / "data").rglob("*.sqlite3"))
    assert len(paths) == 1, paths
    database = paths[0].resolve()
    assert database.is_relative_to(out.resolve())

    def submit(text):
        run("fill", "textarea", text)
        wait("()=>!!document.querySelector('button[aria-label=\"Apply goal command\"]:not(:disabled)')")
        run("press", "Enter")

    goal_strip = '[aria-label="Chat goal"]'
    goal_text = json.dumps(goal_strip + " button span.truncate")
    empty_composer = "document.querySelector('textarea')?.value === ''"

    def visible(value):
        wait("()=>Array.from(document.querySelectorAll('[aria-label=\"Chat goal\"] button[aria-expanded] span')).some(e=>e.textContent===" + json.dumps(value) + ")")

    def reload_app():
        run("open", origin, "--observe", "network,console,errors")
        wait("()=>!!document.querySelector('textarea')&&!!document.querySelector('#kanto-appearance-policy')&&!document.querySelector('#kanto-appearance-policy').textContent.includes('prefers-color-scheme')")

    def load_chat(chat):
        run("click", "#sidebar-tab-Chats")
        run("click", f'#sidebar-Chats button[data-chat-id="{chat}"]')
        wait("()=>!!document.querySelector('textarea')")

    def saved(chat):
        return ok("/api/conversations/goal", {"chat_id": chat})

    def records():
        return run("network", "list", "--filter-url", save_route, "--limit", "512")["records"]

    def await_record(predicate):
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            for record in records():
                if predicate(record):
                    return record
            time.sleep(.1)
        raise AssertionError("real goal save did not reach the expected network state")

    save_path = "/api/conversations/goal/save"

    def hold_save():
        return bidi("network.addIntercept", {"phases": ["beforeRequestSent"], "urlPatterns": [{"type": "string", "pattern": origin + save_route}]})["intercept"]

    def blocked():
        return await_record(lambda r: r["isBlocked"])["request"]

    def release(intercept, request_id):
        bidi("network.removeIntercept", {"intercept": intercept})
        bidi("network.continueRequest", {"request": request_id})

    def expect_status(status, prior=(), request_id=None):
        await_record(lambda r: r["request"] not in prior
                     and (request_id is None or r["request"] == request_id)
                     and r.get("response", {}).get("status") == status)

    def expect_save_failure():
        wait("()=>document.querySelector('[aria-label=\"Chat goal\"] [role=alert]')?.textContent===" + json.dumps(save_failure))

    def runs():
        with closing(sqlite3.connect(f"{database.as_uri()}?mode=ro", uri=True)) as db:
            return db.execute("select id,chat_id,json_extract(request_json,'$.mode'),lifecycle_status from agent_runs order by rowid").fetchall()

    def planned(chat, count):
        deadline = time.monotonic() + 20
        while True:
            rows = runs()
            assert len(rows) <= count, rows
            assert all(owner == chat and mode == "plan" for _, owner, mode, _ in rows), rows
            if len(rows) == count and all(row[3] == "completed" for row in rows):
                break
            assert time.monotonic() < deadline, rows
            time.sleep(.1)
        assert len(fixture.requests) == count, fixture.requests
        wait("()=>!document.querySelector('button[aria-label=\"Stop generating\"]')")

    reload_app()
    submit("/goal First durable goal — 界")
    visible("First durable goal — 界")
    click("Expand goal")
    run("screenshot", str(out / "goal-created.png"))
    with closing(sqlite3.connect(database)) as db:
        chat, revision, value = db.execute("select chat_id,revision,value from chat_goals").fetchone()
        assert revision == 1 and value == "First durable goal — 界"
    planned(chat, 1)
    submit("/goal Second durable goal")
    visible("Second durable goal")
    assert saved(chat)["revision"] == 2
    planned(chat, 2)
    reload_app()
    load_chat(chat)
    visible("Second durable goal")
    submit("/goal")
    wait("()=>document.querySelector('textarea')?.value===''")
    visible("Second durable goal")
    planned(chat, 2)

    # The browser still holds revision 2 when this second request advances it.
    winner = ok(save_route, {"chat_id": chat, "expected_revision": 2, "value": "Other client goal"})
    prior = {record["request"] for record in records()}
    submit("/goal Conflicting goal")
    expect_save_failure()
    expect_status(409, prior)
    visible("Other client goal")
    assert saved(chat) == winner
    planned(chat, 2)

    # Refuse the write in the owned database, not in a mocked browser fetch.
    with reject_goal_updates(database):
        prior = {record["request"] for record in records()}
        submit("/goal Rejected write")
        expect_save_failure()
        expect_status(503, prior)
        visible("Other client goal")
        assert saved(chat) == winner
        planned(chat, 2)

    # New chat is blocked during the save. The goal-session tests cover stale
    # replies when the view context does change.
    intercept = hold_save()
    submit("/goal Layout survived")
    pending = blocked()
    run("click", "#desktop-sidebar button.new-chat")
    visible("Other client goal")
    assert evaluate("!!document.querySelector(" + json.dumps(pending_button) + ")")
    assert saved(chat) == winner

    # Keep the save blocked until the compact composer has taken over.
    run("set", "viewport", "600", "800")
    compact_pending = '.responsive-web-shell[data-phone="true"] ' + pending_button
    wait("()=>!!document.querySelector(" + json.dumps(compact_pending) + ")")
    assert len(runs()) == len(fixture.requests) == 2
    release(intercept, pending)
    expect_status(200, request_id=pending)
    visible("Layout survived")
    settled = saved(chat)
    assert settled["value"] == "Layout survived" and settled["revision"] == winner["revision"] + 1
    click("Expand goal")
    run("screenshot", str(out / "goal-compact.png"))
    planned(chat, 3)
    run("set", "viewport", "1200", "800")
    wait("()=>!!document.querySelector('#desktop-sidebar')")
    submit("/goal --clear")
    empty = "()=>!document.querySelector('[aria-label=\"Chat goal\"]')&&document.querySelector('textarea')?.value===''"
    wait(empty)
    cleared = saved(chat)
    assert cleared["value"] is None and cleared["revision"] == settled["revision"] + 1
    planned(chat, 3)
    run("screenshot", str(out / "goal-cleared.png"))
    reload_app()
    load_chat(chat)
    submit("/goal")
    wait(empty)
    assert saved(chat) == cleared
    planned(chat, 3)
    run("screenshot", str(out / "goal-reloaded.png"))
    click("New chat")
    print("PASS: goal persistence, conflict, write failure, pending navigation guard, compact transition and exactly three plans from successful Set commands.")
