//! Opt-in transport for the existing Vercel bridge.
//!
//! Pull mode (preferred): the device registers with the relay and polls it over
//! HTTPS (outbound only). Each queued MCP request is run through the local MCP
//! server and its answer is posted back. No public tunnel service is involved;
//! the public LocalTunnel hosts are frequently down.
//!
//! LocalTunnel mode (fallback, only when the relay does not know pull mode): the
//! HTTPS provider terminates TLS and its reverse TCP hop is NOT end-to-end
//! encrypted.
//!
//! Either way only this connection accepts its random, per-allocation token.
#![cfg_attr(not(target_os = "android"), allow(dead_code, unused_imports))]
use super::{policy, server, settings};
#[cfg(target_os = "android")]
use super::Mcp;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc::Sender,
    Arc, Mutex,
};
use std::time::Duration;

#[cfg(target_os = "android")]
pub const ORIGIN: &str = policy::OWNED_GATEWAY_ORIGIN;
#[cfg(target_os = "android")]
const REGISTER: &str = "https://rustudio-seven.vercel.app/api/register";

struct Worker {
    stop: AtomicBool,
    socket: Mutex<Option<TcpStream>>,
    status: Mutex<String>,
}
#[cfg(target_os = "android")]
pub struct Gateway {
    worker: Arc<Worker>,
    code_hash: blake3::Hash,
    port: u16,
}
#[cfg(target_os = "android")]
impl Gateway {
    pub fn status(&self) -> String {
        self.worker.status.lock().unwrap().clone()
    }
}
#[cfg(target_os = "android")]
impl Drop for Gateway {
    fn drop(&mut self) {
        self.worker.stop.store(true, Ordering::Release);
        if let Some(socket) = self.worker.socket.lock().unwrap().take() {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }
}
#[cfg(target_os = "android")]
impl Mcp {
    pub(super) fn sync_gateway(&mut self) {
        let code = &self.settings.gateway_code;
        if !self.settings.gateway_enabled
            || !self.wanted()
            || self.error.is_some()
            || !self.settings.require_token
            || !policy::valid_code(code)
            || self.runtime.taken
            || self.server.is_none()
        {
            self.gateway = None;
            return;
        }
        let server = self.server.as_ref().unwrap();
        let port = server.port;
        let code_hash = blake3::hash(code.as_bytes());
        if self
            .gateway
            .as_ref()
            .is_some_and(|g| g.port == port && g.code_hash == code_hash)
        {
            return;
        }
        self.gateway = None;
        let worker = Arc::new(Worker {
            stop: AtomicBool::new(false),
            socket: Mutex::new(None),
            status: Mutex::new("Connecting".into()),
        });
        let w = worker.clone();
        let code = code.clone();
        let tx = server.tunnel_tx.clone();
        let shared = server.shared.clone();
        if std::thread::Builder::new()
            .name("mcp-permanent".into())
            .spawn(move || {
                w.run(REGISTER.to_string(), code, tx, shared);
            })
            .is_err()
        {
            *worker.status.lock().unwrap() = "Could not start network worker".into();
        }
        self.gateway = Some(Gateway {
            worker,
            port,
            code_hash,
        });
    }
}

fn read(mut response: ureq::http::Response<ureq::Body>) -> Option<Value> {
    if !response.status().is_success() {
        return None;
    }
    let data = response
        .body_mut()
        .with_config()
        .limit(16384)
        .read_to_vec()
        .ok()?;
    serde_json::from_slice(&data).ok()
}
fn allocate(agent: &ureq::Agent, provider: &str) -> Option<(String, TcpStream)> {
    let response = read(agent.get(format!("https://{provider}/?new")).call().ok()?)?;
    let url = response["url"].as_str()?.trim_end_matches('/');
    if !policy::valid_endpoint(url) {
        return None;
    }
    let port = u16::try_from(response["port"].as_u64()?).ok()?;
    if port < 1024 {
        return None;
    }
    for addr in (provider, port).to_socket_addrs().ok()?.take(3) {
        if let Ok(socket) = TcpStream::connect_timeout(&addr, Duration::from_secs(6)) {
            return Some((format!("{url}/mcp"), socket));
        }
    }
    None
}
/// What the relay said to a pull-mode registration.
enum Registration {
    Accepted,
    /// The relay answered but refused (an older relay without pull mode, or a bad code).
    Refused,
    Unreachable,
}

/// The relay's agent endpoint, derived from the registration URL (never taken from a reply).
fn agent_url(register: &str, code: &str) -> String {
    format!("{}/api/agent/{code}", register.trim_end_matches("/api/register"))
}

const MAX_BODY: usize = 8 * 1024 * 1024;
const MAX_INFLIGHT: usize = 8;
/// Headers the relay may hand to the local MCP server; anything else (an
/// Authorization or Origin from the internet in particular) is dropped.
const TO_LOCAL: [&str; 4] = ["content-type", "accept", "mcp-session-id", "mcp-protocol-version"];
const FROM_LOCAL: [&str; 6] = ["content-type", "mcp-session-id", "mcp-protocol-version", "cache-control", "allow", "www-authenticate"];

struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

fn local_error(status: u16, message: &str) -> Reply {
    Reply { status, headers: vec![("content-type".into(), "application/json".into())], body: json!({"error": message}).to_string() }
}

/// Runs one relayed request through the local MCP server, exactly as a tunnelled
/// connection would: a loopback socket, `server::connection`, this connection's token.
fn local_call(
    worker: &Arc<Worker>,
    tx: &Sender<server::Job>,
    shared: &Arc<Mutex<server::Shared>>,
    token: &str,
    method: &str,
    headers: &serde_json::Map<String, Value>,
    body: &str,
) -> Reply {
    if !matches!(method, "POST" | "DELETE" | "GET") {
        return local_error(405, "method not allowed");
    }
    if body.len() > MAX_BODY {
        return local_error(413, "request too large");
    }
    let Ok(listener) = TcpListener::bind(("127.0.0.1", 0)) else { return local_error(503, "no local endpoint") };
    let Ok(addr) = listener.local_addr() else { return local_error(503, "no local endpoint") };
    let Ok(mut client) = TcpStream::connect_timeout(&addr, Duration::from_secs(3)) else { return local_error(503, "no local endpoint") };
    let Ok((serving, _)) = listener.accept() else { return local_error(503, "no local endpoint") };
    drop(listener);
    {
        let (w, tx, shared, token) = (worker.clone(), tx.clone(), shared.clone(), token.to_string());
        if std::thread::Builder::new().name("mcp-pull-conn".into()).spawn(move || server::connection(serving, &tx, &shared, &w.stop, Some(&token))).is_err() {
            return local_error(503, "no local endpoint");
        }
    }
    let mut request = format!("{method} /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nConnection: close\r\nContent-Length: {}\r\n", body.len());
    for (name, value) in headers {
        let name = name.to_ascii_lowercase();
        let Some(value) = value.as_str() else { continue };
        if TO_LOCAL.contains(&name.as_str()) && !value.contains(['\r', '\n']) && value.len() <= 1024 {
            request.push_str(&format!("{name}: {value}\r\n"));
        }
    }
    request.push_str("\r\n");
    let _ = client.set_write_timeout(Some(Duration::from_secs(15)));
    let _ = client.set_read_timeout(Some(Duration::from_secs(21 * 60)));
    if client.write_all(request.as_bytes()).and_then(|_| client.write_all(body.as_bytes())).is_err() {
        return local_error(502, "local write failed");
    }
    let mut raw = Vec::new();
    let _ = (&client).take(MAX_BODY as u64 + 65536).read_to_end(&mut raw);
    let _ = client.shutdown(Shutdown::Both);
    parse_response(&raw)
}

fn parse_response(raw: &[u8]) -> Reply {
    let Some(split) = raw.windows(4).position(|w| w == b"\r\n\r\n") else { return local_error(502, "empty local reply") };
    let head = String::from_utf8_lossy(&raw[..split]);
    let mut lines = head.lines();
    let status = lines.next().and_then(|l| l.split_whitespace().nth(1)).and_then(|c| c.parse::<u16>().ok()).unwrap_or(502);
    let headers = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .filter(|(k, _)| FROM_LOCAL.contains(&k.as_str()))
        .collect();
    Reply { status, headers, body: String::from_utf8_lossy(&raw[split + 4..]).into_owned() }
}

impl Worker {
    fn status(&self, text: impl Into<String>) {
        *self.status.lock().unwrap() = text.into()
    }
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }
    fn sleep(&self, quarter_seconds: u64) -> bool {
        for _ in 0..quarter_seconds {
            if self.stopped() {
                return false;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        true
    }

    fn register_pull(&self, agent: &ureq::Agent, register: &str, code: &str, token: &str) -> Registration {
        match agent.post(register).send_json(json!({"key": code, "token": token, "mode": "pull"})) {
            Ok(response) => {
                let ok = response.status().is_success();
                match read(response) {
                    Some(v) if ok && v["ok"] == true => Registration::Accepted,
                    _ => Registration::Refused,
                }
            }
            Err(_) => Registration::Unreachable,
        }
    }

    /// Polls the relay and runs what it hands over. Returns why it stopped.
    fn pull_loop(self: &Arc<Self>, agent: &ureq::Agent, url: &str, token: &str, tx: &Sender<server::Job>, shared: &Arc<Mutex<server::Shared>>) -> &'static str {
        let inflight = Arc::new(AtomicUsize::new(0));
        let mut failures = 0u32;
        while !self.stopped() {
            let polled = agent
                .post(url)
                .header("Authorization", &format!("Bearer {token}"))
                .send_json(json!({"action": "poll", "waitSeconds": 20}));
            if self.stopped() {
                return "Stopped";
            }
            let response = match polled {
                Ok(r) => r,
                Err(_) => {
                    failures += 1;
                    if failures >= 6 {
                        return "Relay unreachable";
                    }
                    if !self.sleep(4 * u64::from(failures)) {
                        return "Stopped";
                    }
                    continue;
                }
            };
            let status = response.status().as_u16();
            if status == 401 {
                return "Relay asked to register again";
            }
            let body = if status == 200 { read_poll(response) } else { None };
            let Some(body) = body else {
                failures += 1;
                if failures >= 6 {
                    return "Relay unavailable";
                }
                if !self.sleep(4 * u64::from(failures)) {
                    return "Stopped";
                }
                continue;
            };
            failures = 0;
            self.status("Registered · relay queue open");
            for item in body["requests"].as_array().into_iter().flatten() {
                let (Some(id), Some(method)) = (item["id"].as_str(), item["method"].as_str()) else { continue };
                let (id, method, body) = (id.to_string(), method.to_string(), item["body"].as_str().unwrap_or("").to_string());
                let headers = item["headers"].as_object().cloned().unwrap_or_default();
                let local_token = token.to_string();
                let (worker, tx, shared, agent, url, token, inflight) = (self.clone(), tx.clone(), shared.clone(), agent.clone(), url.to_string(), token.to_string(), inflight.clone());
                let respond = move |reply: Reply| {
                    let hdrs: serde_json::Map<String, Value> = reply.headers.into_iter().map(|(k, v)| (k, Value::String(v))).collect();
                    let _ = agent
                        .post(&url)
                        .header("Authorization", &format!("Bearer {token}"))
                        .send_json(json!({"action": "respond", "id": id, "status": reply.status, "headers": hdrs, "body": reply.body}));
                };
                if inflight.fetch_add(1, Ordering::AcqRel) >= MAX_INFLIGHT {
                    inflight.fetch_sub(1, Ordering::AcqRel);
                    respond(local_error(503, "Rustudio is busy"));
                    continue;
                }
                let guard = inflight.clone();
                let spawned = std::thread::Builder::new().name("mcp-pull-call".into()).spawn(move || {
                    let reply = local_call(&worker, &tx, &shared, &local_token, &method, &headers, &body);
                    respond(reply);
                    guard.fetch_sub(1, Ordering::AcqRel);
                });
                if spawned.is_err() {
                    inflight.fetch_sub(1, Ordering::AcqRel);
                }
            }
        }
        "Stopped"
    }

    fn run(self: &Arc<Self>, register: String, code: String, tx: Sender<server::Job>, shared: Arc<Mutex<server::Shared>>) {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(12)))
            .max_redirects(0)
            .build()
            .into();
        // The poll waits up to 20 s on the relay, so it needs a longer limit; a 4xx answer is a status, not an error.
        let poller: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(40)))
            .max_redirects(0)
            .http_status_as_error(false)
            .build()
            .into();
        let mut retry = 1;
        while !self.stopped() {
            self.status("Registering with relay");
            let token = settings::new_token();
            let pull = self.register_pull(&agent, &register, &code, &token);
            if self.stopped() {
                return;
            }
            let reason: String = match pull {
                Registration::Accepted => {
                    self.status("Registered · relay queue open");
                    let start = std::time::Instant::now();
                    let why = self.pull_loop(&poller, &agent_url(&register, &code), &token, &tx, &shared);
                    if start.elapsed() >= Duration::from_secs(30) {
                        retry = 1;
                    }
                    why.to_string()
                }
                Registration::Unreachable => "Relay unreachable".into(),
                Registration::Refused => self.run_tunnel(&agent, &register, &code, &tx, &shared, &mut retry),
            };
            if self.stopped() {
                return;
            }
            self.status(format!("{reason} · retry in {retry}s"));
            if !self.sleep(retry * 4) {
                return;
            }
            retry = (retry * 2).min(60);
        }
        // Do not DELETE a mapping here. The service has no compare-and-delete
        // and another editor may have registered the same code in the meantime.
    }

    /// The older LocalTunnel path, used only when the relay refused pull mode.
    fn run_tunnel(&self, agent: &ureq::Agent, register: &str, code: &str, tx: &Sender<server::Job>, shared: &Arc<Mutex<server::Shared>>, retry: &mut u64) -> String {
        self.status("Requesting tunnel");
        let allocation = allocate(agent, "localtunnel.me").or_else(|| allocate(agent, "loca.lt"));
        if self.stopped() {
            return "Stopped".into();
        }
        let Some((url, socket)) = allocation else { return "Relay refused pull mode and the tunnel services are unavailable".into() };
        let token = settings::new_token();
        self.status("Registering tunnel");
        let result = agent.post(register).send_json(json!({"key": code, "tunnelUrl": url, "token": token})).ok().and_then(read);
        if self.stopped() {
            return "Stopped".into();
        }
        if !result.is_some_and(|v| v["ok"] == true) {
            return "Registration failed · check the private code".into();
        }
        *self.socket.lock().unwrap() = socket.try_clone().ok();
        self.status("Registered · reverse socket open");
        let start = std::time::Instant::now();
        server::connection(socket, tx, shared, &self.stop, Some(&token));
        self.socket.lock().unwrap().take();
        if start.elapsed() >= Duration::from_secs(30) {
            *retry = 1;
        }
        "Tunnel disconnected".into()
    }
}

fn read_poll(mut response: ureq::http::Response<ureq::Body>) -> Option<Value> {
    let data = response.body_mut().with_config().limit(MAX_BODY as u64 + 65536).read_to_vec().ok()?;
    let v: Value = serde_json::from_slice(&data).ok()?;
    (v["ok"] == true).then_some(v)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::io::BufRead;
    use std::sync::mpsc::channel;

    const CODE: &str = "c0de0123456789012345678901234567890123456789";

    fn read_http(stream: &mut TcpStream) -> Option<(String, String, HashMap<String, String>, String)> {
        let mut reader = std::io::BufReader::new(stream.try_clone().ok()?);
        let mut first = String::new();
        reader.read_line(&mut first).ok()?;
        let mut parts = first.split_whitespace();
        let (method, path) = (parts.next()?.to_string(), parts.next()?.to_string());
        let mut headers = HashMap::new();
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).ok()?;
            let line = line.trim_end();
            if line.is_empty() {
                break;
            }
            let (k, v) = line.split_once(':')?;
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
        let len: usize = headers.get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
        let mut body = vec![0u8; len];
        reader.read_exact(&mut body).ok()?;
        Some((method, path, headers, String::from_utf8_lossy(&body).into_owned()))
    }

    fn send(stream: &mut TcpStream, status: u16, body: &str) {
        let _ = write!(stream, "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
    }

    /// A stand-in for the Vercel relay: register, hand out four queued MCP requests once, collect answers.
    fn fake_relay(done: Arc<AtomicBool>, answers: Arc<Mutex<Vec<Value>>>, seen_tokens: Arc<Mutex<Vec<String>>>) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let token = Mutex::new(String::new());
            let mut first_poll = true;
            while !done.load(Ordering::Acquire) {
                let Ok((mut stream, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(15));
                    continue;
                };
                stream.set_nonblocking(false).unwrap();
                let Some((method, path, headers, body)) = read_http(&mut stream) else { continue };
                assert_eq!(method, "POST");
                let json: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                if path == "/api/register" {
                    assert_eq!(json["key"], CODE);
                    assert_eq!(json["mode"], "pull");
                    assert!(json.get("tunnelUrl").is_none());
                    *token.lock().unwrap() = json["token"].as_str().unwrap().to_string();
                    send(&mut stream, 200, r#"{"ok":true}"#);
                } else if path == format!("/api/agent/{CODE}") {
                    let sent = headers.get("authorization").cloned().unwrap_or_default();
                    seen_tokens.lock().unwrap().push(sent.clone());
                    if sent != format!("Bearer {}", token.lock().unwrap()) {
                        send(&mut stream, 401, r#"{"ok":false}"#);
                        continue;
                    }
                    match json["action"].as_str() {
                        Some("poll") if first_poll => {
                            first_poll = false;
                            let init = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","clientInfo":{"name":"relay-test"}}}"#;
                            let ping = r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#;
                            let evil = json!({"authorization": "Bearer evil", "origin": "https://evil.example", "content-type": "application/json", "accept": "application/json"});
                            let reqs = json!({"ok": true, "requests": [
                                {"id": "r1", "method": "POST", "headers": evil, "body": init},
                                {"id": "r2", "method": "POST", "headers": {"content-type": "application/json"}, "body": ping},
                                {"id": "r3", "method": "POST", "headers": {}, "body": "not json"},
                                {"id": "r4", "method": "GET", "headers": {}, "body": ""},
                                {"id": "r5", "method": "TRACE", "headers": {}, "body": ""}
                            ]});
                            send(&mut stream, 200, &reqs.to_string());
                        }
                        Some("poll") => {
                            std::thread::sleep(Duration::from_millis(150));
                            send(&mut stream, 200, r#"{"ok":true,"requests":[]}"#);
                        }
                        Some("respond") => {
                            answers.lock().unwrap().push(json);
                            send(&mut stream, 200, r#"{"ok":true,"accepted":true}"#);
                        }
                        _ => send(&mut stream, 400, "{}"),
                    }
                } else {
                    send(&mut stream, 404, "{}");
                }
            }
        });
        port
    }

    fn worker() -> Arc<Worker> {
        Arc::new(Worker { stop: AtomicBool::new(false), socket: Mutex::new(None), status: Mutex::new(String::new()) })
    }

    #[test]
    fn pull_mode_runs_relayed_requests_locally_and_posts_the_answers() {
        let done = Arc::new(AtomicBool::new(false));
        let answers = Arc::new(Mutex::new(Vec::new()));
        let tokens = Arc::new(Mutex::new(Vec::new()));
        let port = fake_relay(done.clone(), answers.clone(), tokens.clone());
        let shared = Arc::new(Mutex::new(server::Shared { token: "local-only".into(), require_token: true, ..Default::default() }));
        let (tx, _rx) = channel();
        let w = worker();
        let runner = {
            let (w, shared) = (w.clone(), shared.clone());
            std::thread::spawn(move || w.run(format!("http://127.0.0.1:{port}/api/register"), CODE.to_string(), tx, shared))
        };
        let started = std::time::Instant::now();
        while answers.lock().unwrap().len() < 5 && started.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(50));
        }
        let status = w.status.lock().unwrap().clone();
        w.stop.store(true, Ordering::Release);
        done.store(true, Ordering::Release);
        runner.join().unwrap();

        let got = answers.lock().unwrap().clone();
        assert_eq!(got.len(), 5, "answers: {got:?}");
        let by_id = |id: &str| got.iter().find(|a| a["id"] == id).unwrap_or_else(|| panic!("no answer for {id}")).clone();
        let r1 = by_id("r1");
        assert_eq!(r1["status"], 200, "{r1}");
        assert!(r1["headers"]["mcp-session-id"].as_str().is_some_and(|s| !s.is_empty()), "the session id travels back: {r1}");
        assert!(r1["body"].as_str().unwrap().contains("protocolVersion"));
        let r2 = by_id("r2");
        assert_eq!(r2["status"], 200);
        assert_eq!(serde_json::from_str::<Value>(r2["body"].as_str().unwrap()).unwrap()["id"], 2);
        let r3 = by_id("r3");
        assert_eq!(r3["status"], 400);
        assert!(r3["body"].as_str().unwrap().contains("Parse error"));
        assert_eq!(by_id("r4")["status"], 405);
        assert_eq!(by_id("r5")["status"], 405, "an unsupported method is refused locally");
        assert!(status.starts_with("Registered"), "{status}");
        assert!(tokens.lock().unwrap().iter().all(|t| t.starts_with("Bearer ") && !t.contains("evil")));
    }

    #[test]
    fn an_unreachable_relay_is_reported_and_retried_with_backoff() {
        let closed = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = closed.local_addr().unwrap().port();
        drop(closed);
        let shared = Arc::new(Mutex::new(server::Shared::default()));
        let (tx, _rx) = channel();
        let w = worker();
        let runner = {
            let w = w.clone();
            std::thread::spawn(move || w.run(format!("http://127.0.0.1:{port}/api/register"), CODE.to_string(), tx, shared))
        };
        let started = std::time::Instant::now();
        while !w.status.lock().unwrap().contains("retry in") && started.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(50));
        }
        let status = w.status.lock().unwrap().clone();
        w.stop.store(true, Ordering::Release);
        runner.join().unwrap();
        assert!(status.starts_with("Relay unreachable · retry in 1s"), "{status}");
    }

    #[test]
    fn helpers_build_the_agent_url_and_parse_local_replies() {
        assert_eq!(agent_url("https://x.vercel.app/api/register", CODE), format!("https://x.vercel.app/api/agent/{CODE}"));
        let r = parse_response(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Type: application/json\r\nSet-Cookie: a=b\r\nMcp-Session-Id: s1\r\n\r\n{}");
        assert_eq!(r.status, 200);
        assert_eq!(r.body, "{}");
        assert!(r.headers.contains(&("mcp-session-id".into(), "s1".into())));
        assert!(!r.headers.iter().any(|(k, _)| k == "set-cookie" || k == "content-length"));
        assert_eq!(parse_response(b"garbage").status, 502);
    }
}
