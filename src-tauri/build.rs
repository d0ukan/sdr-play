use std::path::PathBuf;

fn main() {
    link_rtlsdr();
    tauri_build::build();
}

/// Links against librtlsdr. On Windows we use the RTL-SDR Blog build in `tools/`
/// (required for the V4's R828D tuner) and copy its DLLs next to the executable.
/// On Linux/macOS the system librtlsdr (rtl-sdr-blog package) is used.
fn link_rtlsdr() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap();
    if target_os != "windows" {
        println!("cargo:rustc-link-lib=rtlsdr");
        return;
    }

    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let lib_dir = manifest
        .join("..")
        .join("tools")
        .join("rtl-sdr-blog")
        .join("x64");
    println!("cargo:rerun-if-changed={}", lib_dir.display());
    println!("cargo:rustc-link-search=native={}", lib_dir.display());
    println!("cargo:rustc-link-lib=dylib=rtlsdr");

    // OUT_DIR = target/<profile>/build/<pkg>[/<hash>]/out -> parent of the "build" dir
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let profile_dir = out
        .ancestors()
        .find(|p| p.file_name().is_some_and(|n| n == "build"))
        .and_then(|p| p.parent())
        .expect("unexpected OUT_DIR layout")
        .to_path_buf();
    let _ = std::fs::create_dir_all(profile_dir.join("examples"));
    for dll in ["rtlsdr.dll", "pthreadVC2.dll", "msvcr100.dll"] {
        let src = lib_dir.join(dll);
        if src.exists() {
            let _ = std::fs::copy(&src, profile_dir.join(dll));
            let _ = std::fs::copy(&src, profile_dir.join("examples").join(dll));
        } else {
            println!("cargo:warning=missing {}", src.display());
        }
    }
}
