# Disposable protocol fixture only; Rust tests launch this in an owned temp root.
import json
import os
import signal
import subprocess
import sys

text = ""
version = 0
uri = ""
language = ""
encoding = next((arg.split("=", 1)[1] for arg in sys.argv if arg.startswith("--encoding=")), "utf-16")
child = subprocess.Popen([sys.executable, "-c", "import signal; signal.pause()"])
receipt = f"processes-{os.getpid()}.json"
with open(f"{receipt}.tmp", "w", encoding="utf-8") as file:
    json.dump([os.getpid(), child.pid], file)
# Publish the complete observation before accepting any protocol requests.
os.replace(f"{receipt}.tmp", receipt)


def read_message():
    length = None
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        if line == b"\r\n":
            break
        key, value = line.decode().split(":", 1)
        if key.lower() == "content-length":
            length = int(value.strip())
    return json.loads(sys.stdin.buffer.read(length))


def write_message(value):
    body = json.dumps(value).encode()
    sys.stdout.buffer.write(f"Content-Length: {len(body)}\r\n\r\n".encode() + body)
    sys.stdout.buffer.flush()


def document_range():
    first_line = text.split("\n", 1)[0].rstrip("\r")
    units = {"utf-8": len(first_line.encode("utf-8")), "utf-16": len(first_line.encode("utf-16-le")) // 2, "utf-32": len(first_line)}[encoding]
    return {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": units}}


def diagnostic_items():
    if text == "EMPTY":
        return []
    items = [{"range": document_range(), "message": text, "severity": 2, "source": "fixture", "code": 42}]
    if "--bad-diagnostic" in sys.argv:
        items[0]["range"]["end"]["line"] = 999999
    return items


def publish():
    if "--push" not in sys.argv:
        return
    # Foreign/stale reports must never displace the exact current publication.
    for target, revision in [(uri + ".foreign", version), (uri, version - 1), (uri, version + 1)]:
        write_message({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {"uri": target, "version": revision, "diagnostics": [{"invalid": True}]}})
    params = {"uri": uri, "diagnostics": diagnostic_items()}
    if "--unversioned" not in sys.argv:
        params["version"] = version
    if not ("--stale-after-edit" in sys.argv and version > 1):
        write_message({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": params})
    else:
        # A server that only repeats an old version plus an unversioned report
        # after edits must not be presented as current or as empty diagnostics.
        params["version"] = version - 1
        write_message({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": params})
        del params["version"]
        write_message({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": params})


while True:
    message = read_message()
    if message is None:
        break
    method = message.get("method")
    if method == "textDocument/didOpen":
        text = message["params"]["textDocument"]["text"]
        version = message["params"]["textDocument"]["version"]
        uri = message["params"]["textDocument"]["uri"]
        language = message["params"]["textDocument"]["languageId"]
        publish()
    elif method == "textDocument/didChange":
        change = message["params"]["contentChanges"][0]
        lines = text.replace("\r\n", "\n").replace("\r", "\n").split("\n")
        last = lines[-1]
        units = {"utf-8": len(last.encode("utf-8")), "utf-16": len(last.encode("utf-16-le")) // 2, "utf-32": len(last)}[encoding]
        assert change["range"] == {"start": {"line": 0, "character": 0}, "end": {"line": len(lines) - 1, "character": units}}
        text = change["text"]
        version = message["params"]["textDocument"]["version"]
        publish()
    elif method == "textDocument/didSave":
        with open("saved.json", "w", encoding="utf-8") as file:
            json.dump(message["params"], file)
    if "id" not in message:
        continue
    if method == "initialize":
        if "--stall-initialize" in sys.argv:
            with open("stalled-initialize", "w", encoding="utf-8") as file:
                file.write("waiting")
            signal.pause()
        if "--bad-initialize" in sys.argv:
            write_message({"jsonrpc": "2.0", "id": message["id"], "result": {"capabilities": {}}})
            continue
        result = {"capabilities": {"positionEncoding": encoding, "textDocumentSync": {"openClose": True, "change": 2}, "hoverProvider": True, "documentSymbolProvider": True, "documentFormattingProvider": True}}
        if "--rust-analyzer" in sys.argv:
            result["serverInfo"] = {"name": "rust-analyzer"}
        if "--definitions" in sys.argv:
            result["capabilities"]["definitionProvider"] = True
        if "--references" in sys.argv:
            result["capabilities"]["referencesProvider"] = True
        if "--rename" in sys.argv:
            result["capabilities"]["renameProvider"] = True
        if "--completion" in sys.argv:
            result["capabilities"]["completionProvider"] = {}
        if "--pull" in sys.argv:
            result["capabilities"]["diagnosticProvider"] = {"identifier": "fixture", "interFileDependencies": False, "workspaceDiagnostics": False}
        if "--save" in sys.argv:
            result["capabilities"]["textDocumentSync"]["save"] = {"includeText": "--include-text" in sys.argv}
        if "--configuration" in sys.argv:
            write_message({"jsonrpc": "2.0", "id": "configuration", "method": "workspace/configuration", "params": {"items": [{"section": "python"}, {"section": "gopls", "scopeUri": "file:///foreign"}]}})
            assert read_message()["result"] == [{}, {}]
            write_message({"jsonrpc": "2.0", "id": "edit", "method": "workspace/applyEdit", "params": {"edit": {"changes": {"file:///foreign": []}}}})
            assert read_message()["result"]["applied"] is False
    elif method == "textDocument/hover":
        if text == "STALL":
            with open("stalled", "w", encoding="utf-8") as file:
                file.write("waiting")
            signal.pause()
        result = {"contents": {"kind": "plaintext", "value": json.dumps({"text": text, "version": version, "cwd": os.getcwd(), "position": message["params"]["position"], "pid": os.getpid(), "language": language})}}
    elif method == "textDocument/completion":
        result = [
            {"label": "off_caret", "textEdit": {"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}}, "newText": "elsewhere"}},
            {"label": "label_default"},
            {"label": "literal_template", "insertTextFormat": 1, "insertText": "${name}", "additionalTextEdits": []},
            {"label": "snippet_preview_only", "insertTextFormat": 2, "insertText": "${1:name}"},
        ]
    elif method == "textDocument/definition":
        result = {"uri": uri, "range": document_range()}
        if text == "EMPTY":
            result = None
        elif "--foreign-definition" in sys.argv:
            result["uri"] = uri.rsplit("/", 1)[0] + "/two.rs"
        elif "--link" in sys.argv:
            result = [{"targetUri": uri, "targetRange": document_range(), "targetSelectionRange": document_range()}]
    elif method == "textDocument/references":
        result = [{"uri": uri, "range": document_range()}]
        if "--cross-file" in sys.argv:
            result.append({"uri": uri.rsplit("/", 1)[0] + "/two.rs", "range": {"start": {"line": 1, "character": 4}, "end": {"line": 1, "character": 7}}})
    elif method == "textDocument/rename":
        if "--edit-during-rename" in sys.argv:
            with open("two.rs", "w") as target:
                target.write("newer user edit\n")
        name = message["params"]["newName"]
        first = {"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}}, "newText": name}
        result = {"changes": {uri: [first]}}
        if "--cross-file" in sys.argv:
            result["changes"][uri.rsplit("/", 1)[0] + "/two.rs"] = [first]
        if "--rename-outside" in sys.argv:
            result["changes"]["file:///etc/outside.rs"] = [first]
        if "--stale-rename" in sys.argv:
            result = {"documentChanges": [{"textDocument": {"uri": uri, "version": version - 1}, "edits": [first]}]}
        if "--float-rename" in sys.argv:
            result = {"documentChanges": [{"textDocument": {"uri": uri, "version": float(version)}, "edits": [first]}]}
    elif method == "textDocument/diagnostic":
        assert message["params"]["identifier"] == "fixture"
        assert "previousResultId" not in message["params"]
        result = {"kind": "full", "items": [] if "--empty-pull" in sys.argv else diagnostic_items()}
        if "--push" in sys.argv:
            for item in result["items"]:
                item["message"] = f"pull: {item['message']}"
        if "--unchanged" in sys.argv:
            result = {"kind": "unchanged", "resultId": "old"}
    elif method == "textDocument/formatting":
        result = [{"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}}, "newText": "X"}]
    elif method == "textDocument/documentSymbol":
        result = []
    else:
        result = None
    write_message({"jsonrpc": "2.0", "id": message["id"], "result": result})
