use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/hazeldeck.ico");
    println!("cargo:rerun-if-changed=assets/hazeldeck.manifest");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set"));
    let version = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.1.0".to_string());
    let (major, minor, patch) = parse_version(&version);

    let ico_path = manifest_dir.join("assets").join("hazeldeck.ico");
    let icon_line = if ico_path.exists() {
        let escaped = ico_path.to_string_lossy().replace('\\', "\\\\");
        format!("1 ICON \"{escaped}\"\n")
    } else {
        String::new()
    };

    let manifest_path = manifest_dir.join("assets").join("hazeldeck.manifest");
    let manifest_line = if manifest_path.exists() {
        let escaped = manifest_path.to_string_lossy().replace('\\', "\\\\");
        format!("1 24 \"{escaped}\"\n")
    } else {
        String::new()
    };

    let rc_content = format!(
        r#"{icon_line}{manifest_line}1 VERSIONINFO
FILEVERSION {major},{minor},{patch},0
PRODUCTVERSION {major},{minor},{patch},0
FILEOS 0x40004
FILETYPE 0x1
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904B0"
        BEGIN
            VALUE "CompanyName", "HazelDeck\0"
            VALUE "FileDescription", "HazelDeck - Native Windows Desktop Shell\0"
            VALUE "FileVersion", "{version}\0"
            VALUE "InternalName", "hazeldeck\0"
            VALUE "OriginalFilename", "hazeldeck.exe\0"
            VALUE "ProductName", "HazelDeck\0"
            VALUE "ProductVersion", "{version}\0"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x0409, 1200
    END
END
"#
    );

    let rc_path = out_dir.join("hazeldeck.rc");
    let res_path = out_dir.join("hazeldeck.res");
    fs::write(&rc_path, rc_content).expect("failed to write hazeldeck.rc");

    let Some(rc_exe) = find_rc_exe() else {
        println!("cargo:warning=rc.exe not found; skipping Windows resource embedding");
        return;
    };

    let status = Command::new(&rc_exe)
        .args(["/nologo", "/fo"])
        .arg(&res_path)
        .arg(&rc_path)
        .status()
        .expect("failed to invoke rc.exe");

    if !status.success() {
        panic!("rc.exe failed with status: {status}");
    }

    println!("cargo:rustc-link-arg-bins={}", res_path.display());
}

fn parse_version(v: &str) -> (u16, u16, u16) {
    let mut parts = v.split('.').map(|p| p.parse::<u16>().unwrap_or(0));
    (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    )
}

fn find_rc_exe() -> Option<PathBuf> {
    if let Ok(path_var) = env::var("PATH") {
        for dir in env::split_paths(&path_var) {
            let candidate = dir.join("rc.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    // Always run the host architecture's rc.exe (compiled .res files are architecture-neutral).
    let host_arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else if cfg!(target_arch = "x86") {
        "x86"
    } else {
        "x64"
    };

    let kits_bin = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    if let Ok(entries) = fs::read_dir(kits_bin) {
        let mut versions: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        versions.sort();
        versions.reverse();
        for ver_dir in versions {
            let candidate = ver_dir.join(host_arch).join("rc.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    None
}
