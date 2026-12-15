//! Opt-in LocalTunnel transport for the existing Vercel bridge. The HTTPS
//! provider terminates TLS. Its reverse TCP hop is NOT end-to-end encrypted.
//! Only this connection accepts its random, per-allocation access token.
use super::{policy, server, settings, Mcp};
use serde_json::{json, Value};
use std::net::{Shutdown, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::Sender,
    Arc, Mutex,
};
use std::time::Duration;

pub const ORIGIN: &str = policy::OWNED_GATEWAY_ORIGIN;

struct Worker {
    stop: AtomicBool,
    sockets: Mutex<Vec<Option<TcpStream>>>,
    status: Mutex<String>,
    health: Mutex<(u64, Option<u128>)>,
    // Each allocation has a separate probe status. A late result from an
    // old socket cannot overwrite the new allocation's status.
    probe: Mutex<Option<Arc<Mutex<String>>>>,
}
pub struct Gateway {
    worker: Arc<Worker>,
    code_hash: blake3::Hash,
    origin: String,
    port: u16,
}
impl Gateway {
    pub fn status(&self) -> String {
        let status = self.worker.status.lock().unwrap().clone();
        let (attempts, latency) = *self.worker.health.lock().unwrap();
        let base = match latency {
            Some(ms) => format!("{status} · registration {ms} ms · {attempts} attempt(s)"),
            None => format!("{status} · {attempts} attempt(s)"),
        };
        if let Some(probe) = self.worker.probe.lock().unwrap().as_ref() {
            format!("{base} · {}", probe.lock().unwrap())
        } else {
            base
        }
    }
}
impl Drop for Gateway {
    fn drop(&mut self) {
        self.worker.stop.store(true, Ordering::Release);
        for socket in self.worker.sockets.lock().unwrap().drain(..).flatten() {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }
}
impl Mcp {
    pub(super) fn sync_gateway(&mut self) {
        let code = &self.settings.gateway_code;
        let origin = self.settings.gateway_origin.trim_end_matches('/').to_owned();
        if !self.settings.gateway_enabled
            || !self.wanted()
            || self.error.is_some()
            || !self.settings.require_token
            || !policy::valid_code(code)
            || !policy::valid_gateway_origin(&self.settings.gateway_origin)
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
            .is_some_and(|g| g.port == port && g.code_hash == code_hash && g.origin == origin)
        {
            return;
        }
        self.gateway = None;
        let worker = Arc::new(Worker {
            stop: AtomicBool::new(false),
            sockets: Mutex::new(Vec::new()),
            status: Mutex::new("Connecting".into()),
            health: Mutex::new((0, None)),
            probe: Mutex::new(None),
        });
        let w = worker.clone();
        let code = code.clone();
        let register = format!("{origin}/api/register");
        let endpoint = format!("{origin}/api/mcp/{code}");
        let tx = server.tunnel_tx.clone();
        let shared = server.shared.clone();
        if std::thread::Builder::new()
            .name("mcp-permanent".into())
            .spawn(move || {
                w.run(register, endpoint, code, tx, shared);
            })
            .is_err()
        {
            *worker.status.lock().unwrap() = "Could not start network worker".into();
        }
        self.gateway = Some(Gateway {
            worker,
            port,
            code_hash,
            origin,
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
// Respect the provider's advertised connection limit. A small pool prevents
// a long-running tool from blocking every other request and health ping.
fn connection_limit(value: Option<u64>) -> usize {
    value.unwrap_or(1).clamp(1, 4) as usize
}

fn allocate(agent: &ureq::Agent, provider: &str) -> Option<(String, SocketAddr, TcpStream, usize)> {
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
            return Some((format!("{url}/mcp"), addr, socket, connection_limit(response["max_conn_count"].as_u64())));
        }
    }
    None
}
impl Worker {
    fn status(&self, text: impl Into<String>) {
        *self.status.lock().unwrap() = text.into()
    }
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }
    fn run(&self, register: String, endpoint: String, code: String, tx: Sender<server::Job>, shared: Arc<Mutex<server::Shared>>) {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(12)))
            .max_redirects(0)
            .http_status_as_error(false)
            .build()
            .into();
        let mut retry = 1;
        while !self.stopped() {
            self.status("Requesting tunnel");
            {
                let mut h = self.health.lock().unwrap();
                h.0 = h.0.saturating_add(1);
                h.1 = None;
            }
            let allocation =
                allocate(&agent, "localtunnel.me").or_else(|| allocate(&agent, "loca.lt"));
            if self.stopped() {
                return;
            }
            let reason = if let Some((url, addr, socket, limit)) = allocation {
                let token = settings::new_token();
                self.status("Registering tunnel");
                let registration_started = std::time::Instant::now();
                let result = agent
                    .post(register.as_str())
                    .send_json(json!({"key":code,"tunnelUrl":url,"token":token}));
                let registration_error = match &result {
                    Ok(r) if !r.status().is_success() => format!("Registration HTTP {}", r.status().as_u16()),
                    Ok(_) => "Registration response invalid".to_owned(),
                    Err(_) => "Registration network error".to_owned(),
                };
                let result = result.ok().and_then(read);
                if self.stopped() {
                    return;
                }
                if result.is_some_and(|v| v["ok"] == true) {
                    self.health.lock().unwrap().1 = Some(registration_started.elapsed().as_millis());
                    {
                        let mut active = self.sockets.lock().unwrap();
                        if self.stopped() {
                            let _ = socket.shutdown(Shutdown::Both);
                            return;
                        }
                        active.clear();
                        active.resize_with(limit, || None);
                        active[0] = socket.try_clone().ok();
                    }
                    self.status(format!("Registered · {limit} socket slot(s)"));
                    let probe = Arc::new(Mutex::new("MCP reachability not yet verified".to_owned()));
                    let probe_stop = Arc::new(AtomicBool::new(false));
                    *self.probe.lock().unwrap() = Some(probe.clone());
                    let spawn = {
                        let stop = probe_stop.clone();
                        let endpoint = endpoint.clone();
                        let token = token.clone();
                        std::thread::Builder::new().name("mcp-health".into()).spawn(move || {
                            probe_loop(endpoint, token, probe, stop);
                        })
                    };
                    if spawn.is_err() {
                        *self.probe.lock().unwrap() = Some(Arc::new(Mutex::new("Health worker unavailable".into())));
                    }
                    let start = std::time::Instant::now();
                    // Replenish sockets on the SAME allocation. Only re-register
                    // after every slot loses the provider. No write is replayed.
                    std::thread::scope(|scope| {
                        for slot in 1..limit {
                            let stop = &self.stop;
                            let tx = &tx;
                            let shared = &shared;
                            let token = &token;
                            let sockets = &self.sockets;
                            scope.spawn(move || {
                                run_slot(addr, None, slot, sockets, tx, shared, stop, token);
                            });
                        }
                        run_slot(addr, Some(socket), 0, &self.sockets, &tx, &shared, &self.stop, &token);
                    });
                    probe_stop.store(true, Ordering::Release);
                    self.probe.lock().unwrap().take();
                    self.sockets.lock().unwrap().clear();
                    if start.elapsed() >= Duration::from_secs(30) {
                        retry = 1;
                    }
                    "Tunnel disconnected".to_owned()
                } else {
                    registration_error
                }
            } else {
                "Tunnel unavailable".to_owned()
            };
            self.status(format!("{reason} · retry in {retry}s"));
            for _ in 0..retry * 4 {
                if self.stopped() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(250));
            }
            retry = (retry * 2).min(60);
        }
        // Do not DELETE a mapping here. The service has no compare-and-delete
        // and another editor may have registered the same code in the meantime.
    }
}


// One slot owns its current connection. Retry the allocated port instead of
// invalidating the registered URL on every HTTP close. Bound consecutive
// connection failures so an expired allocation is eventually replaced.
fn run_slot(
    addr: SocketAddr,
    mut initial: Option<TcpStream>,
    slot: usize,
    sockets: &Mutex<Vec<Option<TcpStream>>>,
    tx: &Sender<server::Job>,
    shared: &Arc<Mutex<server::Shared>>,
    stop: &AtomicBool,
    token: &str,
) {
    let mut failures = 0;
    while !stop.load(Ordering::Acquire) {
        let socket = initial.take().or_else(|| TcpStream::connect_timeout(&addr, Duration::from_secs(4)).ok());
        if let Some(socket) = socket {
            let _ = socket.set_nodelay(true);
            {
                let mut active = sockets.lock().unwrap();
                if stop.load(Ordering::Acquire) || slot >= active.len() { return; }
                active[slot] = socket.try_clone().ok();
            }
            let opened = std::time::Instant::now();
            server::connection(socket, tx, shared, stop, Some(token));
            if let Some(entry) = sockets.lock().unwrap().get_mut(slot) {
                *entry = None;
            }
            // Fast closes count toward a bounded retry, but a useful socket
            // can be renewed repeatedly without changing the permanent URL.
            if opened.elapsed() >= Duration::from_secs(2) { failures = 0; }
            else { failures += 1; }
        } else {
            failures += 1;
        }
        if failures >= 5 { return; }
        for _ in 0..4 {
            if stop.load(Ordering::Acquire) { return; }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
}

// A protocol ping is non-mutating. Never retry editor writes, restart the
// editor, or treat one failed probe as permission to close an active call.
fn ping_ok(value: &Value, id: &str) -> bool {
    value["jsonrpc"] == "2.0"
        && value["id"].as_str() == Some(id)
        && value["result"].is_object()
        && value.get("error").is_none()
}

fn probe_loop(endpoint: String, token: String, status: Arc<Mutex<String>>, stop: Arc<AtomicBool>) {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(12)))
        .max_redirects(0)
        .http_status_as_error(false)
        .build().into();
    while !stop.load(Ordering::Acquire) {
        let id = settings::new_token();
        let started = std::time::Instant::now();
        let response = agent.post(endpoint.as_str())
            .header("Authorization", format!("Bearer {token}").as_str())
            .header("Accept", "application/json, text/event-stream")
            .send_json(json!({"jsonrpc":"2.0","id":id,"method":"ping"}));
        let result = match response {
            Ok(r) if !r.status().is_success() => format!("MCP unverified: HTTP {}", r.status().as_u16()),
            Ok(r) => {
                if read(r).is_some_and(|v| ping_ok(&v, &id)) {
                    format!("MCP ping OK {} ms", started.elapsed().as_millis())
                } else {
                    "MCP unverified: invalid ping response".to_owned()
                }
            }
            Err(_) => "MCP unverified: timeout or network error".to_owned(),
        };
        *status.lock().unwrap() = result;
        for _ in 0..240 {
            if stop.load(Ordering::Acquire) { return; }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn provider_connection_count_is_bounded() {
        assert_eq!(connection_limit(None), 1);
        assert_eq!(connection_limit(Some(0)), 1);
        assert_eq!(connection_limit(Some(2)), 2);
        assert_eq!(connection_limit(Some(100)), 4);
    }

    #[test]
    fn health_probe_requires_matching_rpc_success() {
        assert!(ping_ok(&json!({"jsonrpc":"2.0","id":"probe","result":{}}), "probe"));
        assert!(!ping_ok(&json!({"jsonrpc":"2.0","id":"other","result":{}}), "probe"));
        assert!(!ping_ok(&json!({"jsonrpc":"2.0","id":"probe","error":{"code":-32603}}), "probe"));
        assert!(!ping_ok(&json!({"ok":true}), "probe"));
    }
}
