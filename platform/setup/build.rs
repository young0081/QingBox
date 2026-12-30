use sha2::{Digest, Sha256};
use std::{env, fs, path::PathBuf};
#[path = "../windows/version.rs"]
mod version;

fn main() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed=../../assets/qingbox.ico");
    println!("cargo:rerun-if-env-changed=QINGBOX_PAYLOAD");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("payload.zip");
    let bytes = if let Some(payload) = env::var_os("QINGBOX_PAYLOAD") {
        println!("cargo:rerun-if-changed={}", payload.to_string_lossy());
        fs::read(payload)?
    } else {
        Vec::new()
    };
    println!(
        "cargo:rustc-env=QINGBOX_PAYLOAD_SHA256={}",
        Sha256::digest(&bytes)
            .iter()
            .map(|x| format!("{x:02x}"))
            .collect::<String>()
    );
    fs::write(out, bytes)?;
    version::resource()
        .set_icon("../../assets/qingbox.ico")
        .set("ProductName", "轻匣 QingBox")
        .set("FileDescription", "轻匣 · 安装与卸载")
        .compile()
}
