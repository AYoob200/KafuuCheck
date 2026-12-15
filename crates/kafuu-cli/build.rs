use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=../../assets/logo.ico");
    println!("cargo:rerun-if-changed=../../assets/kafuu.rc");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR must be set"));
        let res_obj = out_dir.join("kafuu_icon.o");
        let rc_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("assets")
            .join("kafuu.rc");

        let status = Command::new("windres")
            .args([
                rc_path.to_str().expect("valid rc path"),
                "-O",
                "coff",
                "-o",
                res_obj.to_str().expect("valid res obj path"),
            ])
            .status();

        if let Ok(st) = status {
            if st.success() {
                println!("cargo:rustc-link-arg-bin=kafuu={}", res_obj.display());
            } else {
                println!("cargo:warning=windres failed to compile kafuu.rc; skipping .exe icon");
            }
        }
    }
}
