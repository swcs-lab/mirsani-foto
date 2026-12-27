//! Embeds the mirsani foto shutter logo and version metadata as Windows
//! resources so the executable and window can use the branded icon.

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn find_rc_exe() -> Option<PathBuf> {
    if let Ok(path) = env::var("RC") {
        let p = PathBuf::from(path);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Ok(path) = env::var("PATH") {
        for dir in env::split_paths(&path) {
            for name in ["rc.exe", "llvm-rc.exe"] {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    let kits = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut versions: Vec<PathBuf> = std::fs::read_dir(kits)
        .ok()?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|p| p.is_dir())
        .collect();
    versions.sort();
    for version in versions.into_iter().rev() {
        for sub in ["x64", "x86", "arm64"] {
            let candidate = version.join(sub).join("rc.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn main() {
    println!("cargo:rerun-if-changed=assets/mirsani_foto.rc");
    println!("cargo:rerun-if-changed=assets/mirsani_foto.ico");
    println!("cargo:rerun-if-changed=build.rs");

    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let res_path = out_dir.join("mirsani_foto.res");

    let Some(rc) = find_rc_exe() else {
        println!("cargo:warning=rc.exe not found; skipping embedded Windows icon/version resource");
        return;
    };
    let status = Command::new(&rc)
        .current_dir(&manifest)
        .arg("/nologo")
        .arg("/fo")
        .arg(&res_path)
        .arg(r"assets\mirsani_foto.rc")
        .status();
    match status {
        Ok(s) if s.success() => {
            println!(
                "cargo:rustc-link-arg-bin=mirsani_foto={}",
                res_path.display()
            );
        }
        Ok(s) => panic!("rc.exe failed compiling assets/mirsani_foto.rc with status {s}"),
        Err(e) => panic!("failed to launch rc.exe: {e}"),
    }
}
