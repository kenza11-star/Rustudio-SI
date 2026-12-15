//! Opt-in LocalTunnel transport for the existing Vercel bridge. The HTTPS
//! provider terminates TLS. Its reverse TCP hop is NOT end-to-end encrypted.
//! Only this connection accepts its random, per-allocation access token.
use super::{policy, server, settings, Mcp};
use serde_json::{json, Value};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::Sender,
    Arc, Mutex,
};
use std::time::Duration;

pub const ORIGIN: &str = policy::OWNED_GATEWAY_ORIGIN;

struct Worker {
    stop: AtomicBool,
    socket: Mutex<Option<TcpStream>>,
    status: Mutex<String>,
    health: Mutex<(u64, Option<u128>)>,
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
        match latency {
            Some(ms) => format!("{status} · registration {ms} ms · {attempts} attempt(s)"),
            None => format!("{status} · {attempts} attempt(s)"),
        }
    }
}
impl Drop for Gateway {
    fn drop(&mut self) {
        self.worker.stop.store(true, Ordering::Release);
        if let Some(socket) = self.worker.socket.lock().unwrap().take() {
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
            socket: Mutex::new(None),
            status: Mutex::new("Connecting".into()),
            health: Mutex::new((0, None)),
        });
        let w = worker.clone();
        let code = code.clone();
        let register = format!("{origin}/api/register");
        let tx = server.tunnel_tx.clone();
        let shared = server.shared.clone();
        if std::thread::Builder::new()
            .name("mcp-permanent".into())
            .spawn(move || {
                w.run(register, code, tx, shared);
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
impl Worker {
    fn status(&self, text: impl Into<String>) {
        *self.status.lock().unwrap() = text.into()
    }
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }
    fn run(&self, register: String, code: String, tx: Sender<server::Job>, shared: Arc<Mutex<server::Shared>>) {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(12)))
            .max_redirects(0)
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
            let reason = if let Some((url, socket)) = allocation {
                let token = settings::new_token();
                self.status("Registering tunnel");
                let registration_started = std::time::Instant::now();
                let result = agent
                    .post(register.as_str())
                    .send_json(json!({"key":code,"tunnelUrl":url,"token":token}))
                    .ok()
                    .and_then(read);
                if self.stopped() {
                    return;
                }
                if result.is_some_and(|v| v["ok"] == true) {
                    self.health.lock().unwrap().1 = Some(registration_started.elapsed().as_millis());
                    {
                        let mut active = self.socket.lock().unwrap();
                        if self.stopped() {
                            let _ = socket.shutdown(Shutdown::Both);
                            return;
                        }
                        *active = socket.try_clone().ok();
                    }
                    self.status("Registered · reverse socket open");
                    let start = std::time::Instant::now();
                    server::connection(socket, &tx, &shared, &self.stop, Some(&token));
                    self.socket.lock().unwrap().take();
                    if start.elapsed() >= Duration::from_secs(30) {
                        retry = 1;
                    }
                    "Tunnel disconnected"
                } else {
                    "Registration failed · check the private code"
                }
            } else {
                "Tunnel unavailable"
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
