// BAC0 and a Python for it are part of the program (see build.rs), so nothing has to be installed
// and the Python of the computer does not matter. Python can only run from files: this unpacks
// them the first time the program starts.

use super::bac0::command;
use crate::i18n::trm;
use crate::ui_util;
use eframe::egui;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::Mutex;

static ARCHIVE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/python.tar.gz"));

/// Written at the very end, so half-unpacked files are not used. Another version of the program
/// with other files has another one.
const MARKER: (&str, &str) = ("anysupply-id.txt", env!("BAC0_ID"));

pub fn folder() -> Option<PathBuf> {
    if cfg!(test) {
        // Not every program understands these letters.
        return Some(std::env::temp_dir().join(format!("anysupply-ทดสอบ-{}", std::process::id())));
    }
    let base = if cfg!(windows) {
        // Not in AppData: a packaged program sees a private copy of that folder.
        PathBuf::from(std::env::var_os("USERPROFILE")?).join(".anysupply-tool")
    } else {
        ui_util::data_dir("LOCALAPPDATA")?
    };
    Some(base.join("bac0-python"))
}

fn python_in(dir: &Path) -> PathBuf {
    if cfg!(windows) { dir.join("python.exe") } else { dir.join("bin").join("python3.15") }
}

fn is_complete(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join(MARKER.0)).is_ok_and(|s| s == MARKER.1) && python_in(dir).exists()
}

/// The Python that has BAC0, once it is unpacked. `ANYSUPPLY_BAC0_PYTHON` overrides it.
pub fn python() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("ANYSUPPLY_BAC0_PYTHON") {
        return Some(p.into());
    }
    folder().filter(|d| is_complete(d)).map(|d| python_in(&d))
}

/// Waits for the end; the last line it wrote is the error.
fn finish(c: Child) -> Result<(), String> {
    let out = c.wait_with_output().map_err(|e| e.to_string())?;
    if out.status.success() {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&out.stderr).trim().to_string();
    Err(text.lines().last().map_or_else(|| out.status.to_string(), str::to_string))
}

fn unpack(dir: &Path) -> Result<(), String> {
    let no_access = |e: std::io::Error| format!("Cannot write to {}: {e}", dir.display());
    if dir.exists() {
        std::fs::remove_dir_all(dir).map_err(no_access)?;
    }
    std::fs::create_dir_all(dir).map_err(no_access)?;

    let run = || {
        let tar = if cfg!(windows) { crate::updater::system32("tar.exe") } else { "/usr/bin/tar".into() };
        let mut c = command(tar)
            .current_dir(dir)
            .args(["-xzf", "-"])
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        // If tar gives up early it says why.
        let _ = c.stdin.take().expect("piped stdin").write_all(ARCHIVE);
        finish(c)
    };
    run().map_err(|e| format!("Cannot unpack BAC0: {e}"))?;

    // Shows that it works on this computer, and makes the next start of BAC0 quicker.
    let test = command(python_in(dir))
        .current_dir(std::env::temp_dir()) // BAC0 loads a .env file from here
        .args(["-I", "-c", "import BAC0"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn();
    test.map_err(|e| e.to_string()).and_then(finish).map_err(|e| format!("Cannot start BAC0: {e}"))?;
    std::fs::write(dir.join(MARKER.0), MARKER.1).map_err(no_access)
}

/// Unpacks unless that is done, also when several windows of the program are opened at once.
pub fn prepare() -> Result<(), String> {
    let dir = folder().ok_or("no folder for application data")?;
    let lock_file = dir.with_extension("lock");
    let lock = || {
        std::fs::create_dir_all(dir.parent().unwrap_or(&dir))?;
        let f = std::fs::File::create(&lock_file)?;
        f.lock()?;
        Ok(f)
    };
    let _lock = lock().map_err(|e: std::io::Error| format!("Cannot write to {}: {e}", lock_file.display()))?;
    if is_complete(&dir) { Ok(()) } else { unpack(&dir) }
}

#[derive(Clone, PartialEq)]
enum State {
    /// Not looked yet.
    Unknown,
    Running,
    Ready,
    Failed(String),
}

static STATE: Mutex<State> = Mutex::new(State::Unknown);

pub fn is_ready() -> bool {
    *STATE.lock().unwrap() == State::Ready
}

/// Gets BAC0 ready in the background if it is not.
pub fn start(ctx: &egui::Context) {
    let mut state = STATE.lock().unwrap();
    if *state == State::Running {
        return;
    }
    if python().is_some() {
        *state = State::Ready;
        return;
    }
    *state = State::Running;
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let r = prepare();
        *STATE.lock().unwrap() = r.map_or_else(State::Failed, |_| State::Ready);
        ctx.request_repaint();
    });
}

/// Shown on the page until it is ready.
pub fn show(ui: &mut egui::Ui) {
    let state = STATE.lock().unwrap().clone();
    let State::Failed(e) = state else {
        return ui_util::loading_state(ui, "Getting BACnet ready, only the first time ...", None);
    };
    ui_util::empty_state(ui, "🏢", "BACnet is not ready yet", "Something went wrong the first time this page was opened.");
    ui.vertical_centered(|ui| {
        ui.add_space(8.0);
        ui.colored_label(ui.visuals().error_fg_color, trm(&e));
        ui.add_space(8.0);
        if ui_util::primary_button(ui, "Try again").clicked() {
            start(ui.ctx());
        }
    });
}
