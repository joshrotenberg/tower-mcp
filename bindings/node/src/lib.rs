//! The native half of the `@tower-mcp/server` Node package.
//!
//! JavaScript hands over a spec (JSON) and one `dispatch` function. The Rust
//! engine serves on its own threads; this module only crosses the boundary.
//! A handler call is one message to the Node main thread through a
//! thread-safe function: `dispatch(kind, handler, id, argsJson)`. JavaScript
//! answers, now or after a Promise settles, with `resolve(id, tag, payload)`,
//! which completes the `oneshot` the engine's future is waiting on. Payloads
//! cross as JSON text: one string each way is cheaper than building objects
//! property by property through N-API.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use napi::bindgen_prelude::{FnArgs, Function};
use napi::threadsafe_function::{ThreadsafeFunction, ThreadsafeFunctionCallMode};
use napi::{Error, Result, Status};
use napi_derive::napi;
use serde_json::{Value, json};
use tokio::sync::{Notify, oneshot};
use tower_mcp_host::tower_mcp::RequestContext;
use tower_mcp_host::{
    BoxFuture, Dynamic, Failure, Host, Invocation, Kind, Notifier, Output, Server, ServerSpec, ctx,
};

// Message kinds for `dispatch`. 0-4 are handler calls (see `kind_code`).
const MSG_CANCEL: u32 = 5;
const MSG_OP_OK: u32 = 6;
const MSG_OP_ERR: u32 = 7;
const MSG_EXIT: u32 = 8;
const MSG_STOPPED: u32 = 9;

// Result tags for `resolve`.
const TAG_TEXT: u32 = 0;
const TAG_RAW: u32 = 1;
const TAG_INPUT_REQUIRED: u32 = 2;
const TAG_RAISED: u32 = 3;
const TAG_RPC: u32 = 4;

struct Msg {
    kind: u32,
    a: u32,
    id: u32,
    payload: String,
}

type JsArgs = FnArgs<(u32, u32, u32, String)>;
/// Weak: the function does not keep the Node loop alive; the JS side holds
/// its own keep-alive and drops it on `close()` or when the transport ends.
type Dispatch = ThreadsafeFunction<Msg, (), JsArgs, Status, false, true, 0>;

/// One handler call in flight.
struct Call {
    ctx: RequestContext,
    tx: oneshot::Sender<(u32, String)>,
    /// Set by `watch`: wakes the cancellation watcher when the call ends.
    done: Option<Arc<Notify>>,
    /// The handler sent a notification (progress, log, list changed).
    notified: bool,
}

/// How long the answer of a call that sent notifications is held back. The
/// engine writes notifications from its transport loop and the answer from
/// the request's own task, so an answer given right after a notification can
/// overtake it (see `bindings/ENGINE_PROPOSALS.md`). A client that stops
/// listening at the answer would then never see the last progress report.
/// Not needed, and not done, for what is written on the call's own POST
/// response: there the order is kept (`ctx::reports_on_post`), and the wait
/// would only make every call that reports progress this much slower.
const NOTIFICATION_HEAD_START: Duration = Duration::from_millis(2);

struct Shared {
    calls: Mutex<HashMap<u32, Call>>,
    next: AtomicU32,
    /// The context of the latest request, kept when the spec asks for it
    /// (`keepLastContext`). Call id 0 names it: code that runs outside any
    /// request (a timer, a watcher) reaches the client through it, which is
    /// the only way over stdio, where the engine has no other channel.
    last: Option<Mutex<Option<RequestContext>>>,
    dispatch: Dispatch,
    runtime: tokio::runtime::Handle,
}

impl Shared {
    fn send(&self, kind: u32, a: u32, id: u32, payload: String) -> bool {
        let msg = Msg {
            kind,
            a,
            id,
            payload,
        };
        self.dispatch
            .call(msg, ThreadsafeFunctionCallMode::NonBlocking)
            == Status::Ok
    }

    /// The context of call `id`, noting that the handler sends a
    /// notification, unless `ordered` says the answer cannot overtake it.
    fn notifying(
        &self,
        id: u32,
        ordered: impl Fn(&RequestContext) -> bool,
    ) -> Result<RequestContext> {
        if id != 0
            && let Some(call) = self.calls.lock().unwrap().get_mut(&id)
        {
            if !call.notified && !ordered(&call.ctx) {
                call.notified = true;
            }
            return Ok(call.ctx.clone());
        }
        self.ctx(id)
    }

    fn ctx(&self, id: u32) -> Result<RequestContext> {
        if id == 0 {
            return self
                .last
                .as_ref()
                .and_then(|last| last.lock().unwrap().clone())
                .ok_or_else(|| Error::from_reason("no request has been received yet"));
        }
        self.calls
            .lock()
            .unwrap()
            .get(&id)
            .map(|call| call.ctx.clone())
            .ok_or_else(|| Error::from_reason("the request has already finished"))
    }
}

fn kind_code(kind: Kind) -> u32 {
    match kind {
        Kind::Tool => 0,
        Kind::Resource => 1,
        Kind::Template => 2,
        Kind::Prompt => 3,
        Kind::Completion => 4,
    }
}

/// Removes the call when the engine drops the request before JavaScript
/// answered (client cancelled, connection gone), and tells JavaScript so the
/// handler's `AbortSignal` fires.
struct Guard<'a> {
    shared: &'a Shared,
    id: u32,
    armed: bool,
}

impl Drop for Guard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let call = self.shared.calls.lock().unwrap().remove(&self.id);
        if let Some(call) = call {
            if let Some(done) = call.done {
                done.notify_one();
            }
            self.shared.send(MSG_CANCEL, 0, self.id, String::new());
        }
    }
}

fn parse(what: &str, text: &str) -> std::result::Result<Value, Failure> {
    serde_json::from_str(text)
        .map_err(|e| Failure::Raised(format!("handler returned a malformed {what}: {e}")))
}

fn failure_from_json(text: &str) -> Failure {
    let value: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    let message = value["message"].as_str().unwrap_or("error").to_string();
    match value["code"].as_i64() {
        Some(code) => Failure::Rpc {
            code: code as i32,
            message,
            data: value.get("data").filter(|d| !d.is_null()).cloned(),
        },
        None => Failure::Raised(message),
    }
}

fn failure_to_json(failure: Failure) -> String {
    match failure {
        Failure::Raised(message) => json!({ "message": message }),
        Failure::Rpc {
            code,
            message,
            data,
        } => json!({ "code": code, "message": message, "data": data }),
    }
    .to_string()
}

struct NodeHost(Arc<Shared>);

impl Host for NodeHost {
    fn invoke(&self, call: Invocation) -> BoxFuture<std::result::Result<Output, Failure>> {
        let shared = Arc::clone(&self.0);
        Box::pin(async move {
            let Invocation {
                kind,
                handler,
                args,
                ctx,
            } = call;
            let (tx, rx) = oneshot::channel();
            let id = shared.next.fetch_add(1, Ordering::Relaxed);
            let payload = args.to_string();
            let request_id = ctx.request_id().clone();
            if let Some(last) = &shared.last {
                *last.lock().unwrap() = Some(ctx.clone());
            }
            shared.calls.lock().unwrap().insert(
                id,
                Call {
                    ctx,
                    tx,
                    done: None,
                    notified: false,
                },
            );
            let mut guard = Guard {
                shared: &shared,
                id,
                armed: true,
            };
            if !shared.send(kind_code(kind), handler, id, payload) {
                return Err(Failure::Raised("the Node event loop has stopped".into()));
            }
            // The call is in the queue of the JavaScript thread, behind the
            // calls of every request read before this one: over stdio the
            // next request may now be read (`stdioOrderedDispatch`).
            tower_mcp_host::stdio_dispatched(&request_id);
            let answer = rx.await;
            // `resolve` already removed the call.
            guard.armed = false;
            let Ok((tag, payload)) = answer else {
                return Err(Failure::Raised("the Node event loop has stopped".into()));
            };
            match tag {
                TAG_TEXT => Ok(Output::Text(payload)),
                TAG_RAW => Ok(Output::Raw(parse("result", &payload)?)),
                TAG_INPUT_REQUIRED => Ok(Output::InputRequired(parse(
                    "inputRequired result",
                    &payload,
                )?)),
                TAG_RAISED => Err(Failure::Raised(payload)),
                TAG_RPC => Err(failure_from_json(&payload)),
                other => Err(Failure::Raised(format!("unknown result tag {other}"))),
            }
        })
    }
}

/// A running server.
///
/// JavaScript never holds one: `start` puts it in [`SERVERS`] and returns its
/// number, and every other function of this module takes that number. No
/// native object is wrapped in a JavaScript object, so there is no instance
/// pointer to unwrap on each call.
struct Native {
    shared: Arc<Shared>,
    runtime: Mutex<Option<tokio::runtime::Runtime>>,
    shutdown: Arc<Notify>,
    port: u16,
    dynamic: Option<Dynamic>,
    notifier: Notifier,
}

fn json_arg(args: Option<String>) -> Result<Value> {
    match args {
        Some(text) => serde_json::from_str(&text)
            .map_err(|e| Error::from_reason(format!("bad arguments: {e}"))),
        None => Ok(Value::Null),
    }
}

static SERVERS: RwLock<Option<HashMap<u32, Arc<Native>>>> = RwLock::new(None);
static NEXT_SERVER: AtomicU32 = AtomicU32::new(1);

/// The server `handle` names; an error once it has been stopped.
fn server(handle: u32) -> Result<Arc<Native>> {
    SERVERS
        .read()
        .unwrap()
        .as_ref()
        .and_then(|servers| servers.get(&handle).cloned())
        .ok_or_else(|| Error::from_reason("the server is closed"))
}

/// The bound port (HTTP), or 0.
#[napi]
pub fn port(handle: u32) -> Result<u32> {
    Ok(u32::from(server(handle)?.port))
}

/// Answer handler call `id`. A no-op once the server is stopped.
#[napi]
pub fn resolve(handle: u32, id: u32, tag: u32, payload: String) {
    if let Ok(server) = server(handle) {
        server.resolve(id, tag, payload);
    }
}

/// A number as `JSON.stringify` writes it: a whole value has no fraction
/// (`5`, not `5.0`), which is what the TypeScript SDK sends for progress.
fn js_number(value: f64) -> serde_json::Number {
    const SAFE: f64 = 9_007_199_254_740_992.0;
    if value.fract() == 0.0 && value.abs() < SAFE {
        (value as i64).into()
    } else {
        serde_json::Number::from_f64(value).unwrap_or(0.into())
    }
}

/// Report progress without building an arguments object.
#[napi]
pub fn progress(handle: u32, id: u32, progress: f64, total: Option<f64>, message: Option<String>) {
    if let Ok(server) = server(handle) {
        server.progress(id, progress, total, message);
    }
}

/// A context operation that never waits. Returns JSON, or nothing for null;
/// a failure comes back as `"!" + JSON` so the shim can rebuild the error
/// with its code.
#[napi]
pub fn op(handle: u32, id: u32, name: String, args: Option<String>) -> Result<Option<String>> {
    server(handle)?.op(id, name, args)
}

/// A context operation that may wait for the client. The answer arrives
/// through `dispatch` as `MSG_OP_OK` / `MSG_OP_ERR` carrying `op_id`.
#[napi]
pub fn op_async(
    handle: u32,
    id: u32,
    op_id: u32,
    name: String,
    args: Option<String>,
) -> Result<()> {
    server(handle)?.op_async(id, op_id, name, args)
}

/// Ask for a `MSG_CANCEL` if the client cancels call `id` while the handler
/// is still running. False when the call has already been answered.
#[napi]
pub fn watch(handle: u32, id: u32) -> bool {
    server(handle).is_ok_and(|server| server.watch(id))
}

/// Add or remove a tool, prompt or resource while serving (see
/// `tower_mcp_host::Dynamic::apply`).
#[napi]
pub fn dynamic(handle: u32, op: String, args: Option<String>) -> Result<Option<String>> {
    server(handle)?.dynamic(op, args)
}

/// Send a notification that no request caused. Returns whether a transport
/// took it.
#[napi]
pub fn notify(handle: u32, op: String, args: Option<String>) -> Result<bool> {
    server(handle)?.notify(op, args)
}

/// Stop serving, forget the handle and release the engine's threads. Returns
/// at once; `MSG_STOPPED` follows when the listener is closed and the threads
/// are gone. Stopping twice, or an unknown handle, is a no-op.
#[napi]
pub fn stop(handle: u32) {
    let server = SERVERS
        .write()
        .unwrap()
        .as_mut()
        .and_then(|servers| servers.remove(&handle));
    if let Some(server) = server {
        server.stop();
    }
}

impl Native {
    /// Answer handler call `id`.
    fn resolve(&self, id: u32, tag: u32, payload: String) {
        let call = self.shared.calls.lock().unwrap().remove(&id);
        if let Some(call) = call {
            if let Some(done) = call.done {
                done.notify_one();
            }
            if call.notified {
                let tx = call.tx;
                self.shared.runtime.spawn(async move {
                    tokio::time::sleep(NOTIFICATION_HEAD_START).await;
                    let _ = tx.send((tag, payload));
                });
            } else {
                let _ = call.tx.send((tag, payload));
            }
        }
    }

    /// Report progress without building an arguments object.
    fn progress(&self, id: u32, progress: f64, total: Option<f64>, message: Option<String>) {
        if let Ok(ctx) = self.shared.notifying(id, ctx::progress_in_order) {
            ctx::progress(
                &ctx,
                js_number(progress),
                total.map(js_number),
                message.as_deref(),
            );
        }
    }

    /// A context operation that never waits. Returns JSON, or nothing for
    /// null; a failure comes back as `"!" + JSON` so the shim can rebuild
    /// the error with its code.
    fn op(&self, id: u32, name: String, args: Option<String>) -> Result<Option<String>> {
        // A handler may still log or report progress after it has answered;
        // that is a no-op, not an exception in the user's background work.
        let sends = name == "log" || name == "progress" || name.starts_with("notify_");
        let ctx = if sends {
            self.shared.notifying(id, |ctx| match name.as_str() {
                "progress" => ctx::progress_in_order(ctx),
                "log" => ctx::reports_on_post(ctx),
                _ => false,
            })
        } else {
            self.shared.ctx(id)
        };
        let Ok(ctx) = ctx else {
            return Ok(None);
        };
        let args = json_arg(args)?;
        match ctx::ctx_op_sync(&ctx, &name, &args) {
            Some(Ok(Value::Null)) => Ok(None),
            Some(Ok(value)) => Ok(Some(value.to_string())),
            Some(Err(failure)) => Ok(Some(format!("!{}", failure_to_json(failure)))),
            None => Err(Error::from_reason(format!(
                "{name} waits for the client; it has no synchronous form"
            ))),
        }
    }

    /// A context operation that may wait for the client. The answer arrives
    /// through `dispatch` as `MSG_OP_OK` / `MSG_OP_ERR` carrying `op_id`.
    fn op_async(&self, id: u32, op_id: u32, name: String, args: Option<String>) -> Result<()> {
        let ctx = self.shared.ctx(id)?;
        let args = json_arg(args)?;
        let shared = Arc::clone(&self.shared);
        self.shared.runtime.spawn(async move {
            match ctx::ctx_op(&ctx, &name, args).await {
                Ok(value) => shared.send(MSG_OP_OK, op_id, id, value.to_string()),
                Err(failure) => shared.send(MSG_OP_ERR, op_id, id, failure_to_json(failure)),
            };
        });
        Ok(())
    }

    /// Ask for a `MSG_CANCEL` if the client cancels call `id` while the
    /// handler is still running. Used once `ctx.signal` is read. False when
    /// the call has already been answered.
    fn watch(&self, id: u32) -> bool {
        let (ctx, done) = {
            let mut calls = self.shared.calls.lock().unwrap();
            let Some(call) = calls.get_mut(&id) else {
                return false;
            };
            if call.done.is_some() {
                return true;
            }
            let done = Arc::new(Notify::new());
            call.done = Some(Arc::clone(&done));
            (call.ctx.clone(), done)
        };
        let shared = Arc::clone(&self.shared);
        self.shared.runtime.spawn(async move {
            tokio::select! {
                () = ctx.cancelled() => {
                    shared.send(MSG_CANCEL, 0, id, String::new());
                }
                () = done.notified() => {}
            }
        });
        true
    }

    /// Add or remove a tool, prompt or resource while serving (see
    /// `tower_mcp_host::Dynamic::apply`). The handler number in an added
    /// spec is one the JavaScript side has already put in its tables.
    fn dynamic(&self, op: String, args: Option<String>) -> Result<Option<String>> {
        let dynamic = self.dynamic.as_ref().ok_or_else(|| {
            Error::from_reason(
                "this server was not created with `dynamic: true`, so nothing can be \
                 added or removed while it runs",
            )
        })?;
        let value = dynamic
            .apply(&op, json_arg(args)?)
            .map_err(|e| Error::from_reason(e.to_string()))?;
        Ok((!value.is_null()).then(|| value.to_string()))
    }

    /// Send a notification that no request caused. Returns whether a
    /// transport took it.
    fn notify(&self, op: String, args: Option<String>) -> Result<bool> {
        match self.notifier.notify(&op, &json_arg(args)?) {
            Ok(sent) => Ok(sent.as_bool().unwrap_or(false)),
            Err(failure) => Err(Error::from_reason(failure_to_json(failure))),
        }
    }

    /// Stop serving and release the engine's threads. Returns at once;
    /// `MSG_STOPPED` follows when the listener is closed and the threads are
    /// gone, so `close()` can promise that the port is free.
    fn stop(&self) {
        self.shutdown.notify_one();
        let Some(runtime) = self.runtime.lock().unwrap().take() else {
            return;
        };
        let shared = Arc::clone(&self.shared);
        // Off the Node thread: shutting a runtime down waits for its threads.
        // The wait is bounded because a stdio server's blocked read of stdin
        // cannot be interrupted.
        std::thread::spawn(move || {
            runtime.shutdown_timeout(Duration::from_millis(250));
            shared.send(MSG_STOPPED, 0, 0, String::new());
        });
    }
}

/// Start serving and return the server's handle. Returns once the listener is
/// bound; the engine runs on its own threads and calls `dispatch` on the Node
/// main thread. The server runs until `stop(handle)` or the end of the process.
#[napi]
pub fn start(
    spec: String,
    transport: String,
    workers: Option<u32>,
    dispatch: Function<'_, JsArgs, ()>,
) -> Result<u32> {
    let bad_spec = |e: serde_json::Error| Error::from_reason(format!("bad spec: {e}"));
    let mut spec: Value = serde_json::from_str(&spec).map_err(bad_spec)?;
    // The engine keeps what the spec lists in fixed tables that the dynamic
    // registries cannot change. A dynamic server therefore registers
    // everything through the registries, before the transport starts, so
    // that any of it can be replaced or removed later.
    let mut late = Vec::new();
    // Out-of-request notifications and client requests over stdio go through
    // the context of the latest request (see `Shared::last`).
    let keep_last = spec
        .as_object_mut()
        .and_then(|o| o.remove("keepLastContext"))
        == Some(Value::Bool(true));
    if spec["dynamic"] == Value::Bool(true) {
        // Only kinds whose registry will be attached can go through it.
        let kinds = spec["dynamicKinds"].as_array().cloned();
        let attached = |kind: &str| {
            kinds
                .as_ref()
                .is_none_or(|kinds| kinds.iter().any(|k| k == kind))
        };
        for (key, kind, op) in [
            ("tools", "tools", "add_tool"),
            ("resources", "resources", "add_resource"),
            ("templates", "resources", "add_template"),
            ("prompts", "prompts", "add_prompt"),
        ] {
            if !attached(kind) {
                continue;
            }
            if let Some(Value::Array(items)) = spec.as_object_mut().and_then(|o| o.remove(key)) {
                late.extend(items.into_iter().map(|item| (op, item)));
            }
        }
    }
    let spec: ServerSpec = serde_json::from_value(spec).map_err(bad_spec)?;
    let workers = workers
        .map(|n| n as usize)
        .or_else(|| {
            std::thread::available_parallelism()
                .ok()
                .map(|n| n.get().min(4))
        })
        .unwrap_or(2)
        .max(1);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(workers)
        .thread_name("tower-mcp")
        .enable_all()
        .build()
        .map_err(|e| Error::from_reason(e.to_string()))?;

    let dispatch: Dispatch = dispatch
        .build_threadsafe_function::<Msg>()
        .weak::<true>()
        .callee_handled::<false>()
        .build_callback(|ctx| {
            let Msg {
                kind,
                a,
                id,
                payload,
            } = ctx.value;
            Ok(FnArgs::from((kind, a, id, payload)))
        })?;

    let shared = Arc::new(Shared {
        calls: Mutex::new(HashMap::new()),
        next: AtomicU32::new(1),
        last: keep_last.then(|| Mutex::new(None)),
        dispatch,
        runtime: runtime.handle().clone(),
    });
    let server = Server::build(spec.clone(), Arc::new(NodeHost(Arc::clone(&shared))))
        .map_err(|e| Error::from_reason(e.to_string()))?;
    let shutdown = Arc::new(Notify::new());
    let (dynamic, notifier) = (server.dynamic(), server.notifier());
    if let Some(dynamic) = &dynamic {
        for (op, item) in late {
            dynamic
                .apply(op, item)
                .map_err(|e| Error::from_reason(e.to_string()))?;
        }
    }

    let report = {
        let shared = Arc::clone(&shared);
        move |result: std::result::Result<(), tower_mcp_host::BuildError>| {
            let message = result.err().map(|e| e.to_string()).unwrap_or_default();
            shared.send(MSG_EXIT, 0, 0, message);
        }
    };

    let port = match transport.as_str() {
        "http" => {
            let listener = runtime
                .block_on(server.bind())
                .map_err(|e| Error::from_reason(e.to_string()))?;
            let port = listener
                .local_addr()
                .map(|a| a.port())
                .unwrap_or(spec.http.port);
            let signal = Arc::clone(&shutdown);
            runtime.spawn(async move {
                report(
                    server
                        .serve_http(listener, async move { signal.notified().await })
                        .await,
                );
            });
            port
        }
        "stdio" => {
            let signal = Arc::clone(&shutdown);
            runtime.spawn(async move {
                let result = tokio::select! {
                    result = server.serve_stdio() => result,
                    () = signal.notified() => Ok(()),
                };
                report(result);
            });
            0
        }
        other => {
            return Err(Error::new(
                Status::InvalidArg,
                format!("unknown transport {other:?}; use \"http\" or \"stdio\""),
            ));
        }
    };

    let handle = NEXT_SERVER.fetch_add(1, Ordering::Relaxed);
    SERVERS
        .write()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .insert(
            handle,
            Arc::new(Native {
                shared,
                runtime: Mutex::new(Some(runtime)),
                shutdown,
                port,
                dynamic,
                notifier,
            }),
        );
    Ok(handle)
}

/// Version of the tower-mcp engine this addon was built with.
#[napi]
pub fn engine_version() -> String {
    "0.31.1".to_string()
}
