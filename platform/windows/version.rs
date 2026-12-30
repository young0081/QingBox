use winresource::{VersionInfo, WindowsResource};

pub fn resource() -> WindowsResource {
    let major: u16 = env!("CARGO_PKG_VERSION_MAJOR").parse().unwrap();
    let minor: u16 = env!("CARGO_PKG_VERSION_MINOR").parse().unwrap();
    let mut patch: u16 = env!("CARGO_PKG_VERSION_PATCH").parse().unwrap();
    // Place 1.0.3-dev.N between the Windows packages 1.0.2.0 and 1.0.3.0.
    let revision = match env!("CARGO_PKG_VERSION_PRE") {
        "" => 0,
        pre => {
            patch = patch
                .checked_sub(1)
                .expect("dev builds need a patch number");
            pre.strip_prefix("dev.")
                .and_then(|n| n.parse::<u16>().ok())
                .filter(|n| *n > 0)
                .expect("expected -dev.N with N in 1..=65535")
        }
    };
    let value = [major, minor, patch, revision]
        .into_iter()
        .fold(0u64, |acc, part| (acc << 16) | u64::from(part));
    let mut res = WindowsResource::new();
    res.set(
        "FileVersion",
        &format!("{major}.{minor}.{patch}.{revision}"),
    )
    .set_version_info(VersionInfo::FILEVERSION, value)
    .set_version_info(VersionInfo::PRODUCTVERSION, value);
    res
}
