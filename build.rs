#[path = "platform/windows/version.rs"]
mod version;

fn main() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed=assets/qingbox.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        version::resource()
            .set_icon("assets/qingbox.ico")
            .set("FileDescription", "轻匣 · 压缩与解压")
            .set("ProductName", "轻匣 QingBox")
            .compile()?;
    }
    Ok(())
}
