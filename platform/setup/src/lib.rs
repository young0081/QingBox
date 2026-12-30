pub use qingbox_shell::EXTENSIONS as ARCHIVE_EXTENSIONS;
#[path = "../../../src/ui/art.rs"]
pub mod art;
mod engine;
#[path = "../../../src/ui/theme.rs"]
pub mod theme;
mod wizard;
pub use wizard::launch;
