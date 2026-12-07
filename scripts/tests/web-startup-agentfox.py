#!/usr/bin/env python3
"""Production SSR/auth acceptance, called only by the private startup harness."""
from contextlib import suppress
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import time
from urllib.parse import urlsplit

origin, directory, port = sys.argv[1:]
out = Path(directory)
assert out.name.startswith("kanto-web-startup-") and Path(os.environ["HOME"]).parent == out
assert 0 < int(port) < 65536
command = ["agentfox", "--host", "127.0.0.1", "--port", port, "--session", out.name, "--json"]
ASSET_MIME = {
    ".js": "javascript",
    ".wasm": "application/wasm",
    ".css": "text/css",
    ".woff2": "font/woff2",
}
env = os.environ.copy()
for key in ("LD_LIBRARY_PATH", "DBUS_SESSION_BUS_ADDRESS"):
    env.pop(key, None)
opening_attempted = False
passed = False
# Release DX hashes the module into /assets; debug serves it under /wasm.
module_path = "/wasm/kanto-web_bg.wasm"
if os.environ.get("KANTO_TEST_MANAGED") == "1":
    manifest = json.loads((Path(os.environ["DIOXUS_PUBLIC_PATH"]).parent / "bundle.json").read_text())
    modules = [name for name in manifest["files"] if name.endswith(".wasm")]
    assert len(modules) == 1, modules
    module_path = "/" + modules[0]


def stop(_signal, _frame):
    raise SystemExit(128 + _signal)


signal.signal(signal.SIGTERM, stop)


def run(*arguments, timeout=45):
    result = subprocess.run([*command, *arguments], env=env, capture_output=True, text=True, timeout=timeout)
    with (out / "agentfox-actions.jsonl").open("a") as log:
        log.write(json.dumps({"args": arguments, "exit": result.returncode,
                              "stdout": result.stdout, "stderr": result.stderr, "time": time.time()}) + "\n")
    result.check_returncode()
    value = json.loads(result.stdout)
    assert value.get("success"), value
    return value


def evaluate(expression):
    return run("eval", expression)["value"]


def wait(expression):
    run("wait", "--fn", expression, "--timeout", "15000")


def click(name):
    run("find", "button", name, "click")


def bidi(method, params):
    return run("command", "raw-bidi", json.dumps({"method": method, "params": params}))["result"]


def hold_module(url):
    # Real transport delay via the owned browser's BiDi interface. No app hooks.
    bidi("network.setCacheBehavior", {"cacheBehavior": "bypass"})
    intercept = bidi("network.addIntercept", {"phases": ["beforeRequestSent"], "urlPatterns": [{"type": "string", "pattern": origin + module_path}]})["intercept"]
    context = bidi("browsingContext.getTree", {})["contexts"][0]["context"]
    bidi("browsingContext.navigate", {"context": context, "url": url, "wait": "none"})
    return intercept


def release_module(intercept):
    blocked = [record["request"] for record in run("network", "list", "--filter-url", module_path, "--limit", "512")["records"] if record["isBlocked"]]
    assert blocked, "the real module must have been intercepted"
    bidi("network.removeIntercept", {"intercept": intercept})
    for request_id in blocked:
        bidi("network.continueRequest", {"request": request_id})
    wait("()=>{const p=document.getElementById('kanto-appearance-policy');return p&&!p.textContent.includes('prefers-color-scheme')}")


def request(path, body, headers=None):
    headers = {"Content-Type": "application/json", **(headers or {})}
    return evaluate("(async()=>{const r=await fetch(" + json.dumps(path) + ",{method:'POST',headers:" + json.dumps(headers) + ",body:JSON.stringify(" + json.dumps(body) + ")});return {status:r.status,text:await r.text()};})()")


def session_headers():
    # Cookie requests to private routes must also carry the signed-in session's
    # runtime, principal and session identity; the daemon answers 428 without it.
    binding = json.loads(request("/api/auth/status", {})["text"])["binding"]
    return {"x-kanto-runtime": binding["runtime_id"], "x-kanto-principal": binding["principal_id"],
            "x-kanto-session": binding["session_id"]}


try:

    opening_attempted = True
    run("--headless", "open", "about:blank", "--observe", "network,console,errors")
    run("set", "viewport", "1200", "800")
    intercept = hold_module(origin)
    run("wait", "input", "--timeout", "15000")
    token = (out / "data/initialization-token").read_text().strip()
    run("fill", "input", token)
    release_module(intercept)
    assert evaluate("document.querySelector('input').value") == token
    click("Continue")
    wait("()=>document.body.textContent.includes('Create your account')")
    run("screenshot", str(out / "setup-hydrated.png"))
    click("Back")
    run("fill", "input", "incorrect fixture code")
    click("Continue")
    password = "disposable AgentFox fixture password"
    run("fill", "input[autocomplete=username]", "fixture")
    run("fill", "label:has(> small) input[autocomplete=new-password]", password)
    run("fill", "label:nth-of-type(3) input[autocomplete=new-password]", password)
    click("Create account")
    wait("()=>document.querySelector('[role=alert]')?.textContent.includes(\"That setup code didn’t work.\")")
    assert evaluate("document.querySelector('input').value") == "incorrect fixture code"
    run("fill", "input", token)
    click("Continue")
    assert evaluate("Array.from(document.querySelectorAll('input')).map(e=>e.value)") == ["fixture", password, password]
    click("Create account")
    # Signed in, setup opens over the app; skipping it is recorded on the machine.
    wait("()=>document.body.textContent.includes('Welcome to Kanto')")
    click("Skip setup")
    wait("()=>!!document.querySelector('.composer-stage textarea')")
    for _ in range(100):
        setup = request("/api/setup/status", {}, session_headers())
        if setup["status"] == 200 and json.loads(setup["text"]).get("outcome") == "skipped":
            break
        time.sleep(0.1)
    else:
        raise AssertionError("Skip setup was not recorded")
    status = request("/api/auth/status", {})
    assert status["status"] == 200
    identity = json.loads(status["text"])
    assert identity["authenticated"] and identity["username"] == "fixture" and identity["binding"]
    assert request("/api/auth/logout", {}, session_headers())["status"] == 200
    intercept = hold_module(origin + "/enter")
    run("wait", "input[autocomplete=current-password]", "--timeout", "15000")
    run("fill", "input[autocomplete=username]", "fixture")
    run("fill", "input[autocomplete=current-password]", "wrong fixture password")
    assert evaluate("document.querySelector('button[type=submit]').disabled")
    run("screenshot", str(out / "before-hydration.png"))
    release_module(intercept)
    state = evaluate("({values:Array.from(document.querySelectorAll('input')).map(e=>e.value),disabled:document.querySelector('button[type=submit]').disabled})")
    (out / "early-input.json").write_text(json.dumps(state, indent=2))
    assert state["values"] == ["fixture", "wrong fixture password"] and not state["disabled"], "visible pre-hydration input must be reconciled into the working form"
    wait("()=>!document.querySelector('button[type=submit]').disabled")
    run("screenshot", str(out / "login-enabled.png"))
    click("Sign in")
    wait("()=>document.querySelector('[role=alert]')?.textContent.includes('Username or password is incorrect')")
    # AgentFox fill requires nonempty text; clear via real keyboard input.
    run("fill", "input[autocomplete=current-password]", "x")
    run("press", "Backspace")
    assert evaluate("document.querySelector('button[type=submit]').disabled")
    run("fill", "input[autocomplete=current-password]", password)
    click("Sign in")
    run("wait", "textarea", "--timeout", "30000")
    run("screenshot", str(out / "authenticated.png"))
    if os.environ.get("KANTO_TEST_GOALS") == "1":
        sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
        from tests.web_goals_agentfox import exercise
        exercise(run, evaluate, wait, click, bidi,
                 lambda path, body: request(path, body, session_headers()), origin, out)
    # Exercise the actual saved composer preference, including a new/empty chat.
    # This used to put a supposedly bottom-docked composer at the very top.
    for bottom in (True, False):
        run("fill", "textarea", "Draft")
        click("Settings")
        click("Chat")
        run("click", '[role="switch"][aria-label="Composer at the bottom"]')
        expected = json.dumps(bottom)
        wait("()=>JSON.parse(localStorage.getItem('kanto.appearance')||'{}').composerBottom===" + expected)
        click("Close settings")
        assert evaluate("document.querySelector('textarea').value") == "Draft"
        for width, height in ((1853, 963), (1200, 800)):
            run("set", "viewport", str(width), str(height))
            wait("()=>document.querySelector('.composer-stage')!==null&&window.innerWidth===" + str(width))
            geometry = evaluate("(()=>{const e=document.querySelector('.composer-stage');return {stage:e.getBoundingClientRect().toJSON(),parent:e.parentElement.getBoundingClientRect().toJSON(),bottom:e.classList.contains('composer-stage-bottom')};})()")
            name = f"composer-{'bottom' if bottom else 'center'}-{width}"
            (out / (name + '.json')).write_text(json.dumps(geometry, indent=2))
            run("screenshot", str(out / (name + '.png')))
            assert geometry["bottom"] == bottom
            stage, parent = geometry["stage"], geometry["parent"]
            if bottom:
                assert abs(parent["bottom"] - stage["bottom"] - 22) < 1, "bottom preference must dock the empty-chat composer, not place it at the top"
            else:
                assert abs((stage["top"] + stage["bottom"]) - (parent["top"] + parent["bottom"])) < 2, "the empty-chat composer must remain centered"
            assert stage["top"] >= parent["top"] and stage["bottom"] <= parent["bottom"]
        # Delay real Wasm again: first-paint geometry must be correct even when
        # the browser runtime has not started and cannot measure this window.
        run("set", "viewport", "1853", "963")
        intercept = hold_module(origin)
        run("wait", ".composer-stage", "--timeout", "15000")
        wait("()=>getComputedStyle(document.querySelector('.kanto-main-pane')).display==='flex'")
        measure = """(()=>{
          const rect=s=>document.querySelector(s).getBoundingClientRect().toJSON();
          return {height:innerHeight,shell:rect('.responsive-web-shell'),main:rect('.kanto-main-pane'),
                  sidebar:rect('#desktop-sidebar'),composer:rect('.composer-stage')};
        })()"""
        before = evaluate(measure)
        name = f"first-paint-{'bottom' if bottom else 'center'}"
        (out / (name + '.json')).write_text(json.dumps(before, indent=2))
        run("screenshot", str(out / (name + '.png')))
        assert abs(before["shell"]["height"] - before["height"]) < 1, "SSR must fill the real viewport, not publish a guessed 800px height"
        assert abs(before["sidebar"]["bottom"] - before["shell"]["bottom"]) < 1
        # Wide chrome has a title row, and the main pane has a bottom inset.
        assert abs(before["main"]["top"] - before["sidebar"]["top"]) < 1
        assert abs(before["sidebar"]["bottom"] - before["main"]["bottom"] - 8) < 1
        release_module(intercept)
        after = evaluate(measure)
        (out / (name + '-hydrated.json')).write_text(json.dumps(after, indent=2))
        for element in ("shell", "main", "sidebar", "composer"):
            for dimension in ("top", "left", "width", "height"):
                assert abs(before[element][dimension] - after[element][dimension]) < 1, (element, dimension, before, after)
    # A fresh document must accept the issued session, not just a local flag.
    run("open", origin, "--observe", "network,console,errors")
    run("wait", "textarea", "--timeout", "30000")
    # A textarea can be SSR-only. Wait for the real Rust root before logout;
    # navigating away mid-Wasm streaming otherwise rejects the generated loader
    # with AbortError rather than exercising a hydrated session's logout.
    wait("()=>{const p=document.getElementById('kanto-appearance-policy');return p&&!p.textContent.includes('prefers-color-scheme')}")
    assert not evaluate("document.body.textContent.includes('Enter your credentials to sign in')")
    assert request("/api/auth/logout", {}, session_headers())["status"] == 200
    run("open", origin + "/enter", "--observe", "network,console,errors")
    run("wait", "input[autocomplete=current-password]", "--timeout", "15000")
    wait("()=>{const p=document.getElementById('kanto-appearance-policy');return p&&!p.textContent.includes('prefers-color-scheme')}")
    errors = run("errors", "list", "--include-sensitive")
    assert errors["continuation"] is None
    ws = origin.replace("http://", "ws://") + "/_dioxus?build_id=0"
    allowed = set() if os.environ.get("KANTO_TEST_MANAGED") == "1" else {
        f"Firefox can’t establish a connection to the server at {ws}.",
        f"The connection to {ws} was interrupted while the page was loading."}
    assert all(entry.get("text") in allowed for entry in errors["entries"]), errors
    network = run("network", "list", "--limit", "512", "--include-sensitive")
    assert network["continuation"] is None
    assets = [record for record in network["records"] if any(record["requestData"]["url"].startswith(origin + prefix) for prefix in ("/wasm/", "/assets/"))]
    assert any(record["requestData"]["url"].endswith(".wasm") for record in assets)
    assert any(record["requestData"]["url"].endswith(".css") for record in assets)
    for record in assets:
        url = record["requestData"]["url"]
        response = record.get("response", {})
        if record.get("errorText") == "NS_BINDING_ABORTED" and record["requestData"]["destination"] == "image" and not response:
            # Our reload can cancel the previous document's favicon. Require
            # that exact image to finish successfully in a later navigation;
            # never exempt a blocked loader, stylesheet, or HTTP failure.
            assert any(other["requestData"]["url"] == url
                       and other["routing"]["navigationEpoch"] > record["routing"]["navigationEpoch"]
                       and other.get("response", {}).get("status") == 200
                       and other["response"]["mimeType"].startswith("image/") for other in assets), record
            continue
        assert response.get("status") == 200, record
        mime = ASSET_MIME.get(Path(urlsplit(url).path).suffix, "image/")
        assert mime in response["mimeType"], record
        assert "/appearance" not in url, url
    for path in ("/assets/missing.js", "/wasm/missing.wasm"):
        assert evaluate("(async()=>{const r=await fetch(" + json.dumps(path) + ");return r.status;})()") == 404
    passed = True
    print("PASS: production Firefox assets/SSR/hydration, preserved early input, real login/reload/logout, saved composer positions and stable pre-Wasm/post-hydration viewport geometry.")
finally:
    signal.signal(signal.SIGTERM, signal.SIG_IGN)
    if opening_attempted:
        deadline = time.monotonic() + 20  # The parent allows 25 seconds for cleanup.
        for args in [("screenshot", str(out / ("final.png" if passed else "failure.png"))),
                     ("errors", "list", "--include-sensitive"),
                     ("network", "list", "--limit", "512", "--include-sensitive"), ("close",)]:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                break
            try:
                value = run(*args, timeout=min(5, remaining))
                if args[0] in ("errors", "network"):
                    (out / ("agentfox-" + args[0] + ".json")).write_text(json.dumps(value, indent=2))
            except Exception as error:
                with suppress(OSError):
                    with (out / "agentfox-cleanup-errors.txt").open("a") as log:
                        log.write(str(error) + "\n")
