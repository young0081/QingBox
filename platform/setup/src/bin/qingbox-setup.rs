#![windows_subsystem = "windows"]
fn main() {
    qingbox_setup::launch(Some(include_bytes!(concat!(
        env!("OUT_DIR"),
        "/payload.zip"
    ))));
}
