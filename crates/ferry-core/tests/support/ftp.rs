//! A tiny FTP server for the engine tests: passive data connections (PASV and EPSV), `REST` on or off, a login that
//! can be required, a per-connection throttle, a limit on control connections, and counters.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

#[derive(Default)]
pub struct FtpOptions {
    /// `REST` works and `FEAT` lists `REST STREAM`.
    pub rest: bool,
    /// Bytes per second per data connection; None = as fast as possible.
    pub throttle: Option<u64>,
    /// Answer 421 to control connections beyond this many.
    pub max_connections: Option<usize>,
    /// The login the server wants; None = any (anonymous).
    pub login: Option<(String, String)>,
    /// Answer 502 to MLSD, so the client must read LIST.
    pub no_mlsd: bool,
}

/// A folder's entries: names, with a size for files and None for folders.
pub type Listing = Vec<(String, Option<u64>)>;

pub struct FtpServer {
    pub addr: SocketAddr,
    pub state: Arc<FtpState>,
}

pub struct FtpState {
    pub data: Mutex<Arc<Vec<u8>>>,
    pub opts: FtpOptions,
    pub logins: AtomicUsize,
    pub retrs: AtomicUsize,
    pub bytes_served: AtomicU64,
    /// Data connections sending right now, and the most at once.
    pub active: AtomicUsize,
    pub max_active: AtomicUsize,
    pub refused: AtomicUsize,
    /// Every command, as received.
    pub commands: Mutex<Vec<String>>,
    /// Folders by path (ending in `/`): names, with a size for files and None for folders.
    pub folders: Mutex<std::collections::HashMap<String, Listing>>,
    controls: AtomicUsize,
}

impl FtpServer {
    pub async fn start(data: Vec<u8>, opts: FtpOptions) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let state = Arc::new(FtpState {
            data: Mutex::new(Arc::new(data)),
            opts,
            logins: AtomicUsize::new(0),
            retrs: AtomicUsize::new(0),
            bytes_served: AtomicU64::new(0),
            active: AtomicUsize::new(0),
            max_active: AtomicUsize::new(0),
            refused: AtomicUsize::new(0),
            commands: Mutex::new(Vec::new()),
            folders: Mutex::new(std::collections::HashMap::new()),
            controls: AtomicUsize::new(0),
        });
        let s = state.clone();
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else { break };
                let s = s.clone();
                tokio::spawn(async move {
                    s.controls.fetch_add(1, Ordering::SeqCst);
                    let _ = control(stream, &s).await;
                    s.controls.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
        Self { addr, state }
    }

    /// A folder at `path` (ending in `/`): names with a size are files, the others folders.
    pub fn folder(&self, path: &str, entries: &[(&str, Option<u64>)]) {
        let entries = entries.iter().map(|(n, s)| (n.to_string(), *s)).collect();
        self.state.folders.lock().unwrap().insert(path.to_string(), entries);
    }

    /// `ftp://127.0.0.1:<port><path>`, with `login` (`user:password`) when given.
    pub fn url(&self, path: &str, login: Option<&str>) -> String {
        match login {
            Some(l) => format!("ftp://{l}@{}{path}", self.addr),
            None => format!("ftp://{}{path}", self.addr),
        }
    }
}

async fn control(stream: TcpStream, state: &FtpState) -> std::io::Result<()> {
    let (read, mut write) = stream.into_split();
    let mut lines = BufReader::new(read).lines();
    if state.opts.max_connections.is_some_and(|max| state.controls.load(Ordering::SeqCst) > max) {
        state.refused.fetch_add(1, Ordering::SeqCst);
        write.write_all(b"421 Too many connections\r\n").await?;
        return Ok(());
    }
    write.write_all(b"220 Ferry test FTP\r\n").await?;
    let mut user = String::new();
    let mut logged_in = false;
    let mut offset = 0u64;
    let mut passive: Option<TcpListener> = None;
    while let Some(line) = lines.next_line().await? {
        state.commands.lock().unwrap().push(line.clone());
        let (cmd, arg) = line.split_once(' ').map_or((line.as_str(), ""), |(c, a)| (c, a));
        let cmd = cmd.to_ascii_uppercase();
        let reply = match cmd.as_str() {
            "USER" => {
                user = arg.to_string();
                "331 Password please".to_string()
            }
            "PASS" => {
                let ok = state.opts.login.as_ref().is_none_or(|(u, p)| *u == user && p == arg);
                logged_in = ok;
                if ok {
                    state.logins.fetch_add(1, Ordering::SeqCst);
                    "230 Logged in".to_string()
                } else {
                    "530 Login incorrect".to_string()
                }
            }
            "QUIT" => {
                write.write_all(b"221 Bye\r\n").await?;
                return Ok(());
            }
            _ if !logged_in => "530 Please log in".to_string(),
            "SYST" => "215 UNIX Type: L8".to_string(),
            "FEAT" => {
                let rest = if state.opts.rest { " REST STREAM\r\n" } else { "" };
                format!("211-Features:\r\n SIZE\r\n MDTM\r\n EPSV\r\n{rest}211 End")
            }
            "TYPE" | "OPTS" | "NOOP" => "200 OK".to_string(),
            "PWD" => "257 \"/\"".to_string(),
            "SIZE" if arg.starts_with("/missing") => "550 No such file".to_string(),
            "SIZE" => format!("213 {}", state.data.lock().unwrap().len()),
            "MDTM" => "213 20261207000000".to_string(),
            "EPSV" | "PASV" => {
                let listener = TcpListener::bind("127.0.0.1:0").await?;
                let port = listener.local_addr()?.port();
                passive = Some(listener);
                if cmd == "EPSV" {
                    format!("229 Entering Extended Passive Mode (|||{port}|)")
                } else {
                    format!("227 Entering Passive Mode (127,0,0,1,{},{})", port >> 8, port & 0xff)
                }
            }
            "REST" if state.opts.rest => {
                offset = arg.trim().parse().unwrap_or(0);
                format!("350 Restarting at {offset}")
            }
            "RETR" if arg.starts_with("/missing") => "550 No such file".to_string(),
            "RETR" => {
                let Some(listener) = passive.take() else {
                    write.write_all(b"425 Use PASV first\r\n").await?;
                    continue;
                };
                write.write_all(b"150 Sending\r\n").await?;
                let (data_conn, _) = listener.accept().await?;
                state.retrs.fetch_add(1, Ordering::SeqCst);
                send(data_conn, state, std::mem::take(&mut offset)).await;
                "226 Done".to_string()
            }
            "MLSD" if state.opts.no_mlsd => "502 Command not implemented".to_string(),
            "MLSD" | "LIST" => {
                let entries = state.folders.lock().unwrap().get(arg).cloned();
                let Some(entries) = entries else {
                    write.write_all(b"550 No such folder\r\n").await?;
                    continue;
                };
                let Some(listener) = passive.take() else {
                    write.write_all(b"425 Use PASV first\r\n").await?;
                    continue;
                };
                write.write_all(b"150 Listing\r\n").await?;
                let (mut data_conn, _) = listener.accept().await?;
                let mut text = String::new();
                if cmd == "MLSD" {
                    text.push_str("type=cdir;modify=20261207000000; .\r\ntype=pdir;modify=20261207000000; ..\r\n");
                }
                for (name, size) in entries {
                    let line = match (cmd.as_str(), size) {
                        ("MLSD", Some(size)) => format!("type=file;size={size};modify=20261207000000; {name}"),
                        ("MLSD", None) => format!("type=dir;modify=20261207000000; {name}"),
                        (_, Some(size)) => format!("-rw-r--r-- 1 ftp ftp {size} Dec 07 00:00 {name}"),
                        (_, None) => format!("drwxr-xr-x 2 ftp ftp 4096 Dec 07 00:00 {name}"),
                    };
                    text.push_str(&line);
                    text.push_str("\r\n");
                }
                data_conn.write_all(text.as_bytes()).await?;
                let _ = data_conn.shutdown().await;
                "226 Done".to_string()
            }
            "ABOR" => "226 Aborted".to_string(),
            _ => "502 Not implemented".to_string(),
        };
        write.write_all(format!("{reply}\r\n").as_bytes()).await?;
    }
    Ok(())
}

/// The file from `offset` over one data connection, until the end or until the client closes it.
async fn send(mut conn: TcpStream, state: &FtpState, offset: u64) {
    let now = state.active.fetch_add(1, Ordering::SeqCst) + 1;
    state.max_active.fetch_max(now, Ordering::SeqCst);
    let data = state.data.lock().unwrap().clone();
    let start = (offset as usize).min(data.len());
    for chunk in data[start..].chunks(16 * 1024) {
        if conn.write_all(chunk).await.is_err() {
            break;
        }
        state.bytes_served.fetch_add(chunk.len() as u64, Ordering::SeqCst);
        if let Some(rate) = state.opts.throttle {
            tokio::time::sleep(Duration::from_secs_f64(chunk.len() as f64 / rate as f64)).await;
        }
    }
    let _ = conn.shutdown().await;
    state.active.fetch_sub(1, Ordering::SeqCst);
}
