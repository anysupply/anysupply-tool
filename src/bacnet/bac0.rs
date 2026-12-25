// BACnet engine backed by the Python library BAC0, run as a child process (bac0_bridge.py).

use super::proto::*;
use serde_json::{json, Value as Json};
use std::io::{BufRead, BufReader, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::time::Duration;

const BRIDGE: &str = include_str!("bac0_bridge.py");
const PACKAGES: [&str; 2] = ["BAC0==2026.7.25", "bacpypes3==0.2.2"];

fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(program);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000); // CREATE_NO_WINDOW
    c
}

fn venv_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        // Not in AppData: Python from the Microsoft Store writes there to a private copy of the
        // folder, which this program does not see.
        let home = std::env::var_os("USERPROFILE")?;
        return Some(PathBuf::from(home).join(".anysupply-tool").join("bac0-venv"));
    }
    crate::ui_util::data_dir("LOCALAPPDATA").map(|d| d.join("bac0-venv"))
}

fn venv_python(venv: &Path) -> PathBuf {
    if cfg!(windows) { venv.join("Scripts").join("python.exe") } else { venv.join("bin").join("python3") }
}

/// Written after a complete installation, so a half-finished one is not used.
fn marker(venv: &Path) -> PathBuf {
    venv.join("anysupply-packages.txt")
}

/// Python interpreter that has BAC0, if it is installed. `ANYSUPPLY_BAC0_PYTHON` overrides it.
fn python() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("ANYSUPPLY_BAC0_PYTHON") {
        return Some(p.into());
    }
    let venv = venv_dir()?;
    let ok = std::fs::read_to_string(marker(&venv)).is_ok_and(|s| s == PACKAGES.join("\n"));
    Some(venv_python(&venv)).filter(|p| ok && p.exists())
}

pub fn is_installed() -> bool {
    python().is_some()
}

/// Finds a Python 3.10+ interpreter. Apps started from Finder have a minimal PATH, so the
/// usual install folders are tried too.
fn find_base_python() -> Option<PathBuf> {
    let names: &[&str] = if cfg!(windows) {
        &["python", "py", "python3"]
    } else {
        &["python3", "/opt/homebrew/bin/python3", "/usr/local/bin/python3"]
    };
    names.iter().find_map(|n| {
        let out = command(n)
            .args(["-I", "-c", "import sys; assert sys.version_info >= (3, 10); print(sys.executable)"])
            .output()
            .ok()?;
        let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (out.status.success() && !path.is_empty()).then(|| path.into())
    })
}

/// Creates a private virtual environment and installs BAC0 from PyPI into it.
pub fn install() -> Result<(), String> {
    let base = find_base_python().ok_or("Python 3.10 or newer was not found — install it from python.org first")?;
    let venv = venv_dir().ok_or("no folder for application data")?;
    let run = |c: &mut Command| {
        let out = c.output().map_err(|e| e.to_string())?;
        if out.status.success() {
            return Ok(());
        }
        let text = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(text.lines().last().unwrap_or("installation failed").to_string())
    };
    run(command(&base).args(["-I", "-m", "venv", "--clear"]).arg(&venv))?;
    run(command(venv_python(&venv)).args(["-I", "-m", "pip", "install", "--disable-pip-version-check"]).args(PACKAGES))?;
    std::fs::write(marker(&venv), PACKAGES.join("\n")).map_err(|e| e.to_string())
}

/// Address and prefix length of a local network interface.
type Interface = (Ipv4Addr, u32);

/// Local address the system uses to reach `target`; no packet is sent.
fn route_to(target: Ipv4Addr) -> Option<Ipv4Addr> {
    // The limited broadcast address has no route of its own: use the default route.
    let target = if target.is_broadcast() { Ipv4Addr::new(8, 8, 8, 8) } else { target };
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.set_broadcast(true).ok()?;
    s.connect((target, DEFAULT_PORT)).ok()?;
    match s.local_addr().ok()?.ip() {
        IpAddr::V4(ip) => Some(ip),
        _ => None,
    }
}

/// Picks the interface for `target` from all local ones; `routed` is the result of `route_to`.
fn pick_interface(target: Ipv4Addr, routed: Option<Ipv4Addr>, locals: &[Interface]) -> Option<Interface> {
    let bcast = |l: &Interface| subnet_broadcast(l.0, l.1);
    if let Some(l) = locals.iter().find(|l| bcast(l) == Some(target)) {
        return Some(*l);
    }
    let routed = routed.map(|ip| locals.iter().find(|l| l.0 == ip).copied().unwrap_or((ip, 32)));
    if target.is_broadcast() && routed.is_none_or(|l| bcast(&l).is_none()) {
        // No default route, or one through a VPN: use an interface that can broadcast.
        let mut usable = locals.iter().filter(|l| bcast(l).is_some());
        return usable.clone().find(|l| !l.0.is_link_local()).or_else(|| usable.next()).copied();
    }
    // Without a known subnet BAC0 gets a /32: unicast only.
    routed
}

fn local_interface(target: Ipv4Addr) -> Result<Interface, BacError> {
    let locals: Vec<Interface> = crate::ip_changer::local_ipv4()
        .into_iter()
        .filter_map(|(ip, prefix, _)| Some((ip.parse().ok()?, prefix.parse().ok()?)))
        .collect();
    pick_interface(target, route_to(target), &locals)
        .ok_or_else(|| BacError::Io(format!("No network interface can reach {target}")))
}

struct Bridge {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
    interface: Interface,
    port: u16,
}

impl Bridge {
    fn start(interface: Interface, port: u16) -> Result<Bridge, String> {
        let python = python().ok_or("BAC0 is not installed — press \"Install BAC0\"")?;
        let mut cmd = command(python);
        // BAC0 loads a .env file from the working directory: use a neutral one.
        cmd.current_dir(std::env::temp_dir());
        let mut child = cmd
            .args(["-I", "-c", BRIDGE, &format!("{}/{}", interface.0, interface.1), &port.to_string()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Cannot start Python: {e}"))?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let mut b = Bridge { child, stdin, lines, interface, port };
        match b.reply(Duration::from_secs(60)) {
            Ok(_) => Ok(b),
            Err(BacError::Io(e)) if e.contains("Address already in use") || e.contains("10048") => {
                Err(format!("UDP {port} is in use by another program — close it to use BAC0"))
            }
            Err(e) => Err(format!("Cannot start BAC0: {e}")),
        }
    }

    fn reply(&mut self, wait: Duration) -> Result<Json, BacError> {
        let line = self.lines.recv_timeout(wait).map_err(|e| {
            BacError::Io(match e {
                RecvTimeoutError::Timeout => "BAC0 does not answer".into(),
                RecvTimeoutError::Disconnected => "BAC0 stopped unexpectedly".into(),
            })
        })?;
        let v: Json = serde_json::from_str(&line).map_err(|e| BacError::Io(format!("BAC0: {e}")))?;
        match v.get("error") {
            Some(e) => Err(parse_error(e)),
            None => Ok(v),
        }
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        // Wait for the process so that the UDP port is free again.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn parse_error(e: &Json) -> BacError {
    let n = |k: &str| e.get(k).and_then(Json::as_u64);
    if let (Some(class), Some(code)) = (n("class"), n("code")) {
        BacError::Error { class: class as u32, code: code as u32 }
    } else if let Some(r) = n("reject") {
        BacError::Reject(r as u8)
    } else if let Some(r) = n("abort") {
        BacError::Abort(r as u8)
    } else if e.get("timeout").is_some() {
        BacError::Timeout
    } else {
        BacError::Io(e.get("message").and_then(Json::as_str).unwrap_or("unknown BAC0 error").to_string())
    }
}

fn parse_hex(s: &str) -> Option<Vec<u8>> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

fn invalid(what: &str) -> BacError {
    BacError::Invalid(format!("BAC0: {what}"))
}

/// Decodes the hex string of a property value, including its enclosing opening / closing tags.
fn parse_value(v: Option<&Json>) -> Result<Vec<Value>, BacError> {
    let bytes = v.and_then(Json::as_str).and_then(parse_hex).ok_or_else(|| invalid("missing value"))?;
    let mut pos = 0;
    match read_tag(&bytes, &mut pos)?.kind {
        TagKind::Open(n) => read_values(&bytes, &mut pos, n),
        _ => Err(invalid("value without opening tag")),
    }
}

fn parse_device(d: &Json) -> Option<Device> {
    let n = |k: &str| d.get(k).and_then(Json::as_u64).map(|v| v as u32);
    let net = match d.get("net")? {
        Json::Null => None,
        v => Some((v.get(0)?.as_u64()? as u16, parse_hex(v.get(1)?.as_str()?)?)),
    };
    Some(Device {
        instance: n("instance")?,
        addr: parse_addr(d.get("address")?.as_str()?).ok()?,
        net,
        max_apdu: n("max_apdu")?,
        segmentation: n("segmentation")?,
        vendor_id: n("vendor")?,
    })
}

fn ipv4(a: SocketAddr) -> Result<Ipv4Addr, BacError> {
    match a.ip() {
        IpAddr::V4(ip) => Ok(ip),
        _ => Err(BacError::Io("IPv4 only".into())),
    }
}

pub struct Bac0 {
    bridge: Option<Bridge>,
    port: u16,
    timeout: Duration,
    retries: u32,
}

impl Bac0 {
    /// Python is started by the first request, when the network interface to use is known.
    pub fn new(port: u16) -> Bac0 {
        Bac0 { bridge: None, port, timeout: Duration::from_secs(2), retries: 1 }
    }

    /// Starts BAC0 on `interface` and `port`, unless it already runs there.
    fn open(&mut self, interface: Interface, port: u16) -> Result<(), BacError> {
        if self.bridge.as_ref().is_none_or(|b| (b.interface, b.port) != (interface, port)) {
            self.bridge = None; // frees the port first
            self.bridge = Some(Bridge::start(interface, port).map_err(BacError::Io)?);
        }
        Ok(())
    }

    /// Makes sure that BAC0 runs on the interface that reaches `target`.
    fn open_for(&mut self, target: Ipv4Addr) -> Result<(), BacError> {
        // Listing the interfaces is slow on Windows (PowerShell) and this runs for every request:
        // do it only when the route has changed.
        let routed = route_to(target);
        if self.bridge.as_ref().is_some_and(|b| routed.is_none_or(|ip| ip == b.interface.0)) {
            return Ok(());
        }
        let port = self.bridge.as_ref().map_or(self.port, |b| b.port);
        self.open(local_interface(target)?, port)
    }

    /// Sends a request to the running bridge.
    fn call(&mut self, wait: Duration, request: Json) -> Result<Json, BacError> {
        let b = self.bridge.as_mut().ok_or_else(|| BacError::Io("BAC0 is not running".into()))?;
        let sent = writeln!(b.stdin, "{}", request).and_then(|_| b.stdin.flush());
        let r = match sent {
            Ok(()) => b.reply(wait),
            Err(e) => Err(BacError::Io(format!("BAC0 stopped: {e}"))),
        };
        // After a failure of the process itself start a fresh one next time.
        if matches!(r, Err(BacError::Io(_))) {
            self.bridge = None;
        }
        r
    }

    /// Sends a request for one device.
    fn ask(&mut self, dev: &Device, mut m: Json) -> Result<Json, BacError> {
        m["address"] = json!(dev.addr.to_string());
        m["net"] = match &dev.net {
            Some((n, mac)) => json!([n, mac.iter().map(|b| format!("{b:02x}")).collect::<String>()]),
            None => Json::Null,
        };
        m["timeout"] = json!(self.timeout.as_millis() as u64);
        m["retries"] = json!(self.retries);
        // Longer than BAC0's own timeout; segmented replies take more time.
        let wait = self.timeout * (self.retries + 1) + Duration::from_secs(30);
        self.open_for(ipv4(dev.addr)?)?;
        self.call(wait, m)
    }
}

impl Bus for Bac0 {
    fn set_timing(&mut self, timeout: Duration, retries: u32) {
        self.timeout = timeout;
        self.retries = retries;
    }

    fn who_is(&mut self, dest: SocketAddr, _: bool, range: Option<(u32, u32)>, wait: Duration) -> Result<Vec<Device>, BacError> {
        let target = ipv4(dest)?;
        let (ip, prefix) = local_interface(target)?;
        let local = target.is_broadcast() || subnet_broadcast(ip, prefix) == Some(target);
        // A local broadcast goes to the port BAC0 itself uses, and the replies come back to it.
        self.open((ip, prefix), if local { dest.port() } else { self.port })?;
        // One `wait` for the local network and one for all networks behind routers.
        let v = self.call(wait * 2 + Duration::from_secs(60), json!({
            "op": "who_is",
            "dest": (!local).then(|| dest.to_string()),
            "range": range.map(|r| [r.0, r.1]),
            "wait": wait.as_secs_f64(),
        }))?;
        let list = v.get("devices").and_then(Json::as_array).ok_or_else(|| invalid("missing devices"))?;
        list.iter().map(|d| parse_device(d).ok_or_else(|| invalid("bad device"))).collect()
    }

    fn read_property(&mut self, dev: &Device, obj: ObjectId, prop: u32, index: Option<u32>) -> Result<Vec<Value>, BacError> {
        let v = self.ask(dev, json!({"op": "read", "object": [obj.kind, obj.instance], "prop": prop, "index": index}))?;
        parse_value(v.get("value"))
    }

    fn read_multiple(&mut self, dev: &Device, obj: ObjectId, props: &[u32]) -> Result<PropResults, BacError> {
        let v = self.ask(dev, json!({"op": "read_multiple", "object": [obj.kind, obj.instance], "props": props}))?;
        let list = v.get("results").and_then(Json::as_array).ok_or_else(|| invalid("missing results"))?;
        list.iter()
            .map(|r| {
                let prop = r.get("prop").and_then(Json::as_u64).ok_or_else(|| invalid("missing property"))? as u32;
                Ok((prop, r.get("error").map_or_else(|| parse_value(r.get("value")), |e| Err(parse_error(e)))))
            })
            .collect()
    }

    fn write_property(&mut self, dev: &Device, obj: ObjectId, prop: u32, value: &[u8], priority: u8) -> Result<(), BacError> {
        let hex: String = value.iter().map(|b| format!("{b:02x}")).collect();
        let m = json!({"op": "write", "object": [obj.kind, obj.instance], "prop": prop, "value": hex, "priority": priority});
        self.ask(dev, m).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interface_for_target() {
        let ip = |s: &str| s.parse::<Ipv4Addr>().unwrap();
        let (vpn, auto, lan) = ((ip("10.8.0.2"), 32), (ip("169.254.10.5"), 16), (ip("192.168.0.7"), 24));
        let all = [vpn, auto, lan];
        let any = Ipv4Addr::BROADCAST;
        assert_eq!(pick_interface(any, Some(lan.0), &all), Some(lan));
        // Default route through a VPN, or no default route.
        assert_eq!(pick_interface(any, Some(vpn.0), &all), Some(lan));
        assert_eq!(pick_interface(any, None, &all), Some(lan));
        assert_eq!(pick_interface(any, None, &[vpn, auto]), Some(auto));
        assert_eq!(pick_interface(any, Some(vpn.0), &[vpn]), None);
        // Broadcast of a local subnet, whatever the route is.
        assert_eq!(pick_interface(ip("169.254.255.255"), Some(lan.0), &all), Some(auto));
        // Unicast follows the route.
        assert_eq!(pick_interface(ip("10.8.0.50"), Some(vpn.0), &all), Some(vpn));
        assert_eq!(pick_interface(ip("127.0.0.1"), Some(ip("127.0.0.1")), &all), Some((ip("127.0.0.1"), 32)));
        assert_eq!(pick_interface(ip("10.1.3.255"), None, &all), None);
    }
}
