//! Load client for the bindings benchmarks.
//!
//! It is written in Rust on bare `hyper` connections so that it is never the
//! limit of a measurement: every worker owns one keep-alive HTTP/1.1
//! connection and one MCP session, and every reply is parsed and checked.
//!
//! ```text
//! tm-load http  --url http://127.0.0.1:8200/mcp [--concurrency 32] [--duration 10]
//!               [--warmup 1] [--profile echo|mixed] [--protocol 2025-11-25] [--threads 2]
//! tm-load stdio [--calls 3000] -- <server command...>
//! tm-load ready --url <url> [--runs 5] [--timeout 30] [-- <server command...>]
//! ```
//!
//! Each command prints one JSON object on stdout.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use bytes::Bytes;
use http_body_util::{BodyExt, Empty, Full};
use hyper::client::conn::http1::{self, SendRequest};
use hyper::header::{ACCEPT, CONTENT_TYPE, HOST, HeaderValue};
use hyper::{Method, Request, StatusCode};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use tokio::net::TcpStream;

type Res<T> = Result<T, String>;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

// ---------------------------------------------------------------------------
// Arguments
// ---------------------------------------------------------------------------

struct Args {
    flags: Vec<(String, String)>,
    command: Vec<String>,
}

impl Args {
    fn parse(raw: &[String]) -> Res<Self> {
        let (mut flags, mut command) = (Vec::new(), Vec::new());
        let mut it = raw.iter();
        while let Some(arg) = it.next() {
            if arg == "--" {
                command = it.cloned().collect();
                break;
            }
            let name = arg
                .strip_prefix("--")
                .ok_or_else(|| format!("unexpected argument {arg:?}"))?;
            let value = it.next().ok_or_else(|| format!("--{name} needs a value"))?;
            flags.push((name.to_owned(), value.clone()));
        }
        Ok(Self { flags, command })
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.flags
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    fn num<T: std::str::FromStr>(&self, name: &str, default: T) -> Res<T> {
        match self.get(name) {
            Some(v) => v.parse().map_err(|_| format!("--{name}: bad value {v:?}")),
            None => Ok(default),
        }
    }
}

// ---------------------------------------------------------------------------
// One MCP session on one connection
// ---------------------------------------------------------------------------

struct Target {
    addr: String,
    host: HeaderValue,
    path: String,
}

impl Target {
    fn parse(url: &str) -> Res<Self> {
        let rest = url
            .strip_prefix("http://")
            .ok_or("only http:// URLs are supported")?;
        let (addr, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, "/"),
        };
        Ok(Self {
            addr: addr.to_owned(),
            host: HeaderValue::from_str(addr).map_err(|e| e.to_string())?,
            path: path.to_owned(),
        })
    }
}

struct Reply {
    status: StatusCode,
    sse: bool,
    body: Bytes,
}

impl Reply {
    /// The JSON-RPC messages in the body, whichever way the server framed them.
    fn messages(&self) -> Vec<Value> {
        if !self.sse {
            return serde_json::from_slice(&self.body).into_iter().collect();
        }
        self.body
            .split(|b| *b == b'\n')
            .filter_map(|line| line.strip_prefix(b"data:"))
            .filter_map(|data| serde_json::from_slice(data.trim_ascii()).ok())
            .collect()
    }
}

struct Session {
    target: Arc<Target>,
    sender: SendRequest<Full<Bytes>>,
    session_id: Option<HeaderValue>,
    protocol: Option<HeaderValue>,
    next_id: u64,
}

async fn open<B>(target: &Target) -> Res<SendRequest<B>>
where
    B: hyper::body::Body + Send + 'static,
    B::Data: Send,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let stream = TcpStream::connect(&target.addr)
        .await
        .map_err(|e| format!("connect: {e}"))?;
    stream.set_nodelay(true).ok();
    let (sender, conn) = http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|e| format!("handshake: {e}"))?;
    tokio::spawn(conn);
    Ok(sender)
}

impl Session {
    async fn connect(target: &Arc<Target>) -> Res<Self> {
        Ok(Self {
            target: Arc::clone(target),
            sender: open(target).await?,
            session_id: None,
            protocol: None,
            next_id: 1,
        })
    }

    fn request<B>(&self, method: Method, accept: &'static str, body: B) -> Request<B> {
        let mut b = Request::builder()
            .method(method)
            .uri(self.target.path.as_str())
            .header(HOST, &self.target.host)
            .header(ACCEPT, accept);
        if let Some(id) = &self.session_id {
            b = b.header("mcp-session-id", id);
        }
        if let Some(version) = &self.protocol {
            b = b.header("mcp-protocol-version", version);
        }
        b.body(body).expect("static request parts")
    }

    async fn post(&mut self, body: String) -> Res<Reply> {
        let mut request = self.request(
            Method::POST,
            "application/json, text/event-stream",
            Full::new(Bytes::from(body)),
        );
        request
            .headers_mut()
            .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        let exchange = async {
            // The connection is ready again only once the previous body is done.
            self.sender
                .ready()
                .await
                .map_err(|e| format!("send: {e}"))?;
            let response = self
                .sender
                .send_request(request)
                .await
                .map_err(|e| format!("send: {e}"))?;
            let status = response.status();
            let sse = response
                .headers()
                .get(CONTENT_TYPE)
                .is_some_and(|v| v.as_bytes().starts_with(b"text/event-stream"));
            if self.session_id.is_none() {
                self.session_id = response.headers().get("mcp-session-id").cloned();
            }
            // A POST's event stream ends once the response has been sent, so
            // reading to the end of the body is reading the whole exchange.
            let body = response
                .into_body()
                .collect()
                .await
                .map_err(|e| format!("body: {e}"))?
                .to_bytes();
            Ok(Reply { status, sse, body })
        };
        tokio::time::timeout(REQUEST_TIMEOUT, exchange)
            .await
            .map_err(|_| "timed out".to_owned())?
    }

    /// Send a request and return its response's `result`, plus how many
    /// progress notifications arrived on the same stream.
    async fn call(&mut self, id: u64, body: String) -> Res<(Value, u64)> {
        let reply = self.post(body).await?;
        if reply.status != StatusCode::OK {
            let text = String::from_utf8_lossy(&reply.body);
            return Err(format!("HTTP {}: {:.200}", reply.status, text));
        }
        let (mut result, mut progress) = (None, 0);
        for mut message in reply.messages() {
            if message.get("id").and_then(Value::as_u64) == Some(id) {
                if let Some(error) = message.get("error") {
                    return Err(format!("JSON-RPC error: {error}"));
                }
                result = message.get_mut("result").map(Value::take);
            } else if message.get("method").and_then(Value::as_str)
                == Some("notifications/progress")
            {
                progress += 1;
            }
        }
        result
            .map(|r| (r, progress))
            .ok_or_else(|| "no response for the request id".to_owned())
    }

    async fn rpc(&mut self, method: &str, params: Value) -> Res<(Value, u64)> {
        let id = self.next_id;
        self.next_id += 1;
        let body = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        self.call(id, body.to_string()).await
    }

    async fn initialize(&mut self, protocol: &str) -> Res<Value> {
        let params = json!({
            "protocolVersion": protocol,
            "capabilities": {},
            "clientInfo": {"name": "tm-load", "version": env!("CARGO_PKG_VERSION")},
        });
        let (result, _) = self.rpc("initialize", params).await?;
        let negotiated = result
            .get("protocolVersion")
            .and_then(Value::as_str)
            .ok_or("initialize result has no protocolVersion")?;
        self.protocol = Some(HeaderValue::from_str(negotiated).map_err(|e| e.to_string())?);
        let reply = self
            .post(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#.to_owned())
            .await?;
        if !reply.status.is_success() {
            return Err(format!("notifications/initialized: HTTP {}", reply.status));
        }
        Ok(result)
    }

    async fn echo(&mut self) -> Res<()> {
        let id = self.next_id;
        self.next_id += 1;
        let body = format!(
            r#"{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{"name":"echo","arguments":{{"text":"hello"}}}}}}"#
        );
        let (result, _) = self.call(id, body).await?;
        expect_text(&result, "hello")
    }
}

fn expect_text(result: &Value, want: &str) -> Res<()> {
    if result.get("isError").and_then(Value::as_bool) == Some(true) {
        return Err(format!("tool error: {result}"));
    }
    match result.pointer("/content/0/text").and_then(Value::as_str) {
        Some(text) if text == want => Ok(()),
        _ => Err(format!("mismatch: wanted {want:?}, got {result}")),
    }
}

// ---------------------------------------------------------------------------
// The mixed profile
// ---------------------------------------------------------------------------

const OPS: [&str; 5] = [
    "tools/call echo",
    "tools/list",
    "resources/read",
    "resources/read (template)",
    "tools/call slow (progress)",
];
/// One cycle of the mixed profile, by index into [`OPS`].
const CYCLE: [usize; 10] = [0, 1, 0, 2, 0, 3, 1, 0, 2, 4];
const SLOW_STEPS: u64 = 3;

async fn mixed_op(session: &mut Session, op: usize, progress: &AtomicU64) -> Res<()> {
    match op {
        0 => session.echo().await,
        1 => {
            let (result, _) = session.rpc("tools/list", json!({})).await?;
            let found = result
                .get("tools")
                .and_then(Value::as_array)
                .is_some_and(|tools| tools.iter().any(|t| t["name"] == "echo"));
            found
                .then_some(())
                .ok_or(format!("no echo tool in {result}"))
        }
        2 | 3 => {
            let (uri, want) = if op == 2 {
                ("config://app", "debug")
            } else {
                ("users://42/profile", "profile of 42")
            };
            let (result, _) = session.rpc("resources/read", json!({"uri": uri})).await?;
            match result.pointer("/contents/0/text").and_then(Value::as_str) {
                Some(text) if text.contains(want) => Ok(()),
                _ => Err(format!("mismatch reading {uri}: {result}")),
            }
        }
        _ => {
            let token = format!("p{}", session.next_id);
            let params = json!({
                "name": "slow",
                "arguments": {"steps": SLOW_STEPS},
                "_meta": {"progressToken": token},
            });
            let (result, seen) = session.rpc("tools/call", params).await?;
            progress.fetch_add(seen, Ordering::Relaxed);
            expect_text(&result, &format!("done {SLOW_STEPS}"))
        }
    }
}

/// Hold the session's standalone event stream open on a second connection,
/// counting what arrives on it. Returns once the server ends the stream.
async fn listen(
    target: Arc<Target>,
    template: Request<Empty<Bytes>>,
    open_streams: Arc<AtomicU64>,
    progress: Arc<AtomicU64>,
) {
    let Ok(mut sender) = open::<Empty<Bytes>>(&target).await else {
        return;
    };
    let Ok(response) = sender.send_request(template).await else {
        return;
    };
    if response.status() != StatusCode::OK {
        return;
    }
    open_streams.fetch_add(1, Ordering::Relaxed);
    let mut body = response.into_body();
    while let Some(Ok(frame)) = body.frame().await {
        if let Some(data) = frame.data_ref() {
            let needle = b"notifications/progress";
            let hits = data.windows(needle.len()).filter(|w| w == needle).count();
            progress.fetch_add(hits as u64, Ordering::Relaxed);
        }
    }
    open_streams.fetch_sub(1, Ordering::Relaxed);
}

// ---------------------------------------------------------------------------
// http
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Tally {
    /// Latencies in microseconds, one list per operation.
    latencies: Vec<Vec<u32>>,
    errors: u64,
    samples: Vec<String>,
}

fn percentile(sorted: &[u32], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let rank = ((sorted.len() as f64) * p).ceil() as usize;
    f64::from(sorted[rank.clamp(1, sorted.len()) - 1]) / 1000.0
}

fn summary(latencies: &mut [u32], seconds: f64) -> Value {
    latencies.sort_unstable();
    let mean = latencies.iter().map(|v| f64::from(*v)).sum::<f64>()
        / (latencies.len().max(1) as f64)
        / 1000.0;
    json!({
        "requests": latencies.len(),
        "req_per_s": (latencies.len() as f64 / seconds * 10.0).round() / 10.0,
        "mean_ms": (mean * 1000.0).round() / 1000.0,
        "p50_ms": percentile(latencies, 0.50),
        "p90_ms": percentile(latencies, 0.90),
        "p99_ms": percentile(latencies, 0.99),
        "max_ms": percentile(latencies, 1.0),
    })
}

async fn http(args: &Args) -> Res<Value> {
    let url = args.get("url").ok_or("--url is required")?;
    let target = Arc::new(Target::parse(url)?);
    let concurrency: usize = args.num("concurrency", 32)?;
    let duration = Duration::from_secs_f64(args.num("duration", 10.0)?);
    let warmup = Duration::from_secs_f64(args.num("warmup", 1.0)?);
    let protocol = args.get("protocol").unwrap_or("2025-11-25").to_owned();
    let profile = args.get("profile").unwrap_or("echo").to_owned();
    let mixed = match profile.as_str() {
        "echo" => false,
        "mixed" => true,
        other => return Err(format!("unknown profile {other:?}")),
    };

    // Every session is up before the clock starts.
    let mut sessions = Vec::with_capacity(concurrency);
    let mut negotiated = Value::Null;
    for _ in 0..concurrency {
        let mut session = Session::connect(&target).await?;
        let result = session.initialize(&protocol).await?;
        negotiated = result["protocolVersion"].clone();
        sessions.push(session);
    }

    let open_streams = Arc::new(AtomicU64::new(0));
    let stream_progress = Arc::new(AtomicU64::new(0));
    let inline_progress = Arc::new(AtomicU64::new(0));
    let mut listeners = Vec::new();
    if mixed {
        for session in &sessions {
            let request = session.request(Method::GET, "text/event-stream", Empty::new());
            listeners.push(tokio::spawn(listen(
                Arc::clone(&target),
                request,
                Arc::clone(&open_streams),
                Arc::clone(&stream_progress),
            )));
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let streams_at_start = open_streams.load(Ordering::Relaxed);

    let measure_from = Instant::now() + warmup;
    let measure_to = measure_from + duration;
    let mut workers = Vec::with_capacity(concurrency);
    for (index, mut session) in sessions.into_iter().enumerate() {
        let inline_progress = Arc::clone(&inline_progress);
        workers.push(tokio::spawn(async move {
            let mut tally = Tally {
                latencies: vec![Vec::new(); OPS.len()],
                ..Tally::default()
            };
            // Workers start at different points of the cycle.
            let mut step = index;
            loop {
                let op = if mixed { CYCLE[step % CYCLE.len()] } else { 0 };
                step += 1;
                let started = Instant::now();
                if started >= measure_to {
                    break;
                }
                let outcome = if mixed {
                    mixed_op(&mut session, op, &inline_progress).await
                } else {
                    session.echo().await
                };
                if started < measure_from {
                    continue;
                }
                match outcome {
                    Ok(()) => tally.latencies[op].push(started.elapsed().as_micros() as u32),
                    Err(e) => {
                        tally.errors += 1;
                        if tally.samples.len() < 3 {
                            tally.samples.push(e.clone());
                        }
                        // A dead connection would otherwise spin.
                        if e.starts_with("send:") {
                            break;
                        }
                    }
                }
            }
            tally
        }));
    }

    let mut total = Tally {
        latencies: vec![Vec::new(); OPS.len()],
        ..Tally::default()
    };
    for worker in workers {
        let tally = worker.await.map_err(|e| e.to_string())?;
        for (all, own) in total.latencies.iter_mut().zip(tally.latencies) {
            all.extend(own);
        }
        total.errors += tally.errors;
        total.samples.extend(tally.samples);
    }
    total.samples.truncate(5);
    let streams_at_end = open_streams.load(Ordering::Relaxed);
    for listener in listeners {
        listener.abort();
    }

    let seconds = duration.as_secs_f64();
    let mut all: Vec<u32> = total.latencies.iter().flatten().copied().collect();
    let mut out = summary(&mut all, seconds);
    let extra = json!({
        "profile": profile,
        "concurrency": concurrency,
        "duration_s": seconds,
        "warmup_s": warmup.as_secs_f64(),
        "protocol": negotiated,
        "errors": total.errors,
        "error_samples": total.samples,
    });
    out.as_object_mut()
        .expect("summary is an object")
        .extend(extra.as_object().expect("object").clone());
    if mixed {
        let ops: serde_json::Map<String, Value> = OPS
            .iter()
            .zip(total.latencies.iter_mut())
            .map(|(name, latencies)| ((*name).to_owned(), summary(latencies, seconds)))
            .collect();
        let slow_calls = total.latencies[4].len() as u64;
        out["ops"] = Value::Object(ops);
        out["sse_streams_open_at_start"] = json!(streams_at_start);
        out["sse_streams_open_at_end"] = json!(streams_at_end);
        // Includes the warm-up's calls, so it can exceed the expected count.
        out["progress_on_post_stream"] = json!(inline_progress.load(Ordering::Relaxed));
        out["progress_on_get_stream"] = json!(stream_progress.load(Ordering::Relaxed));
        out["progress_expected_min"] = json!(slow_calls * SLOW_STEPS);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// stdio
// ---------------------------------------------------------------------------

fn stdio(args: &Args) -> Res<Value> {
    let calls: u64 = args.num("calls", 3000)?;
    let (program, rest) = args
        .command
        .split_first()
        .ok_or("give the server command after --")?;
    let spawned = Instant::now();
    let mut child = Command::new(program)
        .args(rest)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("spawn {program}: {e}"))?;
    let mut stdin = child.stdin.take().expect("piped stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("piped stdout"));

    let mut line = String::new();
    let mut exchange = |id: u64, body: &str| -> Res<Value> {
        stdin
            .write_all(body.as_bytes())
            .and_then(|()| stdin.write_all(b"\n"))
            .and_then(|()| stdin.flush())
            .map_err(|e| format!("write: {e}"))?;
        loop {
            line.clear();
            if stdout
                .read_line(&mut line)
                .map_err(|e| format!("read: {e}"))?
                == 0
            {
                return Err("the server closed stdout".into());
            }
            let Ok(mut message) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if message.get("id").and_then(Value::as_u64) != Some(id) {
                continue;
            }
            if let Some(error) = message.get("error") {
                return Err(format!("JSON-RPC error: {error}"));
            }
            return Ok(message["result"].take());
        }
    };

    let run = (|| -> Res<Value> {
        let init = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
            "protocolVersion": "2025-11-25", "capabilities": {},
            "clientInfo": {"name": "tm-load", "version": env!("CARGO_PKG_VERSION")}}});
        let result = exchange(0, &init.to_string())?;
        let ready_ms = spawned.elapsed().as_secs_f64() * 1000.0;
        // A notification has no reply; the next exchange carries it along.
        let mut pending = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#.to_owned();
        pending.push('\n');

        let (mut latencies, mut errors, mut samples) =
            (Vec::with_capacity(calls as usize), 0u64, Vec::new());
        let started = Instant::now();
        for id in 1..=calls {
            let body = format!(
                r#"{pending}{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{"name":"echo","arguments":{{"text":"hello"}}}}}}"#
            );
            pending.clear();
            let sent = Instant::now();
            match exchange(id, &body).and_then(|r| expect_text(&r, "hello")) {
                Ok(()) => latencies.push(sent.elapsed().as_micros() as u32),
                Err(e) => {
                    errors += 1;
                    if samples.len() < 3 {
                        samples.push(e.clone());
                    }
                    if e.contains("closed stdout") || e.starts_with("write:") {
                        break;
                    }
                }
            }
        }
        let seconds = started.elapsed().as_secs_f64();
        let mut out = summary(&mut latencies, seconds);
        out["calls"] = json!(calls);
        out["errors"] = json!(errors);
        out["error_samples"] = json!(samples);
        out["protocol"] = result["protocolVersion"].clone();
        out["spawn_to_initialized_ms"] = json!((ready_ms * 100.0).round() / 100.0);
        Ok(out)
    })();
    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
    run
}

// ---------------------------------------------------------------------------
// ready
// ---------------------------------------------------------------------------

/// Time from spawning the server until it has answered `initialize`.
async fn ready(args: &Args) -> Res<Value> {
    let url = args.get("url").ok_or("--url is required")?;
    let target = Arc::new(Target::parse(url)?);
    let runs: usize = args.num("runs", if args.command.is_empty() { 1 } else { 5 })?;
    let timeout = Duration::from_secs_f64(args.num("timeout", 30.0)?);
    let protocol = args.get("protocol").unwrap_or("2025-11-25");

    let (mut accept_ms, mut ready_ms) = (Vec::new(), Vec::new());
    for _ in 0..runs {
        let started = Instant::now();
        let mut child = match args.command.split_first() {
            Some((program, rest)) => Some(
                Command::new(program)
                    .args(rest)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .map_err(|e| format!("spawn {program}: {e}"))?,
            ),
            None => None,
        };
        let mut accepted = None;
        let outcome = loop {
            if started.elapsed() > timeout {
                break Err("timed out waiting for the server".to_owned());
            }
            if let Some(child) = child.as_mut()
                && let Ok(Some(status)) = child.try_wait()
            {
                break Err(format!("the server exited early: {status}"));
            }
            let Ok(mut session) = Session::connect(&target).await else {
                tokio::time::sleep(Duration::from_millis(1)).await;
                continue;
            };
            accepted.get_or_insert(started.elapsed());
            // A listener can accept before the application behind it is up.
            match tokio::time::timeout(Duration::from_secs(5), session.initialize(protocol)).await {
                Ok(Ok(_)) => break Ok(started.elapsed()),
                _ => tokio::time::sleep(Duration::from_millis(1)).await,
            }
        };
        if let Some(mut child) = child {
            let _ = child.kill();
            let _ = child.wait();
            // Let the port go before the next start.
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let elapsed = outcome?;
        ready_ms.push(elapsed.as_secs_f64() * 1000.0);
        accept_ms.push(accepted.unwrap_or(elapsed).as_secs_f64() * 1000.0);
    }
    let median = |values: &[f64]| {
        let mut sorted = values.to_vec();
        sorted.sort_by(f64::total_cmp);
        (sorted[sorted.len() / 2] * 100.0).round() / 100.0
    };
    let round = |values: &[f64]| -> Vec<f64> {
        values.iter().map(|v| (v * 100.0).round() / 100.0).collect()
    };
    Ok(json!({
        "runs": runs,
        "ready_ms_median": median(&ready_ms),
        "ready_ms": round(&ready_ms),
        "accept_ms_median": median(&accept_ms),
        "accept_ms": round(&accept_ms),
    }))
}

fn main() {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let outcome = (|| -> Res<Value> {
        let (command, rest) = raw
            .split_first()
            .ok_or("usage: tm-load http|stdio|ready [options]")?;
        let args = Args::parse(rest)?;
        if command == "stdio" {
            return stdio(&args);
        }
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(args.num("threads", 2)?)
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        match command.as_str() {
            "http" => runtime.block_on(http(&args)),
            "ready" => runtime.block_on(ready(&args)),
            other => Err(format!("unknown command {other:?}")),
        }
    })();
    match outcome {
        Ok(value) => println!("{value}"),
        Err(message) => {
            println!("{}", json!({"error": message}));
            std::process::exit(1);
        }
    }
}
