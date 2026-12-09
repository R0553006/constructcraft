//! The live link between the running app and `ccad mcp`: the app listens on
//! a local TCP port and writes the port and a random token to a discovery
//! file in its data folder ([`default_dir`]); a client that can read the file
//! (the same user) connects and asks the app to run commands in its open
//! session, so the user sees the changes as they are made.
//!
//! The protocol is JSON, one message per line. A request is
//! `{"id": n, "token": "…", "method": "…", "params": {…}}`; the reply is
//! `{"id": n, "result": …}` or `{"id": n, "error": {"code": "…", "message": "…"}}`.
//! What the methods are is up to the server's owner: the server only checks
//! the token and hands each request over as a [`Request`].

use crate::{EngineError, ErrorCode};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Name of the discovery file in the data folder.
pub const FILE_NAME: &str = "live.json";
/// Longest message line read, in bytes.
pub const MAX_LINE: usize = 64 * 1024 * 1024;
/// How long a client waits for the app to answer one request.
const REPLY_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// How long a client tries to reach the port the discovery file names.
const CONNECT_TIMEOUT: Duration = Duration::from_millis(500);

/// The app's data folder, where the discovery file lives: the folder the app
/// keeps its preferences in (`%APPDATA%\ConstructCAD\data` on Windows,
/// `~/Library/Application Support/ConstructCAD` on macOS,
/// `$XDG_DATA_HOME/constructcad` or `~/.local/share/constructcad` elsewhere).
pub fn default_dir() -> Option<PathBuf> {
    let var = |name: &str| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
    if cfg!(windows) {
        var("APPDATA").map(|p| p.join("ConstructCAD").join("data"))
    } else if cfg!(target_os = "macos") {
        std::env::home_dir().map(|p| p.join("Library").join("Application Support").join("ConstructCAD"))
    } else {
        var("XDG_DATA_HOME")
            .or_else(|| std::env::home_dir().map(|p| p.join(".local").join("share")))
            .map(|p| p.join("constructcad"))
    }
}

/// What the discovery file holds.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Discovery {
    pub port: u16,
    pub token: String,
    /// The app's process id.
    pub pid: u32,
    pub version: String,
}

impl Discovery {
    /// The discovery file in `dir`, when there is a readable one.
    pub fn read(dir: &Path) -> Option<Discovery> {
        let text = std::fs::read_to_string(dir.join(FILE_NAME)).ok()?;
        serde_json::from_str(&text).ok()
    }
}

/// A token nobody else can guess: hashes seeded by the operating system's
/// randomness (each [`std::collections::hash_map::RandomState`] has random
/// keys), the time and the process.
fn new_token() -> String {
    use sha2::Digest;
    use std::hash::{BuildHasher, Hasher};
    let mut sha = sha2::Sha256::new();
    for i in 0u64..4 {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(i);
        sha.update(h.finish().to_le_bytes());
    }
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    sha.update(nanos.to_le_bytes());
    sha.update(std::process::id().to_le_bytes());
    sha.finalize().iter().take(16).map(|b| format!("{b:02x}")).collect()
}

/// Write `text` to `path` through a temporary file, readable only by the
/// user on Unix (the data folder already is on Windows).
fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        file.write_all(text.as_bytes())?;
    }
    std::fs::rename(&tmp, path)
}

/// One request a client sent, to be answered with [`Request::answer`] (a
/// request dropped unanswered gets an error).
#[derive(Debug)]
pub struct Request {
    pub method: String,
    pub params: Value,
    reply: Sender<Result<Value, EngineError>>,
}

impl Request {
    pub fn answer(self, result: Result<Value, EngineError>) {
        // The client may have gone; nothing to do then.
        let _ = self.reply.send(result);
    }
}

/// Called when a request arrives (the app asks for a frame).
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// The listening side, in the app: requests arrive on [`Server::try_recv`].
/// Dropping it stops listening and removes the discovery file.
pub struct Server {
    requests: Receiver<Request>,
    port: u16,
    token: String,
    file: PathBuf,
    stop: Arc<AtomicBool>,
    clients: Arc<AtomicUsize>,
}

impl Server {
    /// Listen on a free local port and write the discovery file in `dir`
    /// (made if missing); `waker` is called for each request.
    pub fn start(dir: &Path, waker: Waker) -> std::io::Result<Server> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port();
        let token = new_token();
        std::fs::create_dir_all(dir)?;
        let file = dir.join(FILE_NAME);
        let discovery = Discovery {
            port,
            token: token.clone(),
            pid: std::process::id(),
            version: env!("CARGO_PKG_VERSION").into(),
        };
        let text = serde_json::to_string_pretty(&discovery).map_err(std::io::Error::other)?;
        write_private(&file, &text)?;
        let (tx, requests) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let clients = Arc::new(AtomicUsize::new(0));
        let shared = Shared { tx: Mutex::new(tx), token: token.clone(), waker, clients: clients.clone() };
        let shared = Arc::new(shared);
        let stopping = stop.clone();
        std::thread::Builder::new().name("live-link".into()).spawn(move || {
            for stream in listener.incoming() {
                if stopping.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(stream) = stream else { continue };
                let shared = shared.clone();
                let _ =
                    std::thread::Builder::new().name("live-link-client".into()).spawn(move || serve(stream, &shared));
            }
        })?;
        Ok(Server { requests, port, token, file, stop, clients })
    }

    /// The next request waiting, if any.
    pub fn try_recv(&self) -> Option<Request> {
        self.requests.try_recv().ok()
    }

    /// How many clients are connected (those that sent a valid message).
    pub fn clients(&self) -> usize {
        self.clients.load(Ordering::SeqCst)
    }

    pub fn port(&self) -> u16 {
        self.port
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wake the accepting thread so it sees the flag.
        let _ = TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, self.port)), CONNECT_TIMEOUT);
        // Another instance may have written its own file since.
        if let Some(found) = Discovery::read(self.file.parent().unwrap_or(Path::new(".")))
            && found.token == self.token
        {
            let _ = std::fs::remove_file(&self.file);
        }
    }
}

/// What the connection threads share.
struct Shared {
    tx: Mutex<Sender<Request>>,
    token: String,
    waker: Waker,
    clients: Arc<AtomicUsize>,
}

/// Counts a connection as a client while it lives.
struct Counted(Arc<AtomicUsize>);

impl Drop for Counted {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Answer one connection's requests until it closes or sends a wrong token.
fn serve(stream: TcpStream, shared: &Shared) {
    let Ok(writer) = stream.try_clone() else { return };
    let mut writer = writer;
    let mut reader = BufReader::new(stream);
    let mut counted = None;
    loop {
        let line = match read_line(&mut reader, MAX_LINE) {
            Ok(Some(line)) => line,
            Ok(None) | Err(_) => return,
        };
        let Some(line) = line else {
            let _ =
                send(&mut writer, &failure(Value::Null, ErrorCode::InvalidArguments, "message too long or not UTF-8"));
            continue;
        };
        if line.trim().is_empty() {
            continue;
        }
        let message: Value = match serde_json::from_str(&line) {
            Ok(m) => m,
            Err(e) => {
                let _ =
                    send(&mut writer, &failure(Value::Null, ErrorCode::InvalidArguments, &format!("parse error: {e}")));
                continue;
            }
        };
        let id = message.get("id").cloned().unwrap_or(Value::Null);
        if message.get("token").and_then(Value::as_str) != Some(shared.token.as_str()) {
            let _ = send(&mut writer, &failure(id, ErrorCode::Rejected, "wrong token"));
            return;
        }
        if counted.is_none() {
            shared.clients.fetch_add(1, Ordering::SeqCst);
            counted = Some(Counted(shared.clients.clone()));
            (shared.waker)();
        }
        let method = message.get("method").and_then(Value::as_str).unwrap_or_default().to_string();
        let params = message.get("params").cloned().unwrap_or_else(|| json!({}));
        let (reply, answer) = channel();
        let sent = match shared.tx.lock() {
            Ok(tx) => tx.send(Request { method, params, reply }).is_ok(),
            Err(_) => false,
        };
        (shared.waker)();
        let result = if sent {
            answer.recv().unwrap_or_else(|_| Err(EngineError::new(ErrorCode::Internal, "the app did not answer")))
        } else {
            Err(EngineError::new(ErrorCode::Internal, "the app is closing"))
        };
        let out = match result {
            Ok(result) => json!({ "id": id, "result": result }),
            Err(e) => json!({ "id": id, "error": e }),
        };
        if send(&mut writer, &out).is_err() {
            return;
        }
    }
}

fn failure(id: Value, code: ErrorCode, message: &str) -> Value {
    json!({ "id": id, "error": EngineError::new(code, message) })
}

fn send(writer: &mut TcpStream, message: &Value) -> std::io::Result<()> {
    writeln!(writer, "{message}")?;
    writer.flush()
}

/// The next line (without its end): `Ok(None)` at the end of the input,
/// `Ok(Some(None))` for a line longer than `max` or not UTF-8 (read and dropped).
fn read_line(input: &mut impl BufRead, max: usize) -> std::io::Result<Option<Option<String>>> {
    let mut bytes = Vec::new();
    let mut too_long = false;
    let mut any = false;
    loop {
        let buf = input.fill_buf()?;
        if buf.is_empty() {
            break;
        }
        any = true;
        let (chunk, done) = match buf.iter().position(|&b| b == b'\n') {
            Some(i) => (&buf[..i], Some(i + 1)),
            None => (buf, None),
        };
        if !too_long {
            if bytes.len() + chunk.len() > max {
                too_long = true;
                bytes = Vec::new();
            } else {
                bytes.extend_from_slice(chunk);
            }
        }
        let used = done.unwrap_or(buf.len());
        input.consume(used);
        if done.is_some() {
            break;
        }
    }
    if !any {
        return Ok(None);
    }
    if too_long {
        return Ok(Some(None));
    }
    if bytes.last() == Some(&b'\r') {
        bytes.pop();
    }
    Ok(Some(String::from_utf8(bytes).ok()))
}

/// The connecting side, in `ccad mcp`.
pub struct Client {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
    token: String,
    next: u64,
    /// The app's process id and version, from the discovery file.
    pub discovery: Discovery,
}

impl Client {
    /// Connect to the app whose discovery file is in `dir`; `None` when no
    /// app is listening (no file, or a stale one) or it refuses the token.
    pub fn connect(dir: &Path) -> Option<Client> {
        let discovery = Discovery::read(dir)?;
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, discovery.port));
        let stream = TcpStream::connect_timeout(&address, CONNECT_TIMEOUT).ok()?;
        stream.set_read_timeout(Some(REPLY_TIMEOUT)).ok()?;
        let _ = stream.set_nodelay(true);
        let writer = stream.try_clone().ok()?;
        let token = discovery.token.clone();
        let mut client = Client { reader: BufReader::new(stream), writer, token, next: 0, discovery };
        client.call("hello", json!({})).ok()?.ok()?;
        Some(client)
    }

    /// Send one request and wait for its reply: `Err` when the connection
    /// failed, otherwise the result or the error (`{"code", "message"}`) the
    /// app answered.
    pub fn call(&mut self, method: &str, params: Value) -> std::io::Result<Result<Value, Value>> {
        self.next += 1;
        let id = self.next;
        let message = json!({ "id": id, "token": self.token, "method": method, "params": params });
        send(&mut self.writer, &message)?;
        loop {
            let line = read_line(&mut self.reader, MAX_LINE)?
                .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "the app closed the link"))?;
            let Some(line) = line else { continue };
            let reply: Value = serde_json::from_str(&line).map_err(std::io::Error::other)?;
            if reply.get("id").and_then(Value::as_u64) != Some(id) {
                continue;
            }
            return Ok(match reply.get("error") {
                Some(error) => Err(error.clone()),
                None => Ok(reply.get("result").cloned().unwrap_or(Value::Null)),
            });
        }
    }
}
