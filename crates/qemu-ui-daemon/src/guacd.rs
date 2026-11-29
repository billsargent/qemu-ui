//! guacd display engines (plan.md §8.1, M5-04): `vnc:guacd` and
//! `spice:guacd`.
//!
//! guacd (Apache Guacamole's proxy) turns a VM's VNC or SPICE server into the
//! Guacamole protocol, which `guacamole-common-js` draws in the browser. The
//! daemon starts guacd itself, on loopback only, and sits between it and the
//! browser:
//!
//! - The browser opens `/ws/guac/{vnc|spice}/{vm}` with the same single-use
//!   ticket (as a WebSocket subprotocol) and `Origin` check as noVNC.
//! - The daemon does the Guacamole handshake with guacd. Which host, port
//!   and password guacd connects to never come from the browser, and the
//!   VNC/SPICE password never reaches it.
//! - Browser→guacd instructions are parsed; input (mouse, keys, clipboard,
//!   resize, file and pipe streams) passes only while this viewer holds
//!   control, exactly like the noVNC proxy.
//!
//! Where guacd comes from:
//! - `$QEMU_UI_GUACD_DIR` / `$QEMU_UI_GUACD_SPICE_DIR` (install prefixes,
//!   set by `scripts/env.sh`), else `./.tools/guacd` and
//!   `./.tools/guacd-spice`; on Linux also `guacd` on `PATH` (VNC only).
//! - Released guacd has no SPICE support; `spice:guacd` needs a build of the
//!   GUACAMOLE-261 branch (see `scripts/bootstrap.sh`) and is experimental.
//! - guacd has no Windows build. On Windows the daemon runs the Linux build
//!   inside WSL (`wsl.exe`). That needs WSL's *mirrored* networking: then
//!   guacd's loopback listener is reachable from Windows and guacd reaches
//!   QEMU's loopback VNC/SPICE port, so nothing listens beyond loopback.
//!   NAT mode would need QEMU's display on a non-loopback address, so it is
//!   refused with a reason instead.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use axum::Router;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use futures::{SinkExt, StreamExt};
use qemu_ui_core::display::EngineCaps;
use qemu_ui_core::spec::VmSpec;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;

use crate::api::{ApiError, App};
use crate::consoles::{ConsoleKind, publish_presence};
use crate::display::{Attachment, DisplayEngine};
use crate::supervisor::{Supervisor, VncInfo};

// ------------------------------------------------------------- protocol

/// Encode one Guacamole instruction: `4.size,4.1024,3.768;`. Lengths count
/// Unicode code points, as the protocol requires.
pub fn encode<S: AsRef<str>>(elements: &[S]) -> String {
    let mut out = String::new();
    for (i, e) in elements.iter().enumerate() {
        let e = e.as_ref();
        out.push_str(&e.chars().count().to_string());
        out.push('.');
        out.push_str(e);
        out.push(if i + 1 == elements.len() { ';' } else { ',' });
    }
    out
}

/// Splits a Guacamole instruction stream into whole instructions, however
/// it arrives in pieces.
#[derive(Default)]
pub struct Parser {
    buf: String,
    /// Incomplete UTF-8 left over from the last byte chunk.
    pending: Vec<u8>,
}

/// One whole instruction: its elements and its exact text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Instruction {
    pub elements: Vec<String>,
    pub raw: String,
}

impl Instruction {
    pub fn opcode(&self) -> &str {
        self.elements.first().map_or("", String::as_str)
    }
}

impl Parser {
    /// Feed bytes; returns the instructions completed by them.
    pub fn push_bytes(&mut self, data: &[u8]) -> Result<Vec<Instruction>, String> {
        self.pending.extend_from_slice(data);
        let valid = match std::str::from_utf8(&self.pending) {
            Ok(s) => s.len(),
            Err(e) if e.error_len().is_none() => e.valid_up_to(),
            Err(_) => return Err("invalid UTF-8 in the Guacamole stream".into()),
        };
        let rest = self.pending.split_off(valid);
        let text = std::mem::replace(&mut self.pending, rest);
        self.buf
            .push_str(std::str::from_utf8(&text).expect("checked above"));
        self.drain()
    }

    pub fn push_str(&mut self, data: &str) -> Result<Vec<Instruction>, String> {
        self.push_bytes(data.as_bytes())
    }

    fn drain(&mut self) -> Result<Vec<Instruction>, String> {
        let mut out = Vec::new();
        while let Some((ins, used)) = parse_one(&self.buf)? {
            out.push(ins);
            self.buf.drain(..used);
        }
        if self.buf.len() > MAX_INSTRUCTION {
            return Err("Guacamole instruction too long".into());
        }
        Ok(out)
    }
}

/// Longest instruction accepted (guacd's own limit is 8 KiB of elements;
/// image blobs arrive as many `blob` instructions).
const MAX_INSTRUCTION: usize = 1 << 20;

/// Parse the first whole instruction in `s`: `(instruction, bytes used)`,
/// or `None` while it is still incomplete.
fn parse_one(s: &str) -> Result<Option<(Instruction, usize)>, String> {
    let mut elements = Vec::new();
    let mut pos = 0; // byte offset
    loop {
        let Some(dot) = s[pos..].find('.') else {
            if s[pos..].bytes().all(|b| b.is_ascii_digit()) && s.len() - pos < 12 {
                return Ok(None);
            }
            return Err("malformed Guacamole instruction".into());
        };
        let len_txt = &s[pos..pos + dot];
        if len_txt.is_empty() || !len_txt.bytes().all(|b| b.is_ascii_digit()) {
            return Err("malformed Guacamole element length".into());
        }
        let len: usize = len_txt
            .parse()
            .map_err(|_| "Guacamole element length too large".to_string())?;
        if len > MAX_INSTRUCTION {
            return Err("Guacamole element too long".into());
        }
        let start = pos + dot + 1;
        // `len` code points from `start`.
        let mut it = s[start..].char_indices();
        let mut end = start;
        let mut taken = 0;
        while taken < len {
            match it.next() {
                Some((i, c)) => {
                    end = start + i + c.len_utf8();
                    taken += 1;
                }
                None => return Ok(None),
            }
        }
        let Some(term) = s[end..].chars().next() else {
            return Ok(None);
        };
        elements.push(s[start..end].to_string());
        pos = end + 1;
        match term {
            ',' => continue,
            ';' => {
                return Ok(Some((
                    Instruction {
                        elements,
                        raw: s[..pos].to_string(),
                    },
                    pos,
                )));
            }
            _ => return Err("malformed Guacamole instruction terminator".into()),
        }
    }
}

/// Browser instructions that act on the guest: forwarded only while the
/// viewer holds control. Everything else (`sync`, `ack`, `nop`) keeps the
/// stream flowing for watchers too.
pub fn is_input(opcode: &str) -> bool {
    matches!(
        opcode,
        "mouse"
            | "key"
            | "touch"
            | "clipboard"
            | "size"
            | "file"
            | "pipe"
            | "blob"
            | "end"
            | "argv"
            | "audio"
            | "put"
    )
}

/// Browser instructions passed to guacd at all. Anything not listed (for
/// example `disconnect`, or a second `select`/`connect`) is dropped.
fn allowed_from_browser(opcode: &str) -> bool {
    is_input(opcode) || matches!(opcode, "sync" | "ack" | "nop")
}

/// What guacd should connect to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub port: u16,
    pub password: Option<String>,
}

/// `connect` values for guacd's `args` list. Unknown parameters stay empty
/// (guacd's defaults); the first `args` element is the protocol version,
/// echoed back.
pub fn connect_values(
    flavor: Flavor,
    args: &[String],
    target: &Target,
    read_only: bool,
) -> Vec<String> {
    args.iter()
        .enumerate()
        .map(|(i, name)| {
            if i == 0 && name.starts_with("VERSION_") {
                return name.clone();
            }
            match name.as_str() {
                "hostname" => "127.0.0.1".into(),
                "port" => target.port.to_string(),
                "password" => target.password.clone().unwrap_or_default(),
                // The proxy enforces watch-only; this also stops guacd from
                // sending input it might synthesise itself.
                "read-only" if read_only => "true".into(),
                // VNC: guacd's own cursor rendering; SPICE: same name.
                "cursor" => "local".into(),
                "color-depth" if flavor == Flavor::Vnc => "24".into(),
                // No outbound clipboard to guests that lack an agent is
                // handled by QEMU; leave the rest to guacd.
                _ => String::new(),
            }
        })
        .collect()
}

// --------------------------------------------------------------- flavors

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Flavor {
    Vnc,
    Spice,
}

impl Flavor {
    pub fn protocol(self) -> &'static str {
        match self {
            Flavor::Vnc => "vnc",
            Flavor::Spice => "spice",
        }
    }

    fn parse(s: &str) -> Option<Flavor> {
        match s {
            "vnc" => Some(Flavor::Vnc),
            "spice" => Some(Flavor::Spice),
            _ => None,
        }
    }

    fn env(self) -> &'static str {
        match self {
            Flavor::Vnc => "QEMU_UI_GUACD_DIR",
            Flavor::Spice => "QEMU_UI_GUACD_SPICE_DIR",
        }
    }

    fn tools_dir(self) -> &'static str {
        match self {
            Flavor::Vnc => "guacd",
            Flavor::Spice => "guacd-spice",
        }
    }
}

// ------------------------------------------------------------- detection

/// How to run a guacd build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Install {
    /// The `guacd` program as the host sees it.
    pub program: PathBuf,
    /// Its `lib` directory (for `LD_LIBRARY_PATH`), when it is a prefix
    /// install.
    pub lib: Option<PathBuf>,
    /// Run inside WSL: the program and lib paths as Linux sees them.
    pub wsl: Option<WslPaths>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WslPaths {
    pub program: String,
    pub lib: String,
}

/// Install prefixes to look in, in order.
fn candidate_dirs(flavor: Flavor) -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(d) = std::env::var_os(flavor.env()) {
        v.push(PathBuf::from(d));
    }
    if let Ok(cwd) = std::env::current_dir() {
        v.push(cwd.join(".tools").join(flavor.tools_dir()));
    }
    // A daemon run from a checkout's `target/…` finds the checkout's tools.
    if let Ok(exe) = std::env::current_exe() {
        v.extend(
            exe.ancestors()
                .skip(1)
                .take(6)
                .map(|d| d.join(".tools").join(flavor.tools_dir())),
        );
    }
    v
}

/// A prefix that contains `sbin/guacd`.
fn prefix_with_guacd(dirs: &[PathBuf]) -> Option<PathBuf> {
    dirs.iter()
        .find(|d| d.join("sbin").join("guacd").is_file())
        .cloned()
}

/// `D:\a\b` → `/mnt/d/a/b` (WSL's default automount). Paths without a
/// drive letter are not translated.
pub fn wsl_path(p: &Path) -> Option<String> {
    let s = p.to_str()?;
    let s = s.strip_prefix(r"\\?\").unwrap_or(s);
    let mut chars = s.chars();
    let drive = chars.next()?;
    if !drive.is_ascii_alphabetic() || chars.next() != Some(':') {
        return None;
    }
    let rest: String = chars.collect::<String>().replace('\\', "/");
    Some(format!(
        "/mnt/{}{}",
        drive.to_ascii_lowercase(),
        if rest.starts_with('/') {
            rest
        } else {
            format!("/{rest}")
        }
    ))
}

/// Why guacd can't be used, or how to run it. Cached per flavor: probing
/// WSL takes a moment.
pub fn detect(flavor: Flavor) -> Result<Install, String> {
    static CACHE: OnceLock<Mutex<HashMap<Flavor, Result<Install, String>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Mutex::default);
    if let Some(r) = cache.lock().unwrap().get(&flavor) {
        return r.clone();
    }
    let r = detect_uncached(flavor);
    cache.lock().unwrap().insert(flavor, r.clone());
    r
}

fn detect_uncached(flavor: Flavor) -> Result<Install, String> {
    let prefix = prefix_with_guacd(&candidate_dirs(flavor));
    if cfg!(windows) {
        let Some(prefix) = prefix else {
            return Err(match flavor {
                Flavor::Vnc => "guacd is not installed (run scripts/bootstrap.sh --guacd in WSL)",
                Flavor::Spice => {
                    "no SPICE-capable guacd build (experimental; see scripts/bootstrap.sh --guacd)"
                }
            }
            .into());
        };
        let program = prefix.join("sbin").join("guacd");
        let lib = prefix.join("lib");
        let (Some(wp), Some(wl)) = (wsl_path(&program), wsl_path(&lib)) else {
            return Err("guacd must be on a drive WSL can see".into());
        };
        check_wsl(&wp)?;
        return Ok(Install {
            program,
            lib: Some(lib),
            wsl: Some(WslPaths {
                program: wp,
                lib: wl,
            }),
        });
    }
    if let Some(prefix) = prefix {
        return Ok(Install {
            program: prefix.join("sbin").join("guacd"),
            lib: Some(prefix.join("lib")),
            wsl: None,
        });
    }
    if flavor == Flavor::Vnc
        && let Some(p) = find_on_path("guacd")
    {
        return Ok(Install {
            program: p,
            lib: None,
            wsl: None,
        });
    }
    Err(match flavor {
        Flavor::Vnc => "guacd is not installed",
        Flavor::Spice => "no SPICE-capable guacd build (experimental; see scripts/bootstrap.sh)",
    }
    .into())
}

fn find_on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .chain([PathBuf::from("/usr/sbin"), PathBuf::from("/usr/local/sbin")])
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

/// WSL must be present, use mirrored networking, and see the program.
fn check_wsl(program: &str) -> Result<(), String> {
    let out = std::process::Command::new("wsl.exe")
        .args(["-e", "sh", "-c"])
        .arg(format!(
            "wslinfo --networking-mode 2>/dev/null; test -x '{}' && echo guacd-ok",
            program.replace('\'', "")
        ))
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|_| "guacd needs WSL on Windows, and WSL is not available".to_string())?;
    if !out.status.success() {
        return Err("guacd needs WSL on Windows, and WSL did not start".into());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    wsl_verdict(&text)
}

/// Judge `check_wsl`'s output.
pub fn wsl_verdict(text: &str) -> Result<(), String> {
    let mode = text.lines().next().unwrap_or("").trim();
    if mode != "mirrored" {
        return Err(format!(
            "guacd runs in WSL, which needs networkingMode=mirrored (now: {}) so that it \
             stays on loopback; set it in .wslconfig and restart WSL",
            if mode.is_empty() { "unknown" } else { mode }
        ));
    }
    if !text.lines().any(|l| l.trim() == "guacd-ok") {
        return Err("WSL cannot run the installed guacd".into());
    }
    Ok(())
}

// --------------------------------------------------------------- servers

/// A guacd we started, listening on loopback.
struct Server {
    port: u16,
    child: tokio::process::Child,
}

fn servers() -> &'static tokio::sync::Mutex<HashMap<Flavor, Server>> {
    static S: OnceLock<tokio::sync::Mutex<HashMap<Flavor, Server>>> = OnceLock::new();
    S.get_or_init(Default::default)
}

/// The command that runs guacd in the foreground on `127.0.0.1:port`.
pub fn guacd_command(
    install: &Install,
    port: u16,
) -> (PathBuf, Vec<String>, Vec<(String, String)>) {
    let listen = [
        "-f".to_string(),
        "-b".into(),
        "127.0.0.1".into(),
        "-l".into(),
        port.to_string(),
        "-L".into(),
        "info".into(),
    ];
    match &install.wsl {
        Some(w) => {
            let mut args = vec![
                "-e".to_string(),
                "env".into(),
                format!("LD_LIBRARY_PATH={}", w.lib),
                w.program.clone(),
            ];
            args.extend(listen);
            (PathBuf::from("wsl.exe"), args, vec![])
        }
        None => {
            let env = install
                .lib
                .as_ref()
                .map(|l| vec![("LD_LIBRARY_PATH".to_string(), l.display().to_string())])
                .unwrap_or_default();
            (install.program.clone(), listen.to_vec(), env)
        }
    }
}

fn free_port() -> std::io::Result<u16> {
    let l = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    Ok(l.local_addr()?.port())
}

/// The port of a running guacd for `flavor`, starting one if needed.
pub async fn ensure_server(flavor: Flavor) -> Result<u16, String> {
    let install = detect(flavor)?;
    let mut map = servers().lock().await;
    if let Some(s) = map.get_mut(&flavor) {
        if matches!(s.child.try_wait(), Ok(None)) {
            return Ok(s.port);
        }
        map.remove(&flavor);
    }
    let port = free_port().map_err(|e| format!("no free port for guacd: {e}"))?;
    let (program, args, env) = guacd_command(&install, port);
    let mut cmd = tokio::process::Command::new(&program);
    cmd.args(&args)
        .envs(env)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("could not start guacd: {e}"))?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        if TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
            break;
        }
        if let Ok(Some(st)) = child.try_wait() {
            return Err(format!("guacd exited at start ({st})"));
        }
        if tokio::time::Instant::now() > deadline {
            let _ = child.kill().await;
            return Err("guacd did not start listening".into());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    tracing::info!(port, flavor = flavor.protocol(), "guacd started");
    map.insert(flavor, Server { port, child });
    Ok(port)
}

/// Stop the guacd servers we started (daemon shutdown and tests). Under
/// WSL, killing `wsl.exe` does not always end the Linux process, so it is
/// also stopped by its listening port.
pub async fn stop_servers() {
    let mut map = servers().lock().await;
    for (flavor, mut s) in map.drain() {
        let _ = s.child.kill().await;
        if let Ok(Install { wsl: Some(w), .. }) = detect(flavor) {
            let _ = tokio::process::Command::new("wsl.exe")
                .args(["-e", "pkill", "-f"])
                .arg(format!("{} -f -b 127.0.0.1 -l {} ", w.program, s.port))
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .await;
        }
    }
}

// --------------------------------------------------------------- engines

/// A guacd engine for one protocol.
pub struct Guacd(pub Flavor);

impl DisplayEngine for Guacd {
    fn id(&self) -> &'static str {
        match self.0 {
            Flavor::Vnc => "vnc:guacd",
            Flavor::Spice => "spice:guacd",
        }
    }

    fn label(&self) -> &'static str {
        match self.0 {
            Flavor::Vnc => "Browser (VNC via guacd)",
            Flavor::Spice => "Browser (SPICE via guacd, experimental)",
        }
    }

    fn capabilities(&self, spec: &VmSpec) -> EngineCaps {
        EngineCaps {
            // guacd carries the clipboard over VNC (QEMU's vdagent) and SPICE.
            clipboard: match self.0 {
                Flavor::Vnc => spec.display.vdagent,
                Flavor::Spice => true,
            },
            keys: true,
            scale: true,
            fullscreen: true,
            screenshot: spec.display.device.is_some(),
            view_only: true,
            take_control: true,
            ..EngineCaps::default()
        }
    }

    fn available(&self, sv: &Supervisor, vm: &str, spec: &VmSpec) -> Result<(), String> {
        match self.0 {
            Flavor::Vnc => {
                if !spec.display.vnc {
                    return Err("VNC is turned off for this VM".into());
                }
                if spec.display.device.is_none() {
                    return Err("the VM has no display device (headless)".into());
                }
            }
            Flavor::Spice => {
                if !spec.display.spice {
                    return Err(
                        "SPICE is off for this VM; turn it on in its display settings".into(),
                    );
                }
            }
        }
        detect(self.0)?;
        target_of(sv, vm, self.0).map(|_| ())
    }

    fn attach(&self, app: &App, vm: &str, read_only: bool) -> Result<Attachment, ApiError> {
        let (ticket, viewer) = app
            .consoles
            .issue(vm, ConsoleKind::Vnc, read_only)
            .map_err(|m| ApiError(StatusCode::CONFLICT, m))?;
        Ok(Attachment::Websocket {
            path: format!("/ws/guac/{}/{vm}", self.0.protocol()),
            protocol: crate::consoles::ticket_protocol_for(&ticket),
            viewer_id: Some(viewer),
            read_only,
            // The daemon logs guacd in; the browser never sees a password.
            vnc_password: None,
        })
    }
}

/// Where the running VM's display listens, as guacd should reach it.
enum Upstream {
    Tcp(Target),
    /// VNC on a unix socket (Linux): bridged through a one-shot loopback
    /// TCP listener, since guacd speaks VNC over TCP only.
    Unix(String),
}

fn target_of(sv: &Supervisor, vm: &str, flavor: Flavor) -> Result<Upstream, String> {
    match flavor {
        Flavor::Vnc => match sv.vnc_of(vm).ok_or("the VM is not running")? {
            VncInfo::Tcp { port, password } => Ok(Upstream::Tcp(Target {
                port,
                password: Some(password),
            })),
            VncInfo::Unix { path } => Ok(Upstream::Unix(path)),
        },
        Flavor::Spice => {
            if sv.live_qmp(vm).is_none() {
                return Err("the VM is not running".into());
            }
            let s = crate::spice::lookup(&sv.store, vm)
                .ok_or("this run was started without SPICE; restart the VM")?;
            Ok(Upstream::Tcp(Target {
                port: s.port,
                password: Some(s.password),
            }))
        }
    }
}

/// A one-shot loopback VNC endpoint in front of QEMU's unix-socket VNC
/// (Linux), for guacd, which speaks VNC over TCP only.
///
/// QEMU's unix socket has no password; only file permissions protect it.
/// A loopback port is open to every local user, and guacd itself is a
/// generic proxy any local user can drive, so the bridge acts as a VNC
/// server first: it demands VNC authentication with a fresh one-time
/// password (given only to our guacd session) and only after that opens
/// QEMU's socket. A connection that fails authentication is closed and the
/// bridge keeps waiting until its 30 s window ends.
async fn bridge_unix(path: String) -> std::io::Result<(u16, String)> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let password: String = (0..8)
        .map(|_| char::from(b'a' + rand::random::<u8>() % 26))
        .collect();
    let pw = password.clone();
    tokio::spawn(async move {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        let tcp = loop {
            let Ok(Ok((mut tcp, peer))) =
                tokio::time::timeout_at(deadline, listener.accept()).await
            else {
                return;
            };
            match tokio::time::timeout(Duration::from_secs(10), rfb_authenticate(&mut tcp, &pw))
                .await
            {
                Ok(Ok(())) => break tcp,
                _ => tracing::warn!(%peer, "refused a VNC bridge connection without the password"),
            }
        };
        drop(listener);
        let Ok(mut unix) = qemu_ui_qmp::transport::connect_unix(Path::new(&path)).await else {
            return;
        };
        if rfb_open_upstream(&mut unix).await.is_err() {
            return;
        }
        let _ = tcp.set_nodelay(true);
        let (mut tr, mut tw) = tokio::io::split(tcp);
        let (mut ur, mut uw) = tokio::io::split(unix);
        tokio::select! {
            _ = tokio::io::copy(&mut tr, &mut uw) => {},
            _ = tokio::io::copy(&mut ur, &mut tw) => {},
        }
    });
    Ok((port, password))
}

/// Server side of RFB 3.8 up to SecurityResult, offering only VNC
/// authentication with `password`. The client's ClientInit then goes to
/// QEMU unchanged.
pub(crate) async fn rfb_authenticate<S>(s: &mut S, password: &str) -> std::io::Result<()>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    use std::io::{Error, ErrorKind};
    s.write_all(b"RFB 003.008\n").await?;
    let mut version = [0u8; 12];
    s.read_exact(&mut version).await?;
    if &version[..8] != b"RFB 003." {
        return Err(Error::new(ErrorKind::InvalidData, "not an RFB client"));
    }
    s.write_all(&[1, 2]).await?; // one security type: VNC authentication
    let mut choice = [0u8; 1];
    s.read_exact(&mut choice).await?;
    if choice[0] != 2 {
        return Err(Error::new(
            ErrorKind::PermissionDenied,
            "VNC authentication required",
        ));
    }
    let challenge: [u8; 16] = std::array::from_fn(|_| rand::random::<u8>());
    s.write_all(&challenge).await?;
    let mut response = [0u8; 16];
    s.read_exact(&mut response).await?;
    let expected = crate::recording::vnc_auth_response(password, &challenge);
    // Constant-time compare.
    let same = response
        .iter()
        .zip(expected)
        .fold(0u8, |d, (a, b)| d | (a ^ b))
        == 0;
    if !same {
        let reason = b"authentication failed";
        let mut msg = vec![0, 0, 0, 1];
        msg.extend((reason.len() as u32).to_be_bytes());
        msg.extend(reason);
        let _ = s.write_all(&msg).await;
        return Err(Error::new(
            ErrorKind::PermissionDenied,
            "wrong VNC password",
        ));
    }
    s.write_all(&[0, 0, 0, 0]).await
}

/// Client side of RFB 3.8 to QEMU's unix socket, up to SecurityResult
/// (security type None), so the authenticated client can continue with
/// ClientInit as if it had talked to QEMU directly.
async fn rfb_open_upstream<S>(s: &mut S) -> std::io::Result<()>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + ?Sized,
{
    use std::io::{Error, ErrorKind};
    let mut version = [0u8; 12];
    s.read_exact(&mut version).await?;
    s.write_all(b"RFB 003.008\n").await?;
    let mut n = [0u8; 1];
    s.read_exact(&mut n).await?;
    let mut types = vec![0u8; n[0] as usize];
    s.read_exact(&mut types).await?;
    if !types.contains(&1) {
        return Err(Error::new(
            ErrorKind::Unsupported,
            "QEMU's VNC socket wants authentication",
        ));
    }
    s.write_all(&[1]).await?;
    let mut result = [0u8; 4];
    s.read_exact(&mut result).await?;
    if result != [0, 0, 0, 0] {
        return Err(Error::new(
            ErrorKind::PermissionDenied,
            "QEMU refused the VNC session",
        ));
    }
    Ok(())
}

// ------------------------------------------------------------ WebSocket

pub fn ws_routes() -> Router<Arc<App>> {
    Router::new().route("/ws/guac/{flavor}/{id}", get(guac_ws))
}

async fn guac_ws(
    State(app): State<Arc<App>>,
    UrlPath((flavor, id)): UrlPath<(String, String)>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let Some(flavor) = Flavor::parse(&flavor) else {
        return ApiError(StatusCode::NOT_FOUND, "unknown guacd protocol".into()).into_response();
    };
    let (proto, ticket) = match crate::consoles::authorize(&app, &headers, &id, ConsoleKind::Vnc) {
        Ok(p) => p,
        Err(r) => return r.into_response(),
    };
    let upstream = match target_of(&app.supervisor, &id, flavor) {
        Ok(u) => u,
        Err(m) => return ApiError(StatusCode::CONFLICT, m).into_response(),
    };
    ws.protocols([proto]).on_upgrade(move |socket| async move {
        let target = match upstream {
            Upstream::Tcp(t) => t,
            Upstream::Unix(path) => match bridge_unix(path).await {
                Ok((port, password)) => Target {
                    port,
                    password: Some(password),
                },
                Err(e) => {
                    return crate::consoles::close_with(socket, &format!("VNC unavailable: {e}"))
                        .await;
                }
            },
        };
        let port = match ensure_server(flavor).await {
            Ok(p) => p,
            Err(m) => return crate::consoles::close_with(socket, &m).await,
        };
        app.consoles.join(&id, &ticket);
        publish_presence(&app, &id);
        if let Err(e) = session(
            socket,
            port,
            flavor,
            &target,
            &app,
            &id,
            ticket.viewer,
            ticket.read_only,
        )
        .await
        {
            tracing::debug!(vm = %id, "guacd session ended: {e}");
        }
        app.consoles.leave(&id, ticket.viewer);
        publish_presence(&app, &id);
    })
}

/// The browser's opening instruction: `size` with its display size.
fn initial_size(ins: Option<&Instruction>) -> (String, String, String) {
    match ins {
        Some(i) if i.opcode() == "size" && i.elements.len() >= 3 => {
            let num = |s: &String, d: &str, max: u32| {
                s.parse::<u32>()
                    .ok()
                    .filter(|n| (1..=max).contains(n))
                    .map_or(d.to_string(), |n| n.to_string())
            };
            (
                num(&i.elements[1], "1024", 8192),
                num(&i.elements[2], "768", 8192),
                i.elements.get(3).map_or("96".into(), |d| num(d, "96", 600)),
            )
        }
        _ => ("1024".into(), "768".into(), "96".into()),
    }
}

/// Read guacd's next instruction during the handshake.
async fn read_instruction(
    up: &mut tokio::net::tcp::OwnedReadHalf,
    parser: &mut Parser,
    queue: &mut std::collections::VecDeque<Instruction>,
) -> Result<Instruction, String> {
    let mut buf = vec![0u8; 8192];
    loop {
        if let Some(i) = queue.pop_front() {
            return Ok(i);
        }
        let n = tokio::time::timeout(Duration::from_secs(20), up.read(&mut buf))
            .await
            .map_err(|_| "guacd did not answer".to_string())?
            .map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("guacd closed the connection".into());
        }
        queue.extend(parser.push_bytes(&buf[..n])?);
    }
}

#[allow(clippy::too_many_arguments)]
async fn session(
    socket: WebSocket,
    guacd_port: u16,
    flavor: Flavor,
    target: &Target,
    app: &App,
    vm: &str,
    viewer: u64,
    read_only: bool,
) -> Result<(), String> {
    let (mut ws_tx, mut ws_rx) = socket.split();
    // The browser speaks first with its size (our tunnel sends it).
    let mut browser = Parser::default();
    let mut early = std::collections::VecDeque::new();
    let first = tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(Ok(msg)) = ws_rx.next().await {
            let ins = match msg {
                Message::Text(t) => browser.push_str(t.as_str()),
                Message::Binary(b) => browser.push_bytes(&b),
                Message::Close(_) => return None,
                _ => continue,
            };
            match ins {
                Ok(v) if !v.is_empty() => {
                    let mut v = std::collections::VecDeque::from(v);
                    let f = v.pop_front();
                    early.extend(v);
                    return f;
                }
                Ok(_) => continue,
                Err(_) => return None,
            }
        }
        None
    })
    .await
    .ok()
    .flatten();
    let (w, h, dpi) = initial_size(first.as_ref());

    let tcp = TcpStream::connect(("127.0.0.1", guacd_port))
        .await
        .map_err(|e| format!("guacd unreachable: {e}"))?;
    let _ = tcp.set_nodelay(true);
    let (mut up_r, mut up_w) = tcp.into_split();
    let mut up_parser = Parser::default();
    let mut up_queue = std::collections::VecDeque::new();

    // Handshake: select → args → size/audio/video/image/timezone → connect → ready.
    let send = |s: String| s.into_bytes();
    up_w.write_all(&send(encode(&["select", flavor.protocol()])))
        .await
        .map_err(|e| e.to_string())?;
    let args = read_instruction(&mut up_r, &mut up_parser, &mut up_queue).await?;
    if args.opcode() != "args" {
        return Err(format!("guacd answered '{}' to select", args.opcode()));
    }
    let names: Vec<String> = args.elements[1..].to_vec();
    let mut hello = String::new();
    hello.push_str(&encode(&["size", &w, &h, &dpi]));
    hello.push_str(&encode(&["audio"]));
    hello.push_str(&encode(&["video"]));
    hello.push_str(&encode(&["image", "image/png", "image/jpeg", "image/webp"]));
    let mut connect = vec!["connect".to_string()];
    connect.extend(connect_values(flavor, &names, target, read_only));
    hello.push_str(&encode(&connect));
    up_w.write_all(hello.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    let ready = read_instruction(&mut up_r, &mut up_parser, &mut up_queue).await?;
    if ready.opcode() != "ready" {
        let why = ready.elements.get(1).cloned().unwrap_or_default();
        let _ = ws_tx
            .send(Message::Text(
                encode(&[
                    "error",
                    &format!("guacd refused the connection: {why}"),
                    "519",
                ])
                .into(),
            ))
            .await;
        return Err(format!("guacd: {} {why}", ready.opcode()));
    }
    // guacamole-common-js tunnels learn their UUID from the empty opcode.
    let uuid = ready
        .elements
        .get(1)
        .cloned()
        .unwrap_or_else(|| "qemu-ui".into());
    ws_tx
        .send(Message::Text(encode(&["", &uuid]).into()))
        .await
        .map_err(|e| e.to_string())?;
    // Anything guacd already sent after `ready`.
    let pending: String = up_queue.drain(..).map(|i| i.raw).collect();
    if !pending.is_empty() {
        ws_tx
            .send(Message::Text(pending.into()))
            .await
            .map_err(|e| e.to_string())?;
    }

    let (close_tx, mut close_rx) = mpsc::channel::<String>(1);
    let to_browser = async {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            tokio::select! {
                n = up_r.read(&mut buf) => match n {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        // Whole instructions per WebSocket message.
                        let Ok(ins) = up_parser.push_bytes(&buf[..n]) else { break };
                        if ins.is_empty() { continue; }
                        let text: String = ins.into_iter().map(|i| i.raw).collect();
                        if ws_tx.send(Message::Text(text.into())).await.is_err() {
                            break;
                        }
                    }
                },
                reason = close_rx.recv() => {
                    let reason = reason.unwrap_or_default();
                    let _ = ws_tx
                        .send(Message::Text(encode(&["error", &reason, "521"]).into()))
                        .await;
                    let _ = ws_tx
                        .send(Message::Close(Some(CloseFrame {
                            code: 4000,
                            reason: reason.into(),
                        })))
                        .await;
                    break;
                }
            }
        }
        let _ = ws_tx.close().await;
    };
    let to_guacd = async {
        let forward = |ins: Instruction, out: &mut String| {
            let op = ins.opcode().to_string();
            if !allowed_from_browser(&op) {
                return;
            }
            if is_input(&op) && !app.consoles.admit_input(vm, viewer) {
                return;
            }
            out.push_str(&ins.raw);
        };
        let mut out = String::new();
        for ins in early.drain(..) {
            forward(ins, &mut out);
        }
        if !out.is_empty() && up_w.write_all(out.as_bytes()).await.is_err() {
            return;
        }
        while let Some(Ok(msg)) = ws_rx.next().await {
            let parsed = match msg {
                Message::Text(t) => browser.push_str(t.as_str()),
                Message::Binary(b) => browser.push_bytes(&b),
                Message::Close(_) => break,
                _ => continue,
            };
            let Ok(list) = parsed else {
                let _ = close_tx
                    .send("the viewer sent a malformed stream".into())
                    .await;
                break;
            };
            let mut out = String::new();
            for ins in list {
                forward(ins, &mut out);
            }
            if !out.is_empty() && up_w.write_all(out.as_bytes()).await.is_err() {
                break;
            }
        }
        let _ = up_w.write_all(encode(&["disconnect"]).as_bytes()).await;
        let _ = up_w.shutdown().await;
    };
    let watchdog = async {
        let mut tick = tokio::time::interval(Duration::from_millis(500));
        loop {
            tick.tick().await;
            if let Some(reason) = app.consoles.must_close(vm, viewer) {
                let _ = close_tx.send(reason).await;
                return std::future::pending::<()>().await;
            }
        }
    };
    tokio::select! {
        _ = to_browser => {},
        _ = to_guacd => {},
        _ = watchdog => {},
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_code_point_lengths() {
        assert_eq!(encode(&["size", "1024", "768"]), "4.size,4.1024,3.768;");
        assert_eq!(encode(&["", "abc"]), "0.,3.abc;");
        assert_eq!(encode(&["key", "ä€😀"]), "3.key,3.ä€😀;");
    }

    #[test]
    fn parses_across_chunks_and_utf8_boundaries() {
        let text = format!("{}{}", encode(&["name", "ä€😀"]), encode(&["sync", "123"]));
        let bytes = text.as_bytes();
        let mut p = Parser::default();
        let mut got = Vec::new();
        for b in bytes {
            got.extend(p.push_bytes(std::slice::from_ref(b)).unwrap());
        }
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].elements, ["name", "ä€😀"]);
        assert_eq!(got[0].raw, encode(&["name", "ä€😀"]));
        assert_eq!(got[1].opcode(), "sync");
    }

    #[test]
    fn rejects_malformed_streams() {
        assert!(Parser::default().push_str("x.size;").is_err());
        assert!(Parser::default().push_str("4.size:").is_err());
        assert!(
            Parser::default()
                .push_str("99999999999999999999.a;")
                .is_err()
        );
        // Incomplete is fine.
        assert!(Parser::default().push_str("4.si").unwrap().is_empty());
        assert!(Parser::default().push_str("12").unwrap().is_empty());
    }

    #[test]
    fn input_is_gated_and_control_opcodes_dropped() {
        for op in ["mouse", "key", "clipboard", "size", "touch", "file", "blob"] {
            assert!(is_input(op) && allowed_from_browser(op), "{op}");
        }
        for op in ["sync", "ack", "nop"] {
            assert!(!is_input(op) && allowed_from_browser(op), "{op}");
        }
        for op in ["select", "connect", "disconnect", "args", "ready", ""] {
            assert!(!allowed_from_browser(op), "{op}");
        }
    }

    #[test]
    fn connect_values_follow_guacd_args() {
        let args: Vec<String> = [
            "VERSION_1_5_0",
            "hostname",
            "port",
            "read-only",
            "password",
            "swap-red-blue",
            "cursor",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let t = Target {
            port: 6001,
            password: Some("pw".into()),
        };
        assert_eq!(
            connect_values(Flavor::Vnc, &args, &t, true),
            [
                "VERSION_1_5_0",
                "127.0.0.1",
                "6001",
                "true",
                "pw",
                "",
                "local"
            ]
        );
        let v = connect_values(
            Flavor::Vnc,
            &args,
            &Target {
                port: 1,
                password: None,
            },
            false,
        );
        assert_eq!(v[3], "", "not read-only");
        assert_eq!(v[4], "", "no password");
    }

    #[test]
    fn size_comes_from_the_browser_within_bounds() {
        let p = |s: &str| Parser::default().push_str(s).unwrap().pop();
        assert_eq!(
            initial_size(p(&encode(&["size", "1280", "800", "120"])).as_ref()),
            ("1280".into(), "800".into(), "120".into())
        );
        assert_eq!(
            initial_size(p(&encode(&["size", "0", "99999"])).as_ref()),
            ("1024".into(), "768".into(), "96".into())
        );
        assert_eq!(initial_size(None).0, "1024");
    }

    #[test]
    fn wsl_paths_and_verdicts() {
        assert_eq!(
            wsl_path(Path::new(r"D:\proj\.tools\guacd\sbin\guacd")).as_deref(),
            Some("/mnt/d/proj/.tools/guacd/sbin/guacd")
        );
        assert_eq!(wsl_path(Path::new("/usr/sbin/guacd")), None);
        assert!(wsl_verdict("mirrored\nguacd-ok\n").is_ok());
        assert!(
            wsl_verdict("nat\nguacd-ok\n")
                .unwrap_err()
                .contains("mirrored")
        );
        assert!(
            wsl_verdict("mirrored\n")
                .unwrap_err()
                .contains("cannot run")
        );
    }

    /// A client of the bridge: RFB 3.8 with VNC authentication (`Some`) or
    /// asking for no authentication (`None`). Returns the SecurityResult.
    async fn bridge_client<S>(s: &mut S, password: Option<&str>) -> std::io::Result<u32>
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    {
        let mut v = [0u8; 12];
        s.read_exact(&mut v).await?;
        s.write_all(
            b"RFB 003.008
",
        )
        .await?;
        let mut n = [0u8; 1];
        s.read_exact(&mut n).await?;
        let mut types = vec![0u8; n[0] as usize];
        s.read_exact(&mut types).await?;
        assert_eq!(types, [2], "only VNC authentication is offered");
        let Some(pw) = password else {
            s.write_all(&[1]).await?;
            let mut r = [0u8; 4];
            s.read_exact(&mut r).await?;
            return Ok(u32::from_be_bytes(r));
        };
        s.write_all(&[2]).await?;
        let mut challenge = [0u8; 16];
        s.read_exact(&mut challenge).await?;
        s.write_all(&crate::recording::vnc_auth_response(pw, &challenge))
            .await?;
        let mut r = [0u8; 4];
        s.read_exact(&mut r).await?;
        Ok(u32::from_be_bytes(r))
    }

    #[test]
    fn the_vnc_bridge_demands_its_one_time_password() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            for (given, ok) in [
                (Some("secretpw"), true),
                (Some("wrongpw1"), false),
                (None, false),
            ] {
                let (mut server, mut client) = tokio::io::duplex(4096);
                let srv =
                    tokio::spawn(async move { rfb_authenticate(&mut server, "secretpw").await });
                let res = bridge_client(&mut client, given).await;
                let srv = srv.await.unwrap();
                assert_eq!(srv.is_ok(), ok, "{given:?}");
                if ok {
                    assert_eq!(res.unwrap(), 0);
                } else if given.is_some() {
                    assert_eq!(res.unwrap(), 1, "SecurityResult failed");
                }
            }
        });
    }

    /// A real bridge: a connection without the password never reaches the
    /// socket behind it; one with the password gets QEMU's side.
    #[cfg(unix)]
    #[test]
    fn bridge_without_the_password_is_refused() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let dir = std::env::temp_dir().join(format!("qui-bridge-{}", std::process::id()));
            let _ = std::fs::create_dir_all(&dir);
            let sock = dir.join("vnc.sock");
            let _ = std::fs::remove_file(&sock);
            // A fake QEMU: RFB 3.8, security None, then a marker byte.
            let l = tokio::net::UnixListener::bind(&sock).unwrap();
            let reached = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let r2 = reached.clone();
            tokio::spawn(async move {
                while let Ok((mut s, _)) = l.accept().await {
                    r2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let _ = s
                        .write_all(
                            b"RFB 003.008
",
                        )
                        .await;
                    let mut v = [0u8; 12];
                    let _ = s.read_exact(&mut v).await;
                    let _ = s.write_all(&[1, 1]).await;
                    let mut c = [0u8; 1];
                    let _ = s.read_exact(&mut c).await;
                    let _ = s.write_all(&[0, 0, 0, 0, 0x42]).await;
                }
            });
            let (port, pw) = bridge_unix(sock.display().to_string()).await.unwrap();

            let mut bad = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            assert_eq!(
                bridge_client(&mut bad, None).await.ok(),
                None,
                "no-auth must not succeed"
            );
            let mut wrong = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            assert_eq!(
                bridge_client(&mut wrong, Some("nopenope")).await.unwrap(),
                1
            );
            assert_eq!(
                reached.load(std::sync::atomic::Ordering::SeqCst),
                0,
                "QEMU untouched"
            );

            let mut good = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            assert_eq!(bridge_client(&mut good, Some(&pw)).await.unwrap(), 0);
            let mut marker = [0u8; 1];
            tokio::time::timeout(Duration::from_secs(5), good.read_exact(&mut marker))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(marker, [0x42]);
            assert_eq!(reached.load(std::sync::atomic::Ordering::SeqCst), 1);
            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn guacd_listens_on_loopback_only() {
        let native = Install {
            program: PathBuf::from("/opt/guacd/sbin/guacd"),
            lib: Some(PathBuf::from("/opt/guacd/lib")),
            wsl: None,
        };
        let (prog, args, env) = guacd_command(&native, 4822);
        assert_eq!(prog, PathBuf::from("/opt/guacd/sbin/guacd"));
        assert_eq!(args, ["-f", "-b", "127.0.0.1", "-l", "4822", "-L", "info"]);
        assert_eq!(env[0].0, "LD_LIBRARY_PATH");
        let wsl = Install {
            wsl: Some(WslPaths {
                program: "/mnt/d/x/sbin/guacd".into(),
                lib: "/mnt/d/x/lib".into(),
            }),
            ..native
        };
        let (prog, args, _) = guacd_command(&wsl, 4823);
        assert_eq!(prog, PathBuf::from("wsl.exe"));
        assert_eq!(
            &args[..4],
            [
                "-e",
                "env",
                "LD_LIBRARY_PATH=/mnt/d/x/lib",
                "/mnt/d/x/sbin/guacd"
            ]
        );
        assert!(args.windows(2).any(|w| w == ["-b", "127.0.0.1"]));
    }
}

/// End to end through guacd: a small VM's VNC display is attached as
/// `vnc:guacd`, the daemon does the handshake, and the browser side gets
/// its tunnel UUID and drawing instructions. Skipped without QEMU or guacd.
#[cfg(test)]
mod real {
    use super::*;
    use crate::supervisor::test_support::*;
    use qemu_ui_core::vm::VmState;
    use tokio_tungstenite::tungstenite::Message as WsMsg;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    use tokio_tungstenite::tungstenite::http::HeaderValue;

    async fn post(addr: std::net::SocketAddr, path: String) -> serde_json::Value {
        tokio::task::spawn_blocking(move || {
            use std::io::{Read, Write};
            let mut s = std::net::TcpStream::connect(addr).unwrap();
            write!(
                s,
                "POST {path} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {}\r\n\
                 Content-Length: 0\r\nConnection: close\r\n\r\n",
                "t".repeat(64)
            )
            .unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).unwrap();
            let body = out
                .split_once("\r\n\r\n")
                .map_or("", |(_, b)| b)
                .to_string();
            serde_json::from_str(&body).unwrap_or(serde_json::json!({ "raw": out }))
        })
        .await
        .unwrap()
    }

    #[test]
    fn vnc_through_guacd_reaches_the_browser() {
        run(Flavor::Vnc);
    }

    /// The experimental SPICE build (GUACAMOLE-261), when it and a SPICE-capable
    /// QEMU are both present.
    #[test]
    fn spice_through_guacd_reaches_the_browser() {
        run(Flavor::Spice);
    }

    /// The guacd servers are process-wide; one scenario at a time.
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn run(flavor: Flavor) {
        let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (Some(qemu), Some(img)) = (find("qemu-system-x86_64"), find("qemu-img")) else {
            eprintln!("skipping: qemu not found");
            return;
        };
        if let Err(why) = detect(flavor) {
            eprintln!("skipping: {why}");
            return;
        }
        let data = short_data_dir(&format!("guac-{}", flavor.protocol()));
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let caps = host_caps(&qemu, &img).await;
            let sv = make(&data, &caps).await;
            if flavor == Flavor::Spice && !caps.binaries[0].backends.has_spice() {
                eprintln!("skipping: this QEMU has no SPICE");
                return;
            }
            let id = small_vm(&sv, &caps, "guac").await;
            if flavor == Flavor::Spice {
                let mut spec = sv.detail(&id).ok().unwrap().spec;
                spec.display.spice = true;
                sv.update(&id, spec)
                    .await
                    .map_err(|e| format!("{e:?}"))
                    .unwrap();
            }
            sv.start(&id).await.map_err(|e| format!("{e:?}")).unwrap();
            let app = crate::api::App::new(sv.scanner.clone(), sv.clone(), "t".repeat(64));
            let router = crate::api::router(app.clone(), None);
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

            let scenario = async {
                let a = post(
                    addr,
                    format!(
                        "/api/v1/vms/{id}/display/{}:guacd/attach",
                        flavor.protocol()
                    ),
                )
                .await;
                assert_eq!(a["transport"], "websocket", "{a}");
                assert!(
                    a["vnc_password"].is_null(),
                    "the password stays server-side"
                );
                let path = a["path"].as_str().unwrap().to_string();
                assert!(
                    path.starts_with(&format!("/ws/guac/{}/", flavor.protocol())),
                    "{path}"
                );

                // Without the ticket the socket is refused.
                let bare = format!("ws://{addr}{path}").into_client_request().unwrap();
                assert!(tokio_tungstenite::connect_async(bare).await.is_err());

                let mut req = format!("ws://{addr}{path}").into_client_request().unwrap();
                req.headers_mut().insert(
                    "sec-websocket-protocol",
                    HeaderValue::from_str(a["protocol"].as_str().unwrap()).unwrap(),
                );
                let (mut ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
                ws.send(WsMsg::Text(encode(&["size", "800", "600", "96"]).into()))
                    .await
                    .unwrap();
                let mut parser = Parser::default();
                let mut seen = Vec::<String>::new();
                let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
                while !(seen.iter().any(|o| o.is_empty())
                    && seen.iter().any(|o| o == "img" || o == "png" || o == "blob"))
                {
                    let m = tokio::time::timeout_at(deadline, ws.next())
                        .await
                        .unwrap_or_else(|_| panic!("no frame through guacd; saw {seen:?}"))
                        .expect("socket closed")
                        .unwrap();
                    if let WsMsg::Text(t) = m {
                        for i in parser.push_str(t.as_str()).unwrap() {
                            assert_ne!(i.opcode(), "error", "guacd error: {:?}", i.elements);
                            seen.push(i.opcode().to_string());
                        }
                    }
                }
                assert_eq!(
                    seen.first().map(String::as_str),
                    Some(""),
                    "tunnel UUID first"
                );
                let _ = ws.close(None).await;
            };
            let res = tokio::time::timeout(Duration::from_secs(180), scenario).await;
            stop_servers().await;
            sv.force_stop(&id)
                .await
                .map_err(|e| format!("{e:?}"))
                .unwrap();
            wait_state(&sv, &id, VmState::Stopped).await;
            res.expect("guacd scenario timed out");
        });
        drop(rt);
        let _ = std::fs::remove_dir_all(&data);
    }
}
