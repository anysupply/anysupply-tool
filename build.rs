// Puts the icon into the Windows exe, and makes the Python with BAC0 that is part of the program.

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Command;

struct Download {
    url: &'static str,
    sha256: &'static str,
}

/// A Python that runs from any folder (github.com/astral-sh/python-build-standalone).
macro_rules! python {
    ($target:literal, $sha256:literal) => {
        Download {
            url: concat!(
                "https://github.com/astral-sh/python-build-standalone/releases/download/20261215/cpython-3.15.3%2B20261215-",
                $target,
                "-install_only_stripped.tar.gz"
            ),
            sha256: $sha256,
        }
    };
}

/// BAC0 and everything it needs. They are the same for every computer.
const PACKAGES: [Download; 6] = [
    Download {
        url: "https://files.pythonhosted.org/packages/3a/fa/a9de581ccff3f9dda400c2eab92373f7c70dc8111cc61fee9e7643a6c4c6/bac0-2026.7.25-py3-none-any.whl",
        sha256: "889e4455e53c875b46ca7c15eb8f199a9f3e7596426155415d08a20a8a20308e",
    },
    Download {
        url: "https://files.pythonhosted.org/packages/f3/10/4d1b9e645b9c49b796c83c1e0d3491cf6756c30329ea3462fb60ddbfb980/bacpypes3-0.2.2-py3-none-any.whl",
        sha256: "768a221e6a042d9255e3a1c49b534efb621e2e730eda9287544d24a775c3d8bd",
    },
    Download {
        url: "https://files.pythonhosted.org/packages/00/b7/e3bf5133d697a08128598c8d0abc5e16377b51465a33756de24fa7dee953/aiosqlite-0.22.1-py3-none-any.whl",
        sha256: "21c002eb13823fad740196c5a2e9d8e62f6243bd9e7e4a1f87fb5e44ecb4fceb",
    },
    Download {
        url: "https://files.pythonhosted.org/packages/d1/d6/3965ed04c63042e047cb6a3e6ed1a63a35087b6a609aa3a15ed8ac56c221/colorama-0.4.6-py2.py3-none-any.whl",
        sha256: "4f1d9991f5acc0ca119f9d443620b77f9d6b33703e51011c16baf57afb285fc6",
    },
    Download {
        url: "https://files.pythonhosted.org/packages/60/d1/38f3a3405989a89ac18390803e70c6ad7c7760da4f9b83cbeca0c44a0c72/python_dotenv-1.2.4-py3-none-any.whl",
        sha256: "42269a8a5b3fd54ffa6f3d84b18abed50064717576b4ecf03dc4a55d8aa04fdc",
    },
    Download {
        url: "https://files.pythonhosted.org/packages/b6/25/564f3fc5b70c1398d706c51f2b1470d0ea0b1b2f96fee67877b6f5bdf3b6/pytz-2026.6-py2.py3-none-any.whl",
        sha256: "7fed3fee8fd6bd4a2b7b75a8d56021d0624127bf69bd5691f115db929ac570b3",
    },
];

/// Parts of Python that BAC0 does not use, on Windows and on macOS.
const UNUSED: [&str; 38] = [
    "*/__pycache__",
    "*/ensurepip",
    "*/idlelib",
    "*/pydoc_data",
    "*/site-packages/*",
    "*/tkinter",
    "*/turtledemo",
    "*/_ctypes_test.*",
    "*/_test*.pyd",
    "*/_test*.so",
    "*/_tkinter.*",
    "*/xxlimited*",
    "python/include",
    "python/DLLs/libtommath.dll",
    "python/DLLs/tcl*",
    "python/Scripts",
    "python/libs",
    "python/tcl",
    // Only python3.15 itself is used. The others are links, which Windows cannot always make.
    "python/bin/idle3*",
    "python/bin/pip*",
    "python/bin/pydoc3*",
    "python/bin/python",
    "python/bin/python3",
    "python/bin/python3-config",
    "python/bin/python3.15-config",
    "python/lib/itcl*",
    "python/lib/libitcl*",
    // For programs that contain Python; python3.15 does not need it.
    "python/lib/libpython3.15.dylib",
    "python/lib/libtcl*",
    "python/lib/libtk*",
    "python/lib/pkgconfig",
    "python/lib/python3.15/config-*",
    "python/lib/tcl*",
    "python/lib/tdbc*",
    "python/lib/thread*",
    "python/lib/tk*",
    "python/share",
    "python/pythonw.exe",
];

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    embed_resource::compile("assets/app.rc", embed_resource::NONE).manifest_required().unwrap();
    bundle_bac0();
}

/// Writes `python.tar.gz` for src/bacnet/setup.rs.
fn bundle_bac0() {
    let var = |name: &str| std::env::var(name).unwrap();
    let (os, arch) = (var("CARGO_CFG_TARGET_OS"), var("CARGO_CFG_TARGET_ARCH"));
    let (python, packages) = match (os.as_str(), arch.as_str()) {
        ("windows", "x86_64") => (python!("x86_64-pc-windows-msvc", "54093039080d089b12c3f769ce81cbe7f5b1508de1b228acd9f336d5d41d01ae"), "Lib"),
        ("windows", "aarch64") => (python!("aarch64-pc-windows-msvc", "a42d463c7183f29fcdcacae8ffec343afd54d2479e0e756e60dae9b54e223254"), "Lib"),
        ("macos", "aarch64") => (python!("aarch64-apple-darwin", "84b278fa787bc1df60ca98b94e717170ac663718e63e0babaa5777d152578646"), "lib/python3.15"),
        ("macos", "x86_64") => (python!("x86_64-apple-darwin", "db6b7cd50c3ef04829f2d188d1ca78c4c3a5779f3dc9818229d83d08686ad198"), "lib/python3.15"),
        _ => panic!("there is no Python for {os} on {arch}"),
    };

    let out = PathBuf::from(var("OUT_DIR"));
    let dir = out.join("python");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir(&dir).unwrap();
    let mut unpack = tar(&out);
    for u in UNUSED {
        unpack.args(["--exclude", u]);
    }
    run(unpack.arg("-xf").arg(download(&python, &out)));
    let packages = dir.join(packages).join("site-packages");
    std::fs::create_dir_all(&packages).unwrap();
    for p in &PACKAGES {
        run(tar(&packages).arg("-xf").arg(download(p, &out))); // a .whl is a zip file
    }
    // Without the name of the user who builds it: the file is public.
    run(tar(&dir)
        .args(["--options", "gzip:compression-level=9", "--uid", "0", "--gid", "0", "--uname", "", "--gname", ""])
        .arg("-czf")
        .arg(out.join("python.tar.gz"))
        .arg("."));
    let _ = std::fs::remove_dir_all(&dir);

    // Changes whenever something else is in the archive.
    let mut id = Sha256::new();
    for s in [python.sha256].into_iter().chain(PACKAGES.map(|p| p.sha256)).chain(UNUSED) {
        id.update(s);
        id.update("\n");
    }
    println!("cargo:rustc-env=BAC0_ID={}", hex(id));
}

fn hex(h: Sha256) -> String {
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// A program that comes with Windows 10 and macOS.
fn system(name: &str) -> Command {
    if cfg!(windows) {
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        return Command::new(Path::new(&root).join("System32").join(format!("{name}.exe")));
    }
    Command::new(Path::new("/usr/bin").join(name))
}

fn tar(dir: &Path) -> Command {
    let mut c = system("tar");
    c.current_dir(dir).env("COPYFILE_DISABLE", "1"); // no "._" files from macOS
    c
}

fn run(c: &mut Command) {
    let s = c.status().unwrap_or_else(|e| panic!("cannot start {c:?}: {e}"));
    assert!(s.success(), "{c:?} failed: {s}");
}

/// Downloads a file once and keeps it in target/bac0-python.
fn download(d: &Download, out: &Path) -> PathBuf {
    let good = |f: &Path| std::fs::read(f).is_ok_and(|data| hex(Sha256::new_with_prefix(data)) == d.sha256);
    let name = d.url.rsplit('/').next().unwrap().replace("%2B", "+");
    let dir = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("target").join("bac0-python");
    let kept = dir.join(&name);
    if good(&kept) {
        return kept;
    }
    let new = out.join(&name);
    run(system("curl").args(["-q", "-fsSL", "--proto", "=https", "--retry", "2", "-o"]).arg(&new).arg(d.url));
    assert!(good(&new), "{} does not have the expected checksum", d.url);
    let _ = std::fs::create_dir_all(dir);
    // Another build may have been faster, or the folder is on another disk.
    if std::fs::rename(&new, &kept).is_ok() { kept } else { new }
}
