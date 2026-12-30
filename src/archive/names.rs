//! Shared with the Explorer extension. Menu titles never need to open the archive.
use std::path::Path;

pub(super) fn split_base(path: &Path) -> Option<&Path> {
    let base = Path::new(path.to_str()?.strip_suffix(".001")?);
    let ext = base.extension()?;
    (ext.eq_ignore_ascii_case("7z") || ext.eq_ignore_ascii_case("zip")).then_some(base)
}

pub(super) fn folder_stem(input: &Path) -> Option<&str> {
    let input = split_base(input).unwrap_or(input);
    let stem = input.file_stem()?.to_str()?;
    if stem.to_ascii_lowercase().ends_with(".tar")
        && input.extension().is_some_and(|ext| {
            ["gz", "bz2", "xz", "zst", "zstd"]
                .iter()
                .any(|x| ext.eq_ignore_ascii_case(x))
        })
    {
        Some(&stem[..stem.len() - 4])
    } else {
        Some(stem)
    }
}
