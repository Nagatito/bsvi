use std::{env, path::PathBuf, process::Command};
fn main() {
    let input = "assets/icons/bsvi.png";
    let exporter = "scripts/export_native_icon.py";
    println!("cargo:rerun-if-changed={input}");
    println!("cargo:rerun-if-changed={exporter}");
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("bsvi.rgba");
    let status = Command::new("python")
        .args([exporter, input])
        .arg(output)
        .status()
        .expect("start Python icon exporter");
    assert!(status.success(), "export native RGBA8 icon");
    let preview = "scripts/export_phone_preview.py";
    println!("cargo:rerun-if-changed={preview}");
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let status = Command::new("python")
        .args([preview, input])
        .arg(output)
        .arg(env!("CARGO_PKG_VERSION"))
        .status()
        .expect("start preview exporter");
    assert!(status.success(), "export phone preview");
}
