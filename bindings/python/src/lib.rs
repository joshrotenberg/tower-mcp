//! The native half of the `tower_mcp` Python package.
//!
//! Python hands over a spec (JSON) and tables of handlers. The Rust engine
//! serves; this module only crosses the boundary: JSON to Python objects, a
//! call, and the answer back. Sync handlers run on engine threads under the
//! interpreter lock. Async handlers run on the caller's asyncio loop: the
//! coroutine is created here, scheduled with `call_soon_threadsafe`, and its
//! result comes back through a `oneshot`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyBool, PyDict, PyFloat, PyInt, PyList, PyString, PyTuple};
use serde_json::{Map, Number, Value};
use tokio::sync::{Notify, oneshot};
use tower_mcp_host::tower_mcp::RequestContext;
use tower_mcp_host::{
    BoxFuture, Dynamic, Failure, Host, Invocation, Kind, Notifier, Output, Server, ServerSpec, ctx,
};

// ---------------------------------------------------------------------------
// JSON <-> Python
// ---------------------------------------------------------------------------

fn to_py<'py>(py: Python<'py>, value: &Value) -> PyResult<Bound<'py, PyAny>> {
    Ok(match value {
        Value::Null => py.None().into_bound(py),
        Value::Bool(b) => PyBool::new(py, *b).to_owned().into_any(),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i.into_pyobject(py)?.into_any()
            } else if let Some(u) = n.as_u64() {
                u.into_pyobject(py)?.into_any()
            } else {
                n.as_f64().unwrap_or(f64::NAN).into_pyobject(py)?.into_any()
            }
        }
        Value::String(s) => PyString::new(py, s).into_any(),
        Value::Array(items) => {
            let list = PyList::empty(py);
            for item in items {
                list.append(to_py(py, item)?)?;
            }
            list.into_any()
        }
        Value::Object(map) => object_to_py(py, map)?.into_any(),
    })
}

fn object_to_py<'py>(py: Python<'py>, map: &Map<String, Value>) -> PyResult<Bound<'py, PyDict>> {
    let dict = PyDict::new(py);
    for (key, value) in map {
        dict.set_item(key, to_py(py, value)?)?;
    }
    Ok(dict)
}

/// Python to JSON. Anything that is not a plain JSON type goes through the
/// shim's `jsonable` once (pydantic models, dataclasses, datetimes, bytes...).
fn from_py(obj: &Bound<'_, PyAny>, shim: &Shim, depth: u8) -> PyResult<Value> {
    if obj.is_none() {
        return Ok(Value::Null);
    }
    if let Ok(s) = obj.cast::<PyString>() {
        return Ok(Value::String(s.to_str()?.to_owned()));
    }
    if obj.is_instance_of::<PyBool>() {
        return Ok(Value::Bool(obj.extract()?));
    }
    if obj.is_instance_of::<PyInt>() {
        if let Ok(i) = obj.extract::<i64>() {
            return Ok(Value::Number(i.into()));
        }
        if let Ok(u) = obj.extract::<u64>() {
            return Ok(Value::Number(u.into()));
        }
        // Beyond 64 bits: keep the digits.
        let text = obj.str()?.to_str()?.to_owned();
        return Ok(text
            .parse::<Number>()
            .map(Value::Number)
            .unwrap_or(Value::String(text)));
    }
    if obj.is_instance_of::<PyFloat>() {
        let f: f64 = obj.extract()?;
        return Ok(Number::from_f64(f)
            .map(Value::Number)
            .unwrap_or(Value::Null));
    }
    if let Ok(dict) = obj.cast::<PyDict>() {
        let mut map = Map::with_capacity(dict.len());
        for (key, value) in dict.iter() {
            let key = match key.cast::<PyString>() {
                Ok(s) => s.to_str()?.to_owned(),
                Err(_) => key.str()?.to_str()?.to_owned(),
            };
            map.insert(key, from_py(&value, shim, depth)?);
        }
        return Ok(Value::Object(map));
    }
    if let Ok(list) = obj.cast::<PyList>() {
        let mut items = Vec::with_capacity(list.len());
        for item in list.iter() {
            items.push(from_py(&item, shim, depth)?);
        }
        return Ok(Value::Array(items));
    }
    if let Ok(tuple) = obj.cast::<PyTuple>() {
        let mut items = Vec::with_capacity(tuple.len());
        for item in tuple.iter() {
            items.push(from_py(&item, shim, depth)?);
        }
        return Ok(Value::Array(items));
    }
    if depth >= 4 {
        return Err(PyValueError::new_err(format!(
            "cannot convert {} to JSON",
            obj.get_type().name()?
        )));
    }
    let plain = shim.jsonable.bind(obj.py()).call1((obj,))?;
    from_py(&plain, shim, depth + 1)
}

// ---------------------------------------------------------------------------
// Handler tables
// ---------------------------------------------------------------------------

/// Marks a handler result that is already a whole result object in wire shape.
#[pyclass(frozen, module = "tower_mcp._native")]
struct Raw {
    #[pyo3(get)]
    value: Py<PyAny>,
}

#[pymethods]
impl Raw {
    #[new]
    fn new(value: Py<PyAny>) -> Self {
        Self { value }
    }
}

/// Marks a handler result that asks the client for more input (2026-07-28).
#[pyclass(frozen, module = "tower_mcp._native")]
struct InputRequired {
    #[pyo3(get)]
    value: Py<PyAny>,
}

#[pymethods]
impl InputRequired {
    #[new]
    fn new(value: Py<PyAny>) -> Self {
        Self { value }
    }
}

struct Handler {
    func: Py<PyAny>,
    is_async: bool,
    /// `func(args, ctx)` instead of `func(**args)`.
    wrapped: bool,
    /// Keyword that receives the context, for `func(**args)` handlers.
    ctx_name: Option<Py<PyString>>,
    /// Run a sync handler on the engine's own worker thread.
    inline: bool,
    /// `FLAG_*` bits.
    flags: u8,
}

/// A `str` result becomes `{"content": [text], "structuredContent": {"result": text}}`.
const FLAG_WRAP_TEXT: u8 = 1;
/// A wrapped handler is called as `func(args)`: it has no use for the context.
const FLAG_NO_CTX: u8 = 2;

/// The Python callables the native side needs besides the handlers.
struct Shim {
    /// `jsonable(obj) -> plain JSON types`.
    jsonable: Py<PyAny>,
    /// `convert(kind, index, value) -> str | Raw | InputRequired`, for any
    /// return value that is not one of those already.
    convert: Py<PyAny>,
    /// `context(native_ctx) -> Context`.
    context: Py<PyAny>,
    /// `error(exc) -> (code | None, message, data)`.
    error: Py<PyAny>,
    /// `start(coro, done)`: runs on the loop, makes a task, wires `done`.
    start: Py<PyAny>,
    /// `McpError(code, message, data)`.
    mcp_error: Py<PyAny>,
    /// `loop.call_soon_threadsafe`, when a loop is in use.
    call_soon: Option<Py<PyAny>>,
    /// `loop.create_future`.
    create_future: Option<Py<PyAny>>,
}

struct Inner {
    tools: Vec<Arc<Handler>>,
    resources: Vec<Arc<Handler>>,
    templates: Vec<Arc<Handler>>,
    prompts: Vec<Arc<Handler>>,
    completions: Vec<Arc<Handler>>,
    /// Handlers registered after the server started, by kind. Their numbers
    /// continue after the fixed tables, so a call to a handler that was there
    /// at start never takes this lock.
    added: RwLock<[Vec<Arc<Handler>>; 4]>,
    shim: Shim,
    runtime: tokio::runtime::Handle,
}

impl Inner {
    fn table(&self, kind: Kind) -> &Vec<Arc<Handler>> {
        match kind {
            Kind::Tool => &self.tools,
            Kind::Resource => &self.resources,
            Kind::Template => &self.templates,
            Kind::Prompt => &self.prompts,
            Kind::Completion => &self.completions,
        }
    }

    fn handler(&self, kind: Kind, index: u32) -> Option<Arc<Handler>> {
        let table = self.table(kind);
        if let Some(handler) = table.get(index as usize) {
            return Some(Arc::clone(handler));
        }
        let added = self.added.read().unwrap();
        added
            .get(kind_code(kind) as usize)?
            .get(index as usize - table.len())
            .cloned()
    }

    /// Add a handler while serving. `register` gets the handler's number and
    /// makes it reachable; if it fails the number is given back, so the
    /// numbers stay in step with the tables the Python side keeps.
    fn add<E>(
        &self,
        kind: Kind,
        handler: Handler,
        register: impl FnOnce(u32) -> Result<(), E>,
    ) -> Result<u32, E> {
        let mut added = self.added.write().unwrap();
        let table = &mut added[kind_code(kind) as usize];
        let index = (self.table(kind).len() + table.len()) as u32;
        table.push(Arc::new(handler));
        match register(index) {
            Ok(()) => Ok(index),
            Err(e) => {
                table.pop();
                Err(e)
            }
        }
    }
}

fn kind_code(kind: Kind) -> u8 {
    match kind {
        Kind::Tool => 0,
        Kind::Resource => 1,
        Kind::Template => 2,
        Kind::Prompt => 3,
        Kind::Completion => 4,
    }
}

fn failure(py: Python<'_>, shim: &Shim, err: PyErr) -> Failure {
    let value = err.value(py);
    let described = shim
        .error
        .bind(py)
        .call1((value,))
        .and_then(|d| d.extract::<(Option<i32>, String, Py<PyAny>)>());
    match described {
        Ok((Some(code), message, data)) => Failure::Rpc {
            code,
            message,
            data: from_py(data.bind(py), shim, 0)
                .ok()
                .filter(|v| !v.is_null()),
        },
        Ok((None, message, _)) => Failure::Raised(message),
        Err(_) => Failure::Raised(err.to_string()),
    }
}

fn to_pyerr(py: Python<'_>, shim: &Shim, failure: Failure) -> PyErr {
    match failure {
        Failure::Raised(message) => PyRuntimeError::new_err(message),
        Failure::Rpc {
            code,
            message,
            data,
        } => {
            let data = data
                .and_then(|d| to_py(py, &d).ok())
                .map(Bound::unbind)
                .unwrap_or_else(|| py.None());
            match shim.mcp_error.bind(py).call1((code, &message, data)) {
                Ok(exc) => PyErr::from_value(exc),
                Err(_) => PyRuntimeError::new_err(message),
            }
        }
    }
}

/// Turn what a handler returned into an [`Output`].
fn output(
    py: Python<'_>,
    inner: &Inner,
    kind: Kind,
    index: u32,
    flags: u8,
    value: Bound<'_, PyAny>,
) -> Result<Output, Failure> {
    let shim = &inner.shim;
    let convert = |v: &Bound<'_, PyAny>| from_py(v, shim, 0).map_err(|e| failure(py, shim, e));
    let mut value = value;
    for _ in 0..2 {
        if let Ok(text) = value.cast::<PyString>() {
            let text = text.to_str().map_err(|e| failure(py, shim, e))?;
            if flags & FLAG_WRAP_TEXT != 0 {
                return Ok(Output::Raw(serde_json::json!({
                    "content": [{"type": "text", "text": text}],
                    "structuredContent": {"result": text},
                })));
            }
            return Ok(Output::Text(text.to_owned()));
        }
        if let Ok(raw) = value.cast::<Raw>() {
            return Ok(Output::Raw(convert(raw.get().value.bind(py))?));
        }
        if let Ok(more) = value.cast::<InputRequired>() {
            return Ok(Output::InputRequired(convert(more.get().value.bind(py))?));
        }
        value = shim
            .convert
            .bind(py)
            .call1((kind_code(kind), index, value))
            .map_err(|e| failure(py, shim, e))?;
    }
    Err(Failure::Raised(
        "the result converter did not return text or a raw result".into(),
    ))
}

/// Call the handler. For an async handler the return value is its coroutine.
///
/// `starts`: the call is the start of the handler (a sync one), so the stdio
/// gate is told right before it, with the arguments already converted: the
/// next request is passed on while this thread is inside the handler and
/// holds the interpreter lock (`stdioOrderedDispatch`).
fn call<'py>(
    py: Python<'py>,
    inner: &Arc<Inner>,
    handler: &Handler,
    args: &Value,
    ctx: &RequestContext,
    starts: bool,
) -> PyResult<Bound<'py, PyAny>> {
    let started = || {
        if starts {
            tower_mcp_host::stdio_dispatched(ctx.request_id());
        }
    };
    let make_ctx = || -> PyResult<Bound<'py, PyAny>> {
        let native = Py::new(
            py,
            Ctx {
                ctx: ctx.clone(),
                inner: Arc::clone(inner),
            },
        )?;
        inner.shim.context.bind(py).call1((native,))
    };
    let func = handler.func.bind(py);
    if handler.wrapped {
        let args = to_py(py, args)?;
        if handler.flags & FLAG_NO_CTX != 0 {
            started();
            return func.call1((args,));
        }
        let ctx = make_ctx()?;
        started();
        return func.call1((args, ctx));
    }
    let kwargs = match args {
        Value::Object(map) => object_to_py(py, map)?,
        _ => PyDict::new(py),
    };
    if let Some(name) = &handler.ctx_name {
        kwargs.set_item(name.bind(py), make_ctx()?)?;
    }
    started();
    func.call((), Some(&kwargs))
}

struct PyHost(Arc<Inner>);

impl Host for PyHost {
    fn invoke(&self, call_: Invocation) -> BoxFuture<Result<Output, Failure>> {
        let inner = Arc::clone(&self.0);
        let Some(handler) = inner.handler(call_.kind, call_.handler) else {
            return Box::pin(async { Err(Failure::Raised("no such handler".into())) });
        };
        let Invocation {
            kind,
            handler: index,
            args,
            ctx,
        } = call_;
        if handler.is_async {
            return Box::pin(async move {
                let (tx, rx) = oneshot::channel();
                let guard = Python::attach(|py| -> Result<CancelGuard, Failure> {
                    let shim = &inner.shim;
                    let fail = |e: PyErr| failure(py, shim, e);
                    let coro = call(py, &inner, &handler, &args, &ctx, false).map_err(fail)?;
                    let done = Py::new(
                        py,
                        Done {
                            tx: Mutex::new(Some(tx)),
                            task: Mutex::new(None),
                            inner: Arc::clone(&inner),
                            kind,
                            index,
                            flags: handler.flags,
                        },
                    )
                    .map_err(fail)?;
                    let call_soon = shim.call_soon.as_ref().ok_or_else(|| {
                        Failure::Raised("an async handler needs an event loop".into())
                    })?;
                    call_soon
                        .bind(py)
                        .call1((shim.start.bind(py), coro, done.clone_ref(py)))
                        .map_err(fail)?;
                    // The coroutine is in the loop's queue, behind those of
                    // every request read before this one, and the loop
                    // starts them in that order: over stdio the next request
                    // may now be read (`stdioOrderedDispatch`).
                    tower_mcp_host::stdio_dispatched(ctx.request_id());
                    Ok(CancelGuard {
                        done: Some(done),
                        inner: Arc::clone(&inner),
                    })
                })?;
                let result = rx
                    .await
                    .unwrap_or_else(|_| Err(Failure::Raised("the event loop stopped".into())));
                guard.disarm();
                result
            });
        }
        let inline = handler.inline;
        let run = move || {
            Python::attach(|py| {
                let value = call(py, &inner, &handler, &args, &ctx, true)
                    .map_err(|e| failure(py, &inner.shim, e))?;
                output(py, &inner, kind, index, handler.flags, value)
            })
        };
        if inline {
            Box::pin(async move { run() })
        } else {
            Box::pin(async move {
                tokio::task::spawn_blocking(run)
                    .await
                    .unwrap_or_else(|e| Err(Failure::Raised(format!("handler panicked: {e}"))))
            })
        }
    }
}

/// Given to the loop with the coroutine. Called with the finished task.
#[pyclass(frozen, module = "tower_mcp._native")]
struct Done {
    tx: Mutex<Option<oneshot::Sender<Result<Output, Failure>>>>,
    task: Mutex<Option<Py<PyAny>>>,
    inner: Arc<Inner>,
    kind: Kind,
    index: u32,
    flags: u8,
}

#[pymethods]
impl Done {
    /// The loop stores the task here so a dropped request can cancel it.
    fn set_task(&self, task: Py<PyAny>) {
        *self.task.lock().unwrap() = Some(task);
    }

    fn cancel(&self, py: Python<'_>) {
        if let Some(task) = self.task.lock().unwrap().as_ref() {
            let _ = task.bind(py).call_method0("cancel");
        }
    }

    fn __call__(&self, py: Python<'_>, task: &Bound<'_, PyAny>) {
        let Some(tx) = self.tx.lock().unwrap().take() else {
            return;
        };
        let shim = &self.inner.shim;
        let result = (|| {
            if task
                .call_method0("cancelled")
                .and_then(|c| c.extract::<bool>())
                .unwrap_or(false)
            {
                return Err(Failure::Raised("cancelled".into()));
            }
            match task.call_method0("exception") {
                Ok(exc) if exc.is_none() => {
                    let value = task
                        .call_method0("result")
                        .map_err(|e| failure(py, shim, e))?;
                    output(py, &self.inner, self.kind, self.index, self.flags, value)
                }
                Ok(exc) => Err(failure(py, shim, PyErr::from_value(exc))),
                Err(e) => Err(failure(py, shim, e)),
            }
        })();
        let _ = tx.send(result);
    }
}

/// Cancels the asyncio task if the engine drops the request first.
struct CancelGuard {
    done: Option<Py<Done>>,
    inner: Arc<Inner>,
}

impl CancelGuard {
    fn disarm(mut self) {
        self.done = None;
    }
}

impl Drop for CancelGuard {
    fn drop(&mut self) {
        let Some(done) = self.done.take() else {
            return;
        };
        Python::attach(|py| {
            if let (Some(call_soon), Ok(cancel)) =
                (&self.inner.shim.call_soon, done.bind(py).getattr("cancel"))
            {
                let _ = call_soon.bind(py).call1((cancel,));
            }
        });
    }
}

// ---------------------------------------------------------------------------
// Context
// ---------------------------------------------------------------------------

/// The request context. The Python `Context` class wraps this.
#[pyclass(frozen, module = "tower_mcp._native")]
struct Ctx {
    ctx: RequestContext,
    inner: Arc<Inner>,
}

impl Ctx {
    fn args(&self, args: Option<&Bound<'_, PyAny>>) -> PyResult<Value> {
        match args {
            Some(args) => from_py(args, &self.inner.shim, 0),
            None => Ok(Value::Null),
        }
    }
}

#[pymethods]
impl Ctx {
    /// An operation that never waits. Returns its result.
    #[pyo3(signature = (name, args=None))]
    fn op<'py>(
        &self,
        py: Python<'py>,
        name: &str,
        args: Option<&Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let args = self.args(args)?;
        match ctx::ctx_op_sync(&self.ctx, name, &args) {
            Some(Ok(value)) => to_py(py, &value),
            Some(Err(f)) => Err(to_pyerr(py, &self.inner.shim, f)),
            None => Err(PyValueError::new_err(format!(
                "{name} waits for the client; await it or call it from a sync handler"
            ))),
        }
    }

    /// Report progress without building an arguments object.
    #[pyo3(signature = (progress, total=None, message=None))]
    fn progress(&self, progress: f64, total: Option<f64>, message: Option<&str>) {
        // FastMCP and the `mcp` SDK type both as `float`: an int is sent as `1.0`.
        let number = |value: f64| serde_json::Number::from_f64(value).unwrap_or(0.into());
        ctx::progress(&self.ctx, number(progress), total.map(number), message);
    }

    /// An operation that may wait, from a thread that is not the loop's:
    /// blocks this thread, with the interpreter lock released.
    #[pyo3(signature = (name, args=None))]
    fn op_blocking<'py>(
        &self,
        py: Python<'py>,
        name: &str,
        args: Option<&Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let args = self.args(args)?;
        let (ctx, runtime) = (self.ctx.clone(), self.inner.runtime.clone());
        let name = name.to_owned();
        let result = py.detach(move || {
            let work = async move { ctx::ctx_op(&ctx, &name, args).await };
            if tokio::runtime::Handle::try_current().is_ok() {
                tokio::task::block_in_place(|| runtime.block_on(work))
            } else {
                runtime.block_on(work)
            }
        });
        match result {
            Ok(value) => to_py(py, &value),
            Err(f) => Err(to_pyerr(py, &self.inner.shim, f)),
        }
    }

    /// An operation that may wait, from a coroutine: returns an asyncio future.
    #[pyo3(signature = (name, args=None))]
    fn op_async<'py>(
        &self,
        py: Python<'py>,
        name: &str,
        args: Option<&Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let args = self.args(args)?;
        let shim = &self.inner.shim;
        let (Some(create_future), Some(_)) = (&shim.create_future, &shim.call_soon) else {
            return Err(PyRuntimeError::new_err("no event loop is running"));
        };
        let future = create_future.bind(py).call0()?;
        let resolve = Py::new(
            py,
            Resolve {
                future: future.clone().unbind(),
            },
        )?;
        let (ctx, inner, name) = (self.ctx.clone(), Arc::clone(&self.inner), name.to_owned());
        self.inner.runtime.spawn(async move {
            let result = ctx::ctx_op(&ctx, &name, args).await;
            Python::attach(|py| {
                let shim = &inner.shim;
                let (ok, value) = match result {
                    Ok(value) => (true, to_py(py, &value).map(Bound::unbind)),
                    Err(f) => (false, Ok(to_pyerr(py, shim, f).into_value(py).into_any())),
                };
                if let (Some(call_soon), Ok(value)) = (&shim.call_soon, value) {
                    let _ = call_soon.bind(py).call1((resolve, ok, value));
                }
            });
        });
        Ok(future)
    }
}

/// Settles an asyncio future on its loop.
#[pyclass(frozen, module = "tower_mcp._native")]
struct Resolve {
    future: Py<PyAny>,
}

#[pymethods]
impl Resolve {
    fn __call__(&self, py: Python<'_>, ok: bool, value: Py<PyAny>) -> PyResult<()> {
        let future = self.future.bind(py);
        if future.call_method0("done")?.extract::<bool>()? {
            return Ok(());
        }
        future.call_method1(if ok { "set_result" } else { "set_exception" }, (value,))?;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Starting and stopping
// ---------------------------------------------------------------------------

/// A running server.
#[pyclass(frozen, module = "tower_mcp._native")]
struct ServerHandle {
    runtime: Mutex<Option<tokio::runtime::Runtime>>,
    shutdown: Arc<Notify>,
    finished: Arc<AtomicBool>,
    error: Arc<Mutex<Option<String>>>,
    inner: Arc<Inner>,
    dynamic: Option<Dynamic>,
    notifier: Notifier,
    #[pyo3(get)]
    port: u16,
    #[pyo3(get)]
    host: String,
}

#[pymethods]
impl ServerHandle {
    /// True once the transport has stopped.
    #[getter]
    fn finished(&self) -> bool {
        self.finished.load(Ordering::Acquire)
    }

    /// Block until the transport stops, letting Python signal handlers run.
    fn wait(&self, py: Python<'_>) -> PyResult<()> {
        while !self.finished.load(Ordering::Acquire) {
            py.detach(|| std::thread::sleep(Duration::from_millis(50)));
            py.check_signals()?;
        }
        match self.error.lock().unwrap().take() {
            Some(message) => Err(PyRuntimeError::new_err(message)),
            None => Ok(()),
        }
    }

    /// Register a tool (`kind` 0), resource (1), template (2) or prompt (3)
    /// while serving. `spec` is the same object as in the server spec, without
    /// `handler`; `handler` is `(func, is_async, wrapped, ctx_name, inline)`.
    /// Returns the handler's number.
    fn add(&self, kind: u8, spec: &Bound<'_, PyAny>, handler: &Bound<'_, PyAny>) -> PyResult<u32> {
        let (kind, op) = match kind {
            0 => (Kind::Tool, "add_tool"),
            1 => (Kind::Resource, "add_resource"),
            2 => (Kind::Template, "add_template"),
            3 => (Kind::Prompt, "add_prompt"),
            _ => return Err(PyValueError::new_err("unknown kind")),
        };
        let dynamic = self.dynamic()?;
        let mut spec = from_py(spec, &self.inner.shim, 0)?;
        self.inner.add(kind, handler_from(handler)?, |index| {
            spec["handler"] = Value::from(index);
            dynamic
                .apply(op, spec)
                .map(drop)
                .map_err(|e| PyValueError::new_err(e.to_string()))
        })
    }

    /// Unregister by name (tools, prompts), URI (resources) or URI template.
    /// Returns whether it was registered.
    fn remove(&self, kind: u8, key: &str) -> PyResult<bool> {
        let op = match kind {
            0 => "remove_tool",
            1 => "remove_resource",
            2 => "remove_template",
            3 => "remove_prompt",
            _ => return Err(PyValueError::new_err("unknown kind")),
        };
        let removed = self
            .dynamic()?
            .apply(op, Value::from(key))
            .map_err(|e| PyValueError::new_err(e.to_string()))?;
        Ok(removed.as_bool().unwrap_or(false))
    }

    /// Send a notification that no request caused. Returns whether a
    /// transport took it.
    #[pyo3(signature = (name, args=None))]
    fn notify(
        &self,
        py: Python<'_>,
        name: &str,
        args: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<bool> {
        let args = match args {
            Some(args) => from_py(args, &self.inner.shim, 0)?,
            None => Value::Null,
        };
        match self.notifier.notify(name, &args) {
            Ok(sent) => Ok(sent.as_bool().unwrap_or(false)),
            Err(f) => Err(to_pyerr(py, &self.inner.shim, f)),
        }
    }

    /// Stop serving and release the engine's threads.
    fn stop(&self, py: Python<'_>) {
        self.shutdown.notify_one();
        let runtime = self.runtime.lock().unwrap().take();
        if let Some(runtime) = runtime {
            py.detach(|| runtime.shutdown_timeout(Duration::from_secs(2)));
        }
        self.finished.store(true, Ordering::Release);
    }
}

impl ServerHandle {
    fn dynamic(&self) -> PyResult<&Dynamic> {
        self.dynamic.as_ref().ok_or_else(|| {
            PyRuntimeError::new_err(
                "this server was not created with dynamic=True, so nothing can be \
                 added or removed while it runs",
            )
        })
    }
}

fn handler_from(item: &Bound<'_, PyAny>) -> PyResult<Handler> {
    // `(func, is_async, wrapped, ctx_name, inline)`, optionally followed by `flags`.
    Ok(Handler {
        func: item.get_item(0)?.unbind(),
        is_async: item.get_item(1)?.extract()?,
        wrapped: item.get_item(2)?.extract()?,
        ctx_name: item.get_item(3)?.extract()?,
        inline: item.get_item(4)?.extract()?,
        flags: match item.len()? {
            0..=5 => 0,
            _ => item.get_item(5)?.extract()?,
        },
    })
}

fn handlers(list: &Bound<'_, PyAny>) -> PyResult<Vec<Arc<Handler>>> {
    let mut table = Vec::new();
    for item in list.try_iter()? {
        table.push(Arc::new(handler_from(&item?)?));
    }
    Ok(table)
}

/// Start serving. Returns at once; the engine runs on its own threads.
///
/// `tables` is `(tools, resources, templates, prompts, completions)`, each a
/// list of `(func, is_async, wrapped, ctx_name, inline)`.
#[pyfunction]
#[pyo3(signature = (spec, tables, shim, transport, workers=None, event_loop=None, on_exit=None))]
#[allow(clippy::too_many_arguments)]
fn start(
    py: Python<'_>,
    spec: &str,
    tables: &Bound<'_, PyTuple>,
    shim: &Bound<'_, PyAny>,
    transport: &str,
    workers: Option<usize>,
    event_loop: Option<&Bound<'_, PyAny>>,
    on_exit: Option<Py<PyAny>>,
) -> PyResult<ServerHandle> {
    let spec: ServerSpec =
        serde_json::from_str(spec).map_err(|e| PyValueError::new_err(format!("bad spec: {e}")))?;
    let workers = workers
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
        .map_err(|e| PyRuntimeError::new_err(e.to_string()))?;

    let attr = |name: &str| shim.getattr(name).map(Bound::unbind);
    let loop_attr = |name: &str| -> PyResult<Option<Py<PyAny>>> {
        event_loop
            .map(|l| l.getattr(name).map(Bound::unbind))
            .transpose()
    };
    let inner = Arc::new(Inner {
        tools: handlers(&tables.get_item(0)?)?,
        resources: handlers(&tables.get_item(1)?)?,
        templates: handlers(&tables.get_item(2)?)?,
        prompts: handlers(&tables.get_item(3)?)?,
        completions: handlers(&tables.get_item(4)?)?,
        added: RwLock::default(),
        shim: Shim {
            jsonable: attr("_tm_jsonable")?,
            convert: attr("_tm_convert")?,
            context: attr("_tm_context")?,
            error: attr("_tm_error")?,
            start: attr("_tm_start")?,
            mcp_error: attr("_tm_mcp_error")?,
            call_soon: loop_attr("call_soon_threadsafe")?,
            create_future: loop_attr("create_future")?,
        },
        runtime: runtime.handle().clone(),
    });

    let server = Server::build(spec.clone(), Arc::new(PyHost(Arc::clone(&inner))))
        .map_err(|e| PyValueError::new_err(e.to_string()))?;
    let (dynamic, notifier) = (server.dynamic(), server.notifier());
    let shutdown = Arc::new(Notify::new());
    let finished = Arc::new(AtomicBool::new(false));
    let error = Arc::new(Mutex::new(None));

    let report = {
        let (finished, error) = (Arc::clone(&finished), Arc::clone(&error));
        move |result: Result<(), tower_mcp_host::BuildError>| {
            if let Err(e) = result {
                *error.lock().unwrap() = Some(e.to_string());
            }
            finished.store(true, Ordering::Release);
            if let Some(on_exit) = on_exit {
                Python::attach(|py| {
                    let _ = on_exit.bind(py).call0();
                });
            }
        }
    };

    let (host, port) = match transport {
        "http" | "streamable-http" | "streamable_http" => {
            let listener = py
                .detach(|| runtime.block_on(server.bind()))
                .map_err(|e| PyRuntimeError::new_err(e.to_string()))?;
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
            (spec.http.host.clone(), port)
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
            (String::new(), 0)
        }
        other => {
            return Err(PyValueError::new_err(format!(
                "unknown transport {other:?}; use \"http\" or \"stdio\""
            )));
        }
    };

    Ok(ServerHandle {
        runtime: Mutex::new(Some(runtime)),
        shutdown,
        finished,
        error,
        inner,
        dynamic,
        notifier,
        port,
        host,
    })
}

#[pymodule]
fn _native(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(start, m)?)?;
    m.add_class::<Raw>()?;
    m.add_class::<InputRequired>()?;
    m.add_class::<Ctx>()?;
    m.add_class::<ServerHandle>()?;
    m.add("ENGINE_VERSION", "0.31.1")?;
    Ok(())
}
