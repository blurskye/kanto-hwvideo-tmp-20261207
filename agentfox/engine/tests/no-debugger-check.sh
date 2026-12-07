#!/usr/bin/env bash
set -euo pipefail

source_dir=${1:-$(cd -- "$(dirname -- "$0")/../source" && pwd)}
spidermonkey_pattern='new Debugger\(|makeGlobalObjectReference|addDebuggee|removeDebuggee|enableAsyncStack|enableUnlimitedStacks'
worker_execution_pattern='WorkerDebuggerGlobalScope|WorkerDebuggerRunnable|workerDebugger\.(initialize|postMessageMoz|setDebuggerReady)'
worker_runtime="$source_dir/dom/workers/AgentFoxWorkerRuntime.cpp"
debug_module='remote/webdriver-bidi/modules/windowglobal/agentfox/debug.sys.mjs'

if rg -n "$spidermonkey_pattern" "$source_dir/remote" --glob '*.mjs' --glob '!**/agentfox/debug.sys.mjs'; then
  echo "SpiderMonkey Debugger remains outside the explicit forensic module" >&2
  exit 1
fi
rg -q 'AGENTFOX_DEBUG_ACCESS' "$source_dir/$debug_module"
rg -q 'removeAllDebuggees' "$source_dir/$debug_module"
if rg -n 'IOUtils\\.(read|remove|stat)' "$source_dir/$debug_module"; then
  echo "content-process forensic module performs parent-only heap file I/O" >&2
  exit 1
fi
rg -q 'ChromeUtils.readHeapSnapshot' "$source_dir/remote/webdriver-bidi/modules/root/agentfox/debug.sys.mjs"
rg -q 'NORMAL_FILE_TYPE, 0600' "$source_dir/devtools/shared/heapsnapshot/HeapSnapshot.cpp"
if rg -n "$worker_execution_pattern" "$source_dir/remote" --glob '*.mjs' ||
  rg -n 'new Debugger|addDebuggee|removeDebuggee|WorkerDebuggerRunnable|WorkerDebuggerGlobalScope' "$worker_runtime"; then
  echo "WorkerDebugger execution remains in the native BiDi path" >&2
  exit 1
fi

rg -q 'MainThreadWorkerRunnable' "$worker_runtime"
rg -q 'agentFoxEvalInGlobal' "$source_dir/dom/chrome-webidl/ChromeUtils.webidl"
rg -q 'AgentFoxEvalInGlobal' "$source_dir/dom/base/ChromeUtils.cpp"
rg -q 'CountDebuggeeRealms' "$source_dir/js/public/Realm.h"
rg -q 'RealmIsDebuggee' "$source_dir/js/public/Realm.h"
rg -q 'diagnosticCreatesDebugger: false' "$source_dir/remote/webdriver-bidi/modules/root/agentfox/debug.sys.mjs"
echo "normal remote protocol has no debugger path; fixed native diagnostics inspect realm state without constructing a Debugger; explicit forensic module is gated and detachable"
