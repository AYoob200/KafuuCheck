use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=../../assets/logo.ico");
    println!("cargo:rerun-if-changed=assets/installer.rc");
    println!("cargo:rerun-if-changed=assets/installer.manifest");
    println!("cargo:rerun-if-env-changed=KAFUU_PAYLOAD_EXE");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR must be set"));
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest_dir
        .join("..")
        .join("..")
        .canonicalize()
        .unwrap_or_else(|_| manifest_dir.join("..").join(".."));

    // Prepare payload file for include_bytes! so `cargo check` / `cargo test` always work.
    let payload_dest = out_dir.join("kafuu_payload.bin");
    let explicit_payload = env::var("KAFUU_PAYLOAD_EXE").ok().map(PathBuf::from);
    let default_release_bin = workspace_root
        .join("target")
        .join("release")
        .join("kafuu.exe");

    let source_payload = explicit_payload
        .filter(|p| p.is_file())
        .or_else(|| default_release_bin.is_file().then_some(default_release_bin));

    if let Some(src) = source_payload {
        println!("cargo:rerun-if-changed={}", src.display());
        fs::copy(&src, &payload_dest).expect("failed to copy kafuu.exe payload into OUT_DIR");
        println!("cargo:rustc-env=KAFUU_HAS_EMBEDDED_PAYLOAD=1");
    } else {
        fs::write(&payload_dest, b"").expect("failed to write empty placeholder payload");
        println!("cargo:rustc-env=KAFUU_HAS_EMBEDDED_PAYLOAD=0");
        println!(
            "cargo:warning=KafuuCheck payload not found (build `cargo build --release -p kafuu-cli` first or set KAFUU_PAYLOAD_EXE)"
        );
    }

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let res_obj = out_dir.join("installer_res.o");
        let rc_path = manifest_dir.join("assets").join("installer.rc");
        let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_else(|_| "x86_64".to_string());
        let windres_target = if arch == "x86_64" {
            "pe-x86-64"
        } else {
            "pe-i386"
        };

        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Ok(explicit) = env::var("WINDRES") {
            candidates.push(PathBuf::from(explicit));
        }
        // Scan PATH for all windres / x86_64-w64-mingw32-windres executables (skipping 32-bit-only MinGW if a 64-bit one exists)
        if let Ok(path_var) = env::var("PATH") {
            for dir in env::split_paths(&path_var) {
                for bin_name in ["x86_64-w64-mingw32-windres.exe", "windres.exe"] {
                    let p = dir.join(bin_name);
                    if p.is_file() {
                        candidates.push(p);
                    }
                }
            }
        }
        candidates.push(PathBuf::from("windres"));

        let mut compiled = false;
        for windres_bin in candidates {
            let status = Command::new(&windres_bin)
                .args([
                    "-F",
                    windres_target,
                    rc_path.to_str().expect("valid rc path"),
                    "-O",
                    "coff",
                    "-o",
                    res_obj.to_str().expect("valid res obj path"),
                ])
                .status();

            if let Ok(st) = status {
                if st.success() {
                    println!(
                        "cargo:rustc-link-arg-bin=kafuucheck-setup={}",
                        res_obj.display()
                    );
                    compiled = true;
                    break;
                }
            }
        }

        if !compiled {
            println!(
                "cargo:warning=windres failed to compile installer.rc for {windres_target}; skipping icon/manifest"
            );
        }
    }
}
