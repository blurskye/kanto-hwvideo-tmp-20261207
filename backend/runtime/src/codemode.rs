//! Isolated QuickJS calls. Only the supplied host callback can do I/O.
use anyhow::{ensure, Result};
use futures_util::{stream::FuturesUnordered, StreamExt};
use kanto_contracts::providers::wire::ToolCall;
use rquickjs::{Context, Ctx, Function, Runtime, String as JsString, Value as JsValue};
use serde_json::Value;
use std::{
    cell::RefCell,
    future::Future,
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

pub const MAX_CALLS: usize = 512;
pub(crate) const MAX_CODE: usize = 128 * 1024;
const MAX_OUTPUT: usize = 30_000;
const MAX_RESULT_BYTES: usize = 128 * 1024;
const MAX_ARGUMENT_BYTES: usize = 1024 * 1024;
const MAX_PENDING_BYTES: u32 = 2 * 1024 * 1024;
const MAX_PENDING_CALLS: usize = 16;
const MAX_INTERPRETERS: usize = 4;
static INTERPRETERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(MAX_INTERPRETERS);

pub(crate) struct Script<'a>(&'a str);

impl<'a> Script<'a> {
    pub(crate) fn parse(code: &'a str) -> Result<Self> {
        ensure!(
            !code.trim().is_empty() && code.len() <= MAX_CODE && !code.contains('\0'),
            "JavaScript needs 1–{MAX_CODE} bytes of code without NUL characters."
        );
        Ok(Self(code))
    }
}
const MEMORY: usize = 256 * 1024 * 1024;
const CPU: Duration = Duration::from_secs(60);

#[derive(Debug)]
pub struct Output {
    pub result: Value,
    pub stdout: String,
    pub stdout_clipped: bool,
    pub(crate) result_clipped: bool,
}
#[derive(Debug)]
pub struct Unsettled;
impl std::fmt::Display for Unsettled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Tool outcome could not be recorded; script stopped without repeating work.")
    }
}
impl std::error::Error for Unsettled {}

struct Host {
    call: ToolCall,
    reply: std::sync::mpsc::Sender<Reply>,
    id: usize,
    slot: tokio::sync::OwnedSemaphorePermit,
    bytes: tokio::sync::OwnedSemaphorePermit,
}

struct Reply {
    id: usize,
    result: Result<Value, String>,
    _slot: tokio::sync::OwnedSemaphorePermit,
}

#[derive(Clone, Copy)]
enum ResultKind {
    Display,
    Json,
}

struct Turn {
    code: String,
    tools: Vec<String>,
    inputs: Vec<(String, Value)>,
    host_only: bool,
    result_kind: ResultKind,
    host: tokio::sync::mpsc::Sender<Host>,
    stopped: Arc<AtomicBool>,
    cpu: Duration,
}

struct Console {
    text: String,
    remaining: usize,
    clipped: bool,
}

impl Console {
    fn print<'js>(&mut self, ctx: &Ctx<'js>, text: JsString<'js>) -> rquickjs::Result<()> {
        if self.remaining == 0 {
            self.clipped = true;
            return Ok(());
        }
        let (text, clipped) = string_prefix(ctx, text, self.remaining)?;
        self.remaining = self.remaining.saturating_sub(text.chars().count());
        self.text.push_str(&text);
        if self.remaining > 0 {
            self.text.push('\n');
            self.remaining -= 1;
        } else {
            self.clipped = true;
        }
        self.clipped |= clipped;
        Ok(())
    }
}

fn string_prefix<'js>(
    ctx: &Ctx<'js>,
    text: JsString<'js>,
    limit: usize,
) -> rquickjs::Result<(String, bool)> {
    let prefix: Function = ctx.globals().get("__prefix")?;
    let pair: rquickjs::Array = prefix.call((text, limit))?;
    Ok((pair.get(0)?, pair.get(1)?))
}

fn js_error(ctx: &Ctx<'_>, error: rquickjs::Error) -> anyhow::Error {
    if error.is_exception() {
        let value = ctx.catch();
        if let Some(object) = value.as_object() {
            let message = object.get::<_, String>("message").unwrap_or_default();
            let stack = object.get::<_, String>("stack").unwrap_or_default();
            return anyhow::anyhow!("{message}\n{stack}");
        }
        return anyhow::anyhow!("JavaScript error: {value:?}");
    }
    anyhow::anyhow!("{error}")
}

fn js_string_length(value: &JsString<'_>) -> rquickjs::Result<usize> {
    let length: Function = value.ctx().eval("s => s.length")?;
    length.call((value.clone(),))
}

fn evaluate(rt: &Runtime, context: &Context, turn: &Turn) -> Result<Output> {
    let clock = Arc::new(Mutex::new((Instant::now(), Duration::ZERO)));
    let timer = clock.clone();
    let stopped = turn.stopped.clone();
    let cpu = turn.cpu;
    rt.set_interrupt_handler(Some(Box::new(move || {
        let (start, waiting) = *timer.lock().unwrap();
        stopped.load(Ordering::Relaxed) || start.elapsed().saturating_sub(waiting) >= cpu
    })));
    let result = context.with(|ctx| -> Result<Output> {
        // Bound the Unicode prefix before any string crosses to Rust.
        ctx.eval::<(), _>(r#"(() => {
            const code = Function.call.bind(String.prototype.charCodeAt);
            const slice = Function.call.bind(String.prototype.slice);
            Object.defineProperty(globalThis, '__prefix', { value: (s, limit) => {
                let end = 0;
                for (let n = 0; n < limit && end < s.length; n++) {
                    const first = code(s, end++);
                    const second = code(s, end);
                    if (first >= 0xd800 && first <= 0xdbff &&
                        second >= 0xdc00 && second <= 0xdfff) end++;
                }
                return [slice(s, 0, end), end < s.length];
            }});
        })()"#)?;
        let printed = Rc::new(RefCell::new(Console {
            text: String::new(),
            remaining: MAX_OUTPUT,
            clipped: false,
        }));
        let sink = printed.clone();
        ctx.globals().set(
            "__print",
            Function::new(ctx.clone(), move |text: JsString<'_>| {
                let ctx = text.ctx().clone();
                sink.borrow_mut().print(&ctx, text)
            })?,
        )?;
        let (reply_tx, reply_rx) = std::sync::mpsc::channel();
        let host = turn.host.clone();
        let calls = std::cell::Cell::new(0usize);
        let slots = Arc::new(tokio::sync::Semaphore::new(MAX_PENDING_CALLS));
        let host_slots = slots.clone();
        let bytes = Arc::new(tokio::sync::Semaphore::new(MAX_PENDING_BYTES as usize));
        ctx.globals().set(
            "__host",
            Function::new(ctx.clone(), move |name: JsString<'_>, args: JsString<'_>| {
                let ctx = args.ctx();
                if host.is_closed() {
                    return Err(rquickjs::Exception::throw_message(ctx, "JavaScript has stopped."));
                }
                let id = calls.get();
                calls.set(id.saturating_add(1));
                let refuse = |message| rquickjs::Exception::throw_message(ctx, message);
                if id >= MAX_CALLS {
                    return Err(refuse("Script tool call limit reached."));
                }
                if js_string_length(&name)? > 256
                    || js_string_length(&args)? > MAX_ARGUMENT_BYTES
                {
                    return Err(refuse("Script tool name or arguments are too large."));
                }
                let slot = host_slots
                    .clone()
                    .try_acquire_owned()
                    .map_err(|_| refuse("Too many script tool calls are pending."))?;
                let args = args.to_string()?;
                if args.len() > MAX_ARGUMENT_BYTES {
                    return Err(refuse("Script tool arguments exceed 1 MiB."));
                }
                let bytes = bytes
                    .clone()
                    .try_acquire_many_owned(args.len() as u32)
                    .map_err(|_| refuse("Too many script tool arguments are pending."))?;
                let arguments = serde_json::from_str(&args)
                    .map_err(|_| refuse("Script tool arguments are not valid JSON."))?;
                let call = ToolCall { id: String::new(), name: name.to_string()?, arguments };
                host.try_send(Host { call, reply: reply_tx.clone(), id, slot, bytes })
                    .map_err(|_| refuse("Script tool calls are closed."))?;
                Ok(id)
            })?,
        )?;
        let mut setup = String::from(r#"
            globalThis.__pending = new Map();
            globalThis.__call = (name, args = {}) => new Promise((resolve, reject) => {
                const id = __host(name, JSON.stringify(args)); __pending.set(id, {resolve, reject});
            });
            globalThis.__reply = (id, ok, text) => {
                const p = __pending.get(id); __pending.delete(id);
                if (ok) p.resolve(JSON.parse(text)); else p.reject(new Error(text));
            };
            globalThis.console = Object.freeze(Object.fromEntries(['log','error','warn'].map(k => [k, (...args) =>
                __print(args.map(v => typeof v === 'string' ? v : JSON.stringify(v)).join(' '))])));
        "#);
        if turn.host_only {
            for name in &turn.tools { setup.push_str(&format!("globalThis[{0}] = (args = {{}}) => __call({0}, args);\n", serde_json::to_string(name)?)); }
        } else {
            for ns in crate::tools::namespaces::NAMES { setup.push_str(&format!("globalThis.{ns} = {{}};\n")); }
            for m in crate::tools::namespaces::METHODS {
                // Bot-only methods and native fetch exist only when offered.
                if (crate::tools::namespaces::bot_only(m.namespace) || m.tool == "web_fetch")
                    && !turn.tools.iter().any(|name| name == m.tool)
                {
                    continue;
                }
                let target = serde_json::to_string(m.tool)?;
                if m.tool == "call_tool" {
                    setup.push_str("tools.call = async (name, args = {}) => __call(name, args);\n");
                } else if let Some(primary) = m.positional.first() {
                    setup.push_str(&format!("{}.{} = async (args = {{}}) => __call({target}, typeof args === 'string' ? {{[{}]: args}} : args);\n", m.namespace, m.method, serde_json::to_string(primary)?));
                } else {
                    setup.push_str(&format!("{}.{} = async (args = {{}}) => __call({target}, args);\n", m.namespace, m.method));
                }
            }
            // Plain question shorthand uses the same question store and UI as JSON calls.
            setup.push_str("user.ask = async (args) => __call('ask_user', typeof args === 'string' ? {questions:[{question:args,options:[{label:'Continue'},{label:'Stop'}]}]} : args);\n");
        }
        ctx.eval::<(), _>(setup).map_err(|e| js_error(&ctx, e))?;
        for (name, value) in &turn.inputs {
            let value = ctx.json_parse(serde_json::to_vec(value)?)?;
            ctx.globals().set(name.as_str(), value)?;
        }
        let promise = ctx.eval_promise(turn.code.as_bytes()).map_err(|e| js_error(&ctx, e))?;
        loop {
            if turn.stopped.load(Ordering::Relaxed) {
                anyhow::bail!("JavaScript interrupted; completed work was retained.");
            }
            if let Some(value) = promise.result::<JsValue>() {
                let value = value.map_err(|e| js_error(&ctx, e))?;
                // Async global evaluation returns {value: completionValue}.
                let value = value.as_object().and_then(|o| o.get::<_, JsValue>("value").ok()).unwrap_or(value);
                let (result, result_clipped) =
                    project_result(&ctx, value, turn.result_kind, &printed)?;
                let stdout = printed.borrow();
                return Ok(Output {
                    result,
                    stdout: stdout.text.clone(),
                    stdout_clipped: stdout.clipped,
                    result_clipped,
                });
            }
            if ctx.execute_pending_job() {
                continue;
            }
            ensure!(
                slots.available_permits() < MAX_PENDING_CALLS,
                "JavaScript is waiting on a promise with no pending work."
            );
            let waiting = Instant::now();
            let reply = reply_rx.recv_timeout(Duration::from_millis(10));
            clock.lock().unwrap().1 += waiting.elapsed();
            if let Ok(Reply { id, result, _slot }) = reply {
                let reply: Function = ctx.globals().get("__reply")?;
                let ok = result.is_ok();
                let text = match result { Ok(v) => serde_json::to_string(&v)?, Err(e) => e };
                reply.call::<_, ()>((id, ok, text)).map_err(|e| js_error(&ctx, e))?;
            }
        }
    });
    rt.set_interrupt_handler(None);
    result
}

fn project_result<'js>(
    ctx: &Ctx<'js>,
    value: JsValue<'js>,
    kind: ResultKind,
    printed: &RefCell<Console>,
) -> Result<(Value, bool)> {
    let text = if let Some(text) = value.as_string() {
        text.clone()
    } else {
        if value.is_undefined() || value.is_null() {
            return Ok((Value::Null, false));
        }
        let Some(text) = ctx.json_stringify(value).map_err(|e| js_error(ctx, e))? else {
            return Ok((Value::Null, false));
        };
        if matches!(kind, ResultKind::Json) {
            let text = bounded_result_string(ctx, &text)?;
            return Ok((serde_json::from_str(&text)?, false));
        }
        text
    };
    match kind {
        ResultKind::Display => {
            let remaining = printed.borrow().remaining;
            let (text, clipped) = string_prefix(ctx, text, remaining)?;
            Ok((Value::String(text), clipped))
        }
        ResultKind::Json => {
            let text = bounded_result_string(ctx, &text)?;
            ensure!(
                serde_json::to_vec(&text)?.len() <= MAX_RESULT_BYTES,
                "Workflow result exceeds 128 KiB."
            );
            Ok((Value::String(text), false))
        }
    }
}

fn bounded_result_string<'js>(ctx: &Ctx<'js>, text: &JsString<'js>) -> Result<String> {
    let length: Function = ctx.eval("s => s.length")?;
    ensure!(
        length.call::<_, usize>((text.clone(),))? <= MAX_RESULT_BYTES,
        "Workflow result exceeds 128 KiB."
    );
    let text = text.to_string()?;
    ensure!(
        text.len() <= MAX_RESULT_BYTES,
        "Workflow result exceeds 128 KiB."
    );
    Ok(text)
}

#[derive(Clone)]
pub(crate) struct Deadline {
    state: Arc<Mutex<DeadlineState>>,
    changed: Arc<tokio::sync::Notify>,
}

struct DeadlineState {
    end: tokio::time::Instant,
    waiting: Option<(tokio::time::Instant, usize)>,
    stopped: bool,
    questions_closed: bool,
}

impl From<tokio::time::Instant> for Deadline {
    fn from(end: tokio::time::Instant) -> Self {
        Self {
            state: Arc::new(Mutex::new(DeadlineState {
                end,
                waiting: None,
                stopped: false,
                questions_closed: false,
            })),
            changed: Arc::new(tokio::sync::Notify::new()),
        }
    }
}

impl Deadline {
    pub(crate) fn expired(&self) -> bool {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.stopped
            || state
                .waiting
                .map_or_else(tokio::time::Instant::now, |(start, _)| start)
                >= state.end
    }

    pub(crate) fn paused(&self) -> bool {
        self.state.lock().unwrap().waiting.is_some()
    }

    pub(crate) async fn wait_to_dispatch(&self) -> Result<()> {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            ensure!(!self.expired(), "Script stopped; no new operation started.");
            if !self.paused() {
                return Ok(());
            }
            changed.await;
        }
    }

    fn stop(&self) {
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .stopped = true;
        self.changed.notify_waiters();
    }

    fn close_questions(&self) {
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .questions_closed = true;
        self.changed.notify_waiters();
    }

    async fn wait(&self) {
        self.wait_until(false).await;
    }

    async fn wait_until(&self, for_question: bool) {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let end = {
                let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                if state.stopped
                    || (for_question && state.questions_closed)
                    || state.waiting.is_some_and(|(start, _)| start >= state.end)
                {
                    return;
                }
                state.waiting.is_none().then_some(state.end)
            };
            if let Some(end) = end {
                tokio::select! {
                    _ = &mut changed => {},
                    _ = tokio::time::sleep_until(end) => {
                        if self.expired() { return; }
                    }
                }
            } else {
                changed.await;
            }
        }
    }
}

tokio::task_local! { static SCRIPT_DEADLINES: Vec<Deadline>; }

pub(crate) fn script_deadlines() -> Vec<Deadline> {
    SCRIPT_DEADLINES.try_with(Clone::clone).unwrap_or_default()
}

// Foreground calls use this to stop their own work and then settle it.
pub(crate) async fn wait_for_script_end() {
    let deadlines = script_deadlines();
    if deadlines.is_empty() {
        std::future::pending::<()>().await;
    } else {
        let mut ends: FuturesUnordered<_> = deadlines.iter().map(Deadline::wait).collect();
        let _ = ends.next().await;
    }
}

pub(crate) async fn with_script_deadlines<T>(
    clocks: Vec<Deadline>,
    future: impl Future<Output = T>,
) -> T {
    SCRIPT_DEADLINES.scope(clocks, future).await
}

pub(crate) async fn wait_for_question_close(deadlines: &[Deadline]) {
    if deadlines.is_empty() {
        std::future::pending::<()>().await;
    } else {
        let waits = deadlines
            .iter()
            .map(|deadline| Box::pin(deadline.wait_until(true)));
        futures_util::future::select_all(waits).await;
    }
}

pub(crate) struct QuestionPause(Deadline);

pub(crate) fn pause_for_question() -> Vec<QuestionPause> {
    script_deadlines()
        .into_iter()
        .map(|deadline| {
            let mut state = deadline
                .state
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let (_, count) = state
                .waiting
                .get_or_insert_with(|| (tokio::time::Instant::now(), 0));
            *count += 1;
            deadline.changed.notify_waiters();
            drop(state);
            QuestionPause(deadline)
        })
        .collect()
}

impl Drop for QuestionPause {
    fn drop(&mut self) {
        let mut state = self
            .0
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some((start, count)) = &mut state.waiting {
            *count -= 1;
            if *count == 0 {
                let waited = start.elapsed();
                state.end = state.end.checked_add(waited).unwrap_or(state.end);
                state.waiting = None;
            }
        }
        self.0.changed.notify_waiters();
    }
}

struct Stop(Arc<AtomicBool>);
impl Drop for Stop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

pub(crate) async fn run<F, Fut>(
    code: Script<'_>,
    tools: &[String],
    deadline: Deadline,
    mut call: F,
    cancelled: impl Future<Output = Result<()>>,
) -> Result<Output>
where
    F: FnMut(String, Value) -> Fut,
    Fut: Future<Output = Result<String>>,
{
    drive(
        code,
        tools,
        Vec::new(),
        deadline,
        move |name, args| {
            let future = call(name, args);
            async move { future.await.map(Value::String) }
        },
        cancelled,
        false,
        ResultKind::Display,
        CPU,
    )
    .await
}

pub(crate) async fn run_values<F, Fut>(
    code: Script<'_>,
    tools: &[String],
    inputs: Vec<(String, Value)>,
    deadline: tokio::time::Instant,
    call: F,
    cancelled: impl Future<Output = Result<()>>,
    host_only: bool,
) -> Result<Output>
where
    F: FnMut(String, Value) -> Fut,
    Fut: Future<Output = Result<Value>>,
{
    drive(
        code,
        tools,
        inputs,
        deadline.into(),
        call,
        cancelled,
        host_only,
        ResultKind::Json,
        CPU,
    )
    .await
}

async fn drive<F, Fut>(
    code: Script<'_>,
    tools: &[String],
    inputs: Vec<(String, Value)>,
    deadline: Deadline,
    mut call: F,
    cancelled: impl Future<Output = Result<()>>,
    host_only: bool,
    result_kind: ResultKind,
    cpu: Duration,
) -> Result<Output>
where
    F: FnMut(String, Value) -> Fut,
    Fut: Future<Output = Result<Value>>,
{
    let mut clocks = script_deadlines();
    tokio::pin!(cancelled);
    let slot = if clocks.is_empty() {
        tokio::select! {
            biased;
            reason = &mut cancelled => {
                reason?;
                anyhow::bail!("JavaScript cancelled; no work started.");
            }
            _ = deadline.wait() => anyhow::bail!("JavaScript deadline expired."),
            slot = INTERPRETERS.acquire() => slot?,
        }
    } else {
        // A parent can hold a slot while awaiting its child script.
        INTERPRETERS
            .try_acquire()
            .map_err(|_| anyhow::anyhow!("Too many scripts are running. Try again later."))?
    };
    let stopped = Arc::new(AtomicBool::new(false));
    let _stop = Stop(stopped.clone());
    let (host, mut requests) = tokio::sync::mpsc::channel(MAX_PENDING_CALLS);
    let (done, mut output) = tokio::sync::oneshot::channel();
    let turn = Turn {
        code: code.0.into(),
        tools: tools.into(),
        inputs,
        host_only,
        result_kind,
        host,
        stopped: stopped.clone(),
        cpu,
    };
    std::thread::Builder::new()
        .name("kanto-script".into())
        .spawn(move || {
            let _slot = slot;
            let result = (|| {
                let rt = Runtime::new()?;
                rt.set_memory_limit(MEMORY);
                rt.set_max_stack_size(1024 * 1024);
                let context = Context::full(&rt)?;
                evaluate(&rt, &context, &turn)
            })();
            // Close the sender before publishing the result, including on success
            // when the program finished without awaiting all its calls.
            drop(turn);
            let _ = done.send(result);
        })
        .map_err(|_| anyhow::anyhow!("Could not start JavaScript. Try again later."))?;

    clocks.push(deadline.clone());
    let mut active = FuturesUnordered::new();
    let mut next: Option<Host> = None;
    let mut exclusive = false;
    let mut input_done = false;
    let mut result = None;
    let mut failure = None;
    loop {
        if failure.is_some() {
            stopped.store(true, Ordering::Relaxed);
            deadline.stop();
            requests.close();
            next = None;
            while requests.try_recv().is_ok() {}
            if active.is_empty() {
                return Err(failure.expect("script failure"));
            }
        }
        if let Some(host) = next.as_ref() {
            let parallel = host_only || crate::policy::access::parallel_safe(&host.call);
            if active.is_empty()
                || (parallel
                    && !exclusive
                    && active.len() < crate::policy::access::MAX_PARALLEL_TOOL_CALLS)
            {
                let Host {
                    call: tool,
                    reply,
                    id,
                    slot,
                    bytes,
                } = next.take().expect("queued script call");
                let future = call(tool.name, tool.arguments);
                let clocks = clocks.clone();
                exclusive = !parallel;
                active.push(async move {
                    let result = with_script_deadlines(clocks, future).await;
                    drop(bytes);
                    (reply, id, slot, result)
                });
            }
        }
        if input_done && next.is_none() && active.is_empty() {
            if let Some(result) = result.take() {
                return Ok(result);
            }
        }
        tokio::select! {
            biased;
            reason = &mut cancelled, if failure.is_none() => {
                failure = Some(reason.err().unwrap_or_else(|| {
                    anyhow::anyhow!("JavaScript cancelled; completed work was retained.")
                }));
            }
            _ = deadline.wait(), if failure.is_none() => {
                failure = Some(anyhow::anyhow!("JavaScript deadline expired."));
            }
            evaluated = &mut output, if failure.is_none() && result.is_none() => {
                match evaluated {
                    Ok(Ok(value)) => {
                        deadline.close_questions();
                        result = Some(value);
                    }
                    Ok(Err(error)) => failure = Some(error),
                    Err(_) => failure = Some(anyhow::anyhow!("JavaScript context stopped.")),
                }
            }
            Some((reply, id, slot, settled)) = active.next(), if !active.is_empty() => {
                if settled.as_ref().is_err_and(|e| e.is::<Unsettled>()) {
                    failure = Some(Unsettled.into());
                }
                let _ = reply.send(Reply {
                    id,
                    result: settled.map_err(|e| format!("{e:#}")),
                    _slot: slot,
                });
            }
            host = requests.recv(), if failure.is_none() && next.is_none() && !input_done => {
                input_done = host.is_none();
                next = host;
            }
        }
    }
}

pub fn text(output: Output) -> String {
    let mut text = output.stdout;
    if let Value::String(value) = output.result {
        text.push_str(&value);
    }
    if output.stdout_clipped || output.result_clipped {
        text.push_str(&format!("\n(output cut at {MAX_OUTPUT} characters)"));
    }
    text
}

#[cfg(test)]
mod tests;
