//! Embed the app icon into the Windows .exe via the SDK's `rc.exe`, when found.

use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/usb-kvm-card.ico");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    // `rc.exe` output is MSVC-only; linking it into a `windows-gnu` build fails.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        println!("cargo:warning=not embedding the icon: the resource format needs the MSVC target");
        return;
    }

    let Some(rc) = find_rc() else {
        println!("cargo:warning=rc.exe was not found; the .exe will have no icon");
        return;
    };

    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR is set by Cargo"));
    let icon = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("usb-kvm-card.ico");
    let script = out_dir.join("usb-kvm-card.rc");
    let resource = out_dir.join("usb-kvm-card.res");

    // RC string literals use backslash escapes, so double every separator.
    let icon_literal = icon.to_string_lossy().replace('\\', "\\\\");
    if let Err(error) = std::fs::write(&script, format!("1 ICON \"{icon_literal}\"\n")) {
        println!("cargo:warning=cannot write {script:?}: {error}");
        return;
    }

    match Command::new(&rc)
        .arg("/nologo")
        .arg("/fo")
        .arg(&resource)
        .arg(&script)
        .output()
    {
        Ok(output) if output.status.success() => {
            println!("cargo:rustc-link-arg-bins={}", resource.display());
        }
        Ok(output) => println!(
            "cargo:warning=rc.exe failed; the .exe will have no icon: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ),
        Err(error) => println!("cargo:warning=cannot run rc.exe: {error}"),
    }
}

/// Find `rc.exe`: explicit override, then `PATH`, then the Windows SDK.
fn find_rc() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("RC") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }

    if let Some(paths) = std::env::var_os("PATH") {
        for directory in std::env::split_paths(&paths) {
            let candidate = directory.join("rc.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    let mut kits = Vec::new();
    for variable in ["ProgramFiles(x86)", "ProgramFiles"] {
        let Some(root) = std::env::var_os(variable) else {
            continue;
        };
        kits.push(
            PathBuf::from(root)
                .join("Windows Kits")
                .join("10")
                .join("bin"),
        );
    }

    let mut versions: Vec<(Vec<u32>, PathBuf)> = Vec::new();
    for kit in kits {
        let Ok(entries) = std::fs::read_dir(&kit) else {
            continue;
        };
        for entry in entries.flatten() {
            let directory = entry.path();
            if !directory.is_dir() {
                continue;
            }
            let version = entry
                .file_name()
                .to_string_lossy()
                .split('.')
                .filter_map(|part| part.parse::<u32>().ok())
                .collect();
            versions.push((version, directory));
        }
    }
    versions.sort_by(|left, right| left.0.cmp(&right.0));

    let host = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86" => "x86",
        _ => "x64",
    };
    for (_, version) in versions.iter().rev() {
        for architecture in [host, "x64", "x86", "arm64"] {
            let candidate = version.join(architecture).join("rc.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}
