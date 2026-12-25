// Gets what the BACnet page needs, before the program is used for the first time: BAC0 and a
// Python of its own, so that nothing has to be installed by hand and the Python of the computer
// does not matter.

use super::bac0::command;
use crate::i18n::{tr, trm};
use crate::ui_util;
use eframe::egui::{self, RichText};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

/// BAC0 and everything it needs, in the versions this program was tested with.
const PACKAGES: [&str; 6] =
    ["BAC0==2026.7.25", "bacpypes3==0.2.2", "aiosqlite==0.22.1", "colorama==0.4.6", "python-dotenv==1.2.4", "pytz==2026.6"];

/// A Python that runs from any folder (github.com/astral-sh/python-build-standalone).
struct Python {
    url: &'static str,
    size: u64,
    sha256: &'static str,
}

macro_rules! python {
    ($target:literal, $size:literal, $sha256:literal) => {
        Python {
            url: concat!(
                "https://github.com/astral-sh/python-build-standalone/releases/download/20261215/cpython-3.15.3%2B20261215-",
                $target,
                "-install_only_stripped.tar.gz"
            ),
            size: $size,
            sha256: $sha256,
        }
    };
}

const PYTHON: Python = match (cfg!(target_os = "macos"), cfg!(target_arch = "aarch64")) {
    (false, false) => python!("x86_64-pc-windows-msvc", 24898044, "54093039080d089b12c3f769ce81cbe7f5b1508de1b228acd9f336d5d41d01ae"),
    (false, true) => python!("aarch64-pc-windows-msvc", 23642987, "a42d463c7183f29fcdcacae8ffec343afd54d2479e0e756e60dae9b54e223254"),
    (true, true) => python!("aarch64-apple-darwin", 25304445, "84b278fa787bc1df60ca98b94e717170ac663718e63e0babaa5777d152578646"),
    (true, false) => python!("x86_64-apple-darwin", 25098297, "db6b7cd50c3ef04829f2d188d1ca78c4c3a5779f3dc9818229d83d08686ad198"),
};

const ARCHIVE: &str = "python.tar.gz";

/// The folder everything goes into. It can be copied to a computer without internet.
fn folder() -> Option<PathBuf> {
    let base = if cfg!(windows) {
        PathBuf::from(std::env::var_os("USERPROFILE")?).join(".anysupply-tool")
    } else {
        ui_util::data_dir("LOCALAPPDATA")?
    };
    Some(base.join("bac0-python"))
}

fn python_in(dir: &Path) -> PathBuf {
    if cfg!(windows) { dir.join("python.exe") } else { dir.join("bin").join("python3") }
}

/// Written at the very end, so a half-finished installation is not used.
fn marker(dir: &Path) -> PathBuf {
    dir.join("anysupply-packages.txt")
}

fn is_complete(dir: &Path) -> bool {
    std::fs::read_to_string(marker(dir)).is_ok_and(|s| s == PACKAGES.join("\n")) && python_in(dir).exists()
}

/// The Python that has BAC0, if it is there. `ANYSUPPLY_BAC0_PYTHON` overrides it.
pub fn python() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("ANYSUPPLY_BAC0_PYTHON") {
        return Some(p.into());
    }
    folder().filter(|d| is_complete(d)).map(|d| python_in(&d))
}

fn run(c: &mut Command) -> Result<(), String> {
    let out = c.output().map_err(|e| e.to_string())?;
    if out.status.success() {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&out.stderr).trim().to_string();
    Err(text.lines().last().unwrap_or("installation failed").to_string())
}

fn install(dir: &Path, source: &Python, step: &dyn Fn(&'static str)) -> Result<(), String> {
    let no_access = |e: std::io::Error| format!("Cannot write to {}: {e}", dir.display());
    if dir.exists() {
        std::fs::remove_dir_all(dir).map_err(no_access)?;
    }
    std::fs::create_dir_all(dir).map_err(no_access)?;

    step("Downloading Python");
    let file = dir.join(ARCHIVE);
    crate::updater::download(source.url, source.sha256, &file).map_err(|e| format!("Cannot download Python: {e}"))?;

    step("Unpacking Python");
    let tar = if cfg!(windows) { crate::updater::system32("tar.exe") } else { "/usr/bin/tar".into() };
    // Names without a folder: tar on Windows does not understand every letter in a path.
    run(command(tar).current_dir(dir).args(["-xzf", ARCHIVE, "--strip-components", "1"])).map_err(|e| format!("Cannot unpack Python: {e}"))?;
    let _ = std::fs::remove_file(file);

    step("Installing BAC0");
    let mut pip = command(python_in(dir));
    pip.args(["-I", "-m", "pip", "install", "--no-deps", "--no-input", "--disable-pip-version-check"]).args(PACKAGES);
    run(&mut pip).map_err(|e| format!("Cannot install BAC0: {e}"))?;
    std::fs::write(marker(dir), PACKAGES.join("\n")).map_err(no_access)
}

/// Installs unless another window of the program has just done it.
fn install_once(step: &dyn Fn(&'static str)) -> Result<(), String> {
    let dir = folder().ok_or("no folder for application data")?;
    let base = dir.parent().unwrap_or(&dir);
    let lock = || {
        std::fs::create_dir_all(base)?;
        let f = std::fs::File::create(base.join("bac0-python.lock"))?;
        f.lock()?;
        Ok(f)
    };
    let _lock = lock().map_err(|e: std::io::Error| format!("Cannot write to {}: {e}", base.display()))?;
    if is_complete(&dir) { Ok(()) } else { install(&dir, &PYTHON, step) }
}

#[derive(Clone, PartialEq)]
enum State {
    /// Not looked yet.
    Unknown,
    Running(&'static str),
    Ready,
    Failed(String),
}

static STATE: Mutex<State> = Mutex::new(State::Unknown);

fn set(ctx: &egui::Context, s: State) {
    *STATE.lock().unwrap() = s;
    ctx.request_repaint();
}

pub fn is_ready() -> bool {
    *STATE.lock().unwrap() == State::Ready
}

/// Looks whether everything is there and gets it in the background if it is not.
pub fn start(ctx: &egui::Context) {
    let mut state = STATE.lock().unwrap();
    if matches!(*state, State::Running(_)) {
        return;
    }
    if python().is_some() {
        *state = State::Ready;
        return;
    }
    *state = State::Running("Getting ready");
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let r = install_once(&|text| set(&ctx, State::Running(text)));
        if r.is_ok() {
            ui_util::toast(&ctx, ui_util::ToastKind::Success, "BACnet is ready to use");
        }
        set(&ctx, r.map_or_else(State::Failed, |_| State::Ready));
    });
}

/// How far it is, or why it failed and a button to try again. For a centered layout.
pub fn show(ui: &mut egui::Ui) {
    let state = STATE.lock().unwrap().clone();
    match state {
        State::Running(text) => {
            let done = folder().and_then(|d| std::fs::metadata(d.join(ARCHIVE)).ok()).map(|m| m.len());
            let done = done.filter(|_| text == "Downloading Python");
            ui_util::progress_bar(ui, 320.0, done.map(|n| n as f32 / PYTHON.size as f32));
            ui.add_space(6.0);
            ui.label(format!("{}…", tr(text)));
            // Always there, so that nothing below it jumps.
            let mb = |n: u64| n as f64 / 1e6;
            let size = done.map_or(" ".into(), |n| format!("{:.0} / {:.0} MB", mb(n), mb(PYTHON.size)));
            ui.label(RichText::new(size).small().weak());
        }
        State::Failed(e) => {
            ui.colored_label(ui.visuals().error_fg_color, trm(&e));
            ui.label(tr("Check that this computer is connected to the internet, then try again."));
            ui.add_space(8.0);
            if ui_util::primary_button(ui, "Try again").clicked() {
                start(ui.ctx());
            }
        }
        State::Unknown | State::Ready => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("anysupply-ทดสอบ-{name}-{}", std::process::id()))
    }

    /// Something else than Python arrives, for example the sign-in page of a guest network.
    #[test]
    fn wrong_download_is_not_used() {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url: &'static str = format!("http://{}/f", l.local_addr().unwrap()).leak();
        std::thread::spawn(move || {
            let mut s = l.accept().unwrap().0;
            let _ = s.read(&mut [0; 1024]);
            s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello").unwrap();
        });
        let dir = temp("wrong");
        let steps = Mutex::new(Vec::new());
        let e = install(&dir, &Python { url, size: 5, sha256: PYTHON.sha256 }, &|s| steps.lock().unwrap().push(s)).unwrap_err();
        assert!(e.starts_with("Cannot download Python: ") && e.contains("checksum"), "{e}");
        assert_eq!(*steps.lock().unwrap(), ["Downloading Python"]);
        assert!(!is_complete(&dir));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The real thing; run it after changing a version: `cargo test -- --ignored`
    #[test]
    #[ignore = "downloads 30 MB"]
    fn installs_from_the_internet() {
        let dir = temp("real");
        install(&dir, &PYTHON, &|_| {}).unwrap();
        assert!(is_complete(&dir));
        run(command(python_in(&dir)).args(["-I", "-m", "pip", "check"])).unwrap();
        run(command(python_in(&dir)).args(["-I", "-c", "import BAC0, bacpypes3"])).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }
}
