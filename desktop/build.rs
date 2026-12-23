#![forbid(unsafe_code)]
use a0c::Desktop;
use std::{env, fs, path::PathBuf, time::Instant};

fn main() {
    println!("cargo:rerun-if-env-changed=A0_APP");
    println!("cargo:rerun-if-env-changed=A0_TIMINGS");
    println!("cargo:rustc-check-cfg=cfg(test_meter)");
    println!("cargo:rustc-check-cfg=cfg(test_editor)");
    let app = env::var("A0_APP").unwrap_or_else(|_| "memory".into());
    assert!(
        !app.is_empty() && app.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
        "invalid A0_APP"
    );
    let src = format!("../examples/{app}.a0");
    let manifest = format!("../examples/views/{app}.json");
    println!("cargo:rerun-if-changed={src}");
    println!("cargo:rerun-if-changed={manifest}");
    let source = fs::read_to_string(&src).expect("read desktop source");
    let manifest = fs::read_to_string(&manifest).expect("read view manifest");
    let start = Instant::now();
    let program = a0c::compile(&source).unwrap_or_else(|e| panic!("A0: {e}"));
    program
        .check_view(&manifest)
        .unwrap_or_else(|e| panic!("A0: {e}"));
    let check = start.elapsed();
    // These flags select the retained demo tests, never a renderer.
    match program.desktop() {
        Some(Desktop::Meter) => println!("cargo:rustc-cfg=test_meter"),
        Some(Desktop::CheckedSumEdit) => println!("cargo:rustc-cfg=test_editor"),
        _ => {}
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let start = Instant::now();
    let logic = program
        .desktop_rust(&manifest)
        .unwrap_or_else(|e| panic!("A0: {e}"));
    let emit = start.elapsed();
    fs::write(out.join("logic.rs"), logic).expect("write logic.rs");
    if let Some(dir) = env::var_os("A0_TIMINGS") {
        fs::write(
            PathBuf::from(dir).join("phases"),
            format!("{} {}", check.as_nanos(), emit.as_nanos()),
        )
        .expect("write A0 timings");
    }
}
