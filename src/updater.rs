// Self-update from GitHub Releases. The repository is `repository` in Cargo.toml.
// Downloads go through the curl that ships with macOS and Windows 10+, so the
// system's certificates and proxy variables apply.

use crate::i18n::{tr, trm};
use crate::ui_util::{data_dir, primary_button, ACCENT, OK};
use eframe::egui::{self, RichText};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const ARCH: &str = if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" };

/// The release file for this computer. release.sh uses the same names.
fn asset_name() -> String {
    if cfg!(target_os = "macos") {
        format!("anysupply-tool-macos-{ARCH}.zip")
    } else {
        format!("anysupply-tool-{ARCH}.exe")
    }
}

struct Source {
    api: String,
    /// Files are only taken from below this address.
    files: String,
}

fn source() -> Source {
    // Lets a debug build be tried against a local server.
    #[cfg(debug_assertions)]
    if let Ok(base) = std::env::var("ANYSUPPLY_UPDATE_TEST") {
        return Source { api: format!("{base}/latest.json"), files: format!("{base}/") };
    }
    let repo = env!("CARGO_PKG_REPOSITORY").trim_end_matches('/');
    let name = repo.trim_start_matches("https://github.com/");
    Source { api: format!("https://api.github.com/repos/{name}/releases/latest"), files: format!("{repo}/releases/download/") }
}

#[derive(Clone, Debug, PartialEq)]
struct Release {
    version: String,
    notes: String,
    url: String,
    size: u64,
    sha256: String,
}

#[derive(Clone)]
enum State {
    Idle,
    Checking,
    UpToDate,
    Available(Release),
    Downloading(Release, PathBuf),
    Installing,
    Installed(String),
    Failed(String),
}

fn parse_version(s: &str) -> Option<[u32; 3]> {
    let mut it = s.trim().trim_start_matches('v').split('.');
    let v = [it.next()?.parse().ok()?, it.next()?.parse().ok()?, it.next()?.parse().ok()?];
    it.next().is_none().then_some(v)
}

/// The release in GitHub's answer if it is newer than `current`.
fn newer_release(json: &str, current: &str, files: &str) -> Result<Option<Release>, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("Unexpected answer from GitHub: {e}"))?;
    let tag = v["tag_name"].as_str().unwrap_or_default();
    let new = parse_version(tag).ok_or_else(|| format!("Release has no valid version: \"{tag}\""))?;
    if Some(new) <= parse_version(current) {
        return Ok(None);
    }
    let version = tag.trim_start_matches('v').to_string();
    let name = asset_name();
    let asset = v["assets"]
        .as_array()
        .and_then(|a| a.iter().find(|a| a["name"] == name.as_str()))
        .ok_or_else(|| format!("Version {version} has no file for this computer ({name})"))?;
    let url = asset["browser_download_url"].as_str().unwrap_or_default();
    if !url.starts_with(files) {
        return Err(format!("Unexpected download address: {url}"));
    }
    let sha256 = asset["digest"]
        .as_str()
        .and_then(|d| d.strip_prefix("sha256:"))
        .ok_or_else(|| format!("Version {version} has no checksum"))?;
    Ok(Some(Release {
        notes: v["body"].as_str().unwrap_or_default().trim().to_string(),
        url: url.to_string(),
        size: asset["size"].as_u64().unwrap_or(0),
        sha256: sha256.to_lowercase(),
        version,
    }))
}

/// A program that comes with Windows.
pub fn system32(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into())).join("System32").join(name)
}

/// Runs curl in `dir`; `-q` ignores the user's curlrc, which could turn off certificate checks.
fn curl(dir: &Path, args: &[&str]) -> Result<String, String> {
    let mut c = Command::new(if cfg!(windows) { system32("curl.exe") } else { "/usr/bin/curl".into() });
    c.current_dir(dir);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000); // CREATE_NO_WINDOW
    c.args(["-q", "-sSL", "--connect-timeout", "15"]);
    if !cfg!(debug_assertions) {
        c.args(["--proto", "=https"]);
    }
    let out = c.args(args).output().map_err(|e| format!("Cannot start curl: {e}"))?;
    if !out.status.success() {
        let e = String::from_utf8_lossy(&out.stderr);
        return Err(e.trim().trim_start_matches("curl: ").to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn check(src: &Source) -> Result<Option<Release>, String> {
    let out = curl(&std::env::temp_dir(), &["--max-time", "30", "-H", "Accept: application/vnd.github+json", "-w", "\n%{http_code}", &src.api])?;
    let (body, code) = out.rsplit_once('\n').unwrap_or(("", &out));
    match code {
        "200" => newer_release(body, env!("CARGO_PKG_VERSION"), &src.files),
        "404" => Err("No version has been published yet".into()),
        "403" | "429" => Err("GitHub is limiting requests from this network. Try again in an hour.".into()),
        _ => Err(format!("GitHub answered with HTTP {code}")),
    }
}

/// Downloads `url` to the file `dest`, which must have this checksum.
pub fn download(url: &str, sha256: &str, dest: &Path) -> Result<(), String> {
    // Only the name of the file: curl on Windows does not understand every letter in a path.
    let (Some(dir), Some(name)) = (dest.parent(), dest.file_name().and_then(|n| n.to_str())) else {
        return Err("The program's folder name cannot be used".into());
    };
    // Give up when the transfer stalls for 30 s, not after a fixed time.
    curl(dir, &["-f", "--speed-limit", "1", "--speed-time", "30", "-o", name, url])?;
    let data = std::fs::read(dest).map_err(|e| format!("Cannot read the download: {e}"))?;
    let got: String = Sha256::digest(&data).iter().map(|b| format!("{b:02x}")).collect();
    if got != sha256 {
        return Err("The download is damaged (checksum does not match)".into());
    }
    Ok(())
}

/// What gets replaced: the .app on macOS, the .exe on Windows.
fn installed_path() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    if !cfg!(target_os = "macos") {
        return Ok(exe);
    }
    if exe.components().any(|c| c.as_os_str() == "AppTranslocation") {
        return Err("macOS is running a temporary copy of the app. Move ANYSUPPLY Tool to Applications, open it from there, then update.".into());
    }
    exe.ancestors()
        .find(|p| p.extension().is_some_and(|e| e == "app"))
        .map(Path::to_path_buf)
        .ok_or_else(|| "Only the packaged app can update itself".into())
}

/// A folder next to the program, so that the final step is a rename on one disk.
fn staging_dir(app: &Path) -> PathBuf {
    app.with_file_name(".anysupply-update")
}

fn make_staging(app: &Path) -> Result<PathBuf, String> {
    let dir = staging_dir(app);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir(&dir).map_err(|e| format!("Cannot write to {}: {e}", app.parent().unwrap_or(app).display()))?;
    Ok(dir)
}

/// Unpacks the download and returns the new program.
fn unpack(file: &Path, dir: &Path) -> Result<PathBuf, String> {
    if !cfg!(target_os = "macos") {
        return Ok(file.to_path_buf());
    }
    let out = dir.join("new");
    let run = |cmd: &str, args: &[&std::ffi::OsStr]| match Command::new(cmd).args(args).output() {
        Ok(o) if o.status.success() => Ok(()),
        Ok(o) => Err(format!("Cannot unpack the update: {}", String::from_utf8_lossy(&o.stderr).trim())),
        Err(e) => Err(format!("Cannot start {cmd}: {e}")),
    };
    run("/usr/bin/ditto", &["-x".as_ref(), "-k".as_ref(), file.as_os_str(), out.as_os_str()])?;
    let app = std::fs::read_dir(&out)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|e| e == "app"))
        .ok_or("The update contains no app")?;
    run("/usr/bin/codesign", &["--verify".as_ref(), "--strict".as_ref(), app.as_os_str()])?;
    Ok(app)
}

/// Puts `new` in place of `app`; the old program is moved into `dir`.
fn swap(new: &Path, app: &Path, dir: &Path) -> Result<(), String> {
    let old = dir.join("old");
    std::fs::rename(app, &old).map_err(|e| format!("Cannot replace the program: {e}"))?;
    if let Err(e) = std::fs::rename(new, app) {
        return Err(match std::fs::rename(&old, app) {
            Ok(()) => format!("Cannot replace the program: {e}"),
            Err(_) => format!("Cannot replace the program: {e}. The previous version is at {}", old.display()),
        });
    }
    Ok(())
}

/// Holds the version the user does not want to be told about again.
fn skip_file() -> Option<PathBuf> {
    data_dir("APPDATA").map(|d| d.join("skipped-version.txt"))
}

fn save_skipped(file: &Path, version: &str) {
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(file, version);
}

fn is_skipped(file: &Path, version: &str) -> bool {
    std::fs::read_to_string(file).is_ok_and(|s| s.trim() == version)
}

pub struct Updater {
    state: Arc<Mutex<State>>,
    ctx: egui::Context,
    /// After a swap current_exe() may point at the old program, so keep this one.
    app: Result<PathBuf, String>,
    show: bool,
    /// The window has opened by itself, which happens once per start.
    prompted: bool,
}

impl Updater {
    /// Checks once in the background; only a newer version is shown.
    pub fn new(ctx: egui::Context) -> Self {
        let u = Updater { state: Arc::new(Mutex::new(State::Idle)), ctx, app: installed_path(), show: false, prompted: false };
        if let Ok(app) = u.app.clone() {
            // The old Windows program can only be deleted once it has exited.
            std::thread::spawn(move || {
                let dir = staging_dir(&app);
                // "old" without a program in place would be the only copy left.
                for _ in 0..20 {
                    if !dir.join("old").exists() || !app.exists() || std::fs::remove_dir_all(&dir).is_ok() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(500));
                }
            });
        }
        u.start_check(true);
        u
    }

    fn set(state: &Mutex<State>, ctx: &egui::Context, s: State) {
        *state.lock().unwrap() = s;
        ctx.request_repaint();
    }

    fn start_check(&self, quiet: bool) {
        let (state, ctx) = (self.state.clone(), self.ctx.clone());
        Self::set(&state, &ctx, State::Checking);
        std::thread::spawn(move || {
            let s = match check(&source()) {
                Ok(Some(r)) => State::Available(r),
                Ok(None) => State::UpToDate,
                Err(_) if quiet => State::Idle,
                Err(e) => State::Failed(e),
            };
            Self::set(&state, &ctx, s);
        });
    }

    fn start_install(&self, r: Release) {
        let app = match &self.app {
            Ok(a) => a.clone(),
            Err(e) => return Self::set(&self.state, &self.ctx, State::Failed(e.clone())),
        };
        let (state, ctx) = (self.state.clone(), self.ctx.clone());
        let file = staging_dir(&app).join(asset_name());
        Self::set(&state, &ctx, State::Downloading(r.clone(), file.clone()));
        std::thread::spawn(move || {
            let run = || {
                let dir = make_staging(&app)?;
                download(&r.url, &r.sha256, &file)?;
                Self::set(&state, &ctx, State::Installing);
                swap(&unpack(&file, &dir)?, &app, &dir)
            };
            let s = match run() {
                Ok(()) => State::Installed(r.version.clone()),
                Err(e) => State::Failed(e),
            };
            // Windows keeps the running program locked; the next start removes it.
            if app.exists() {
                let _ = std::fs::remove_dir_all(staging_dir(&app));
            }
            Self::set(&state, &ctx, s);
        });
    }

    fn restart(&self) -> Result<(), String> {
        let app = self.app.clone()?;
        let mut c = if cfg!(target_os = "macos") {
            let mut c = Command::new("/usr/bin/open");
            c.arg("-n").arg(&app);
            c
        } else {
            Command::new(&app)
        };
        c.spawn().map(|_| ()).map_err(|e| format!("Cannot start the new version: {e}"))
    }

    /// Help → Check for updates
    pub fn open(&mut self) {
        self.show = true;
        let idle = matches!(*self.state.lock().unwrap(), State::Idle | State::UpToDate | State::Failed(_));
        if idle {
            self.start_check(false);
        }
    }

    /// Text for the sidebar button while there is something to do.
    pub fn notice(&self) -> Option<String> {
        match &*self.state.lock().unwrap() {
            State::Available(r) => Some(format!("Update to v{}", r.version)),
            State::Installed(_) => Some("Restart to update".into()),
            _ => None,
        }
    }

    pub fn window(&mut self, ctx: &egui::Context) {
        let state = self.state.lock().unwrap().clone();
        if let (State::Available(r), false) = (&state, self.prompted) {
            self.prompted = true;
            self.show |= !skip_file().is_some_and(|f| is_skipped(&f, &r.version));
        }
        if !self.show {
            return;
        }
        let mut open = true;
        let mut close = false;
        egui::Window::new(tr("Software update"))
            .id(egui::Id::new("software_update"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_width(420.0);
                ui.label(RichText::new(trm(&format!("Installed: v{}", env!("CARGO_PKG_VERSION")))).weak());
                ui.add_space(4.0);
                match state {
                    State::Idle | State::Checking => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(tr("Checking for updates…"));
                        });
                    }
                    State::UpToDate => {
                        ui.label(RichText::new(tr("This is the latest version.")).color(OK));
                    }
                    State::Available(r) => {
                        ui.label(RichText::new(trm(&format!("Version {} is available", r.version))).strong().size(17.0).color(ACCENT));
                        if !r.notes.is_empty() {
                            ui.add_space(4.0);
                            ui.label(RichText::new(tr("What's new")).strong());
                            egui::ScrollArea::vertical().max_height(200.0).show(ui, |ui| ui.label(crate::i18n::raise(&r.notes)));
                        }
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            let skip = ui.button(tr("Cancel")).on_hover_text(tr("Do not show this version again"));
                            if skip.clicked() {
                                if let Some(f) = skip_file() {
                                    save_skipped(&f, &r.version);
                                }
                                close = true;
                            }
                            if ui.button(tr("Remind me later")).on_hover_text(tr("Show this again the next time the program starts")).clicked() {
                                close = true;
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if primary_button(ui, &format!("Update ({:.1} MB)", r.size as f64 / 1e6)).clicked() {
                                    self.start_install(r.clone());
                                }
                            });
                        });
                    }
                    State::Downloading(r, file) => {
                        let done = std::fs::metadata(&file).map_or(0, |m| m.len());
                        ui.label(trm(&format!("Downloading version {}…", r.version)));
                        ui.add(egui::ProgressBar::new(done as f32 / r.size.max(1) as f32).show_percentage());
                        ctx.request_repaint_after(Duration::from_millis(200));
                    }
                    State::Installing => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(tr("Installing…"));
                        });
                    }
                    State::Installed(v) => {
                        ui.label(RichText::new(trm(&format!("Version {v} is installed."))).color(OK));
                        ui.label(tr("It is used from the next start. Restarting closes open connections."));
                        ui.add_space(6.0);
                        if ui.button(tr("Restart now")).clicked() {
                            match self.restart() {
                                Ok(()) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                                Err(e) => Self::set(&self.state, ctx, State::Failed(e)),
                            }
                        }
                    }
                    State::Failed(e) => {
                        ui.colored_label(ui.visuals().error_fg_color, trm(&e));
                        ui.add_space(6.0);
                        if ui.button(tr("Try again")).clicked() {
                            self.start_check(false);
                        }
                    }
                }
            });
        self.show = open && !close;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILES: &str = "https://github.com/o/r/releases/download/";

    fn answer(tag: &str, url: &str) -> String {
        serde_json::json!({
            "tag_name": tag, "body": "notes",
            "assets": [
                {"name": "other.txt", "browser_download_url": "x"},
                {"name": asset_name(), "browser_download_url": url, "size": 5, "digest": "sha256:AB"},
            ],
        })
        .to_string()
    }

    #[test]
    fn picks_only_newer_versions() {
        let url = format!("{FILES}v0.10.0/f");
        let r = newer_release(&answer("v0.10.0", &url), "0.9.1", FILES).unwrap().unwrap();
        assert_eq!((r.version.as_str(), r.size, r.sha256.as_str()), ("0.10.0", 5, "ab"));
        assert_eq!(newer_release(&answer("v0.10.0", &url), "0.10.0", FILES), Ok(None));
        assert_eq!(newer_release(&answer("v0.9.9", &url), "0.10.0", FILES), Ok(None));
        assert!(newer_release(&answer("nightly", &url), "0.1.0", FILES).is_err());
        assert!(newer_release(&answer("v9.0.0", "https://example.com/f"), "0.1.0", FILES).is_err());
        assert!(newer_release(r#"{"tag_name":"v9.0.0","assets":[]}"#, "0.1.0", FILES).is_err());
    }

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("anysupply-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn only_the_cancelled_version_is_skipped() {
        let d = temp("skip");
        let f = d.join("settings").join("skipped-version.txt");
        assert!(!is_skipped(&f, "0.4.0"));
        save_skipped(&f, "0.4.0");
        assert!(is_skipped(&f, "0.4.0"));
        assert!(!is_skipped(&f, "0.4.1"));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn failed_swap_keeps_the_old_program() {
        let d = temp("swap");
        let app = d.join("app");
        std::fs::write(&app, "old").unwrap();
        let dir = make_staging(&app).unwrap();
        assert!(swap(&dir.join("missing"), &app, &dir).is_err());
        assert_eq!(std::fs::read_to_string(&app).unwrap(), "old");
        std::fs::write(dir.join("new"), "new").unwrap();
        swap(&dir.join("new"), &app, &dir).unwrap();
        assert_eq!(std::fs::read_to_string(&app).unwrap(), "new");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn download_checks_the_checksum() {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/f", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for s in l.incoming().take(2) {
                let mut s = s.unwrap();
                let _ = s.read(&mut [0; 1024]);
                s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello").unwrap();
            }
        });
        let d = temp("download");
        download(&url, "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824", &d.join("f")).unwrap();
        assert!(download(&url, "00", &d.join("f")).unwrap_err().contains("checksum"));
        std::fs::remove_dir_all(d).unwrap();
    }
}
