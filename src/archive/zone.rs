use std::{io, path::Path};

#[cfg(windows)]
fn stream(path: &Path) -> std::path::PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(":Zone.Identifier");
    name.into()
}

/// 只读取区域，不将来源 URL、下载记录等私有字段传到输出文件。
#[cfg(windows)]
pub(crate) fn read(path: &Path) -> io::Result<Option<u8>> {
    use std::io::Read;
    let file = match std::fs::File::open(stream(path)) {
        Ok(file) => file,
        Err(e)
            if e.kind() == io::ErrorKind::NotFound
                || matches!(e.raw_os_error(), Some(1 | 50 | 123)) =>
        {
            return Ok(None);
        }
        Err(e) => return Err(e),
    };
    let mut bytes = Vec::new();
    file.take(8192).read_to_end(&mut bytes)?;
    let value = if let Some(data) = bytes.strip_prefix(&[0xff, 0xfe]) {
        String::from_utf16_lossy(
            &data
                .chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .collect::<Vec<_>>(),
        )
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    };
    let mut in_zone = false;
    let mut zone = None;
    for line in value.trim_start_matches('\u{feff}').lines().map(str::trim) {
        if line.starts_with('[') {
            in_zone = line.eq_ignore_ascii_case("[ZoneTransfer]");
        } else if in_zone
            && let Some((key, value)) = line.split_once('=')
            && key.trim().eq_ignore_ascii_case("ZoneId")
            && let Ok(id @ 0..=4) = value.trim().parse::<u8>()
        {
            zone = zone.max(Some(id));
        }
    }
    // 对已存在但不能识别的来源标记采取保守处理。
    Ok(Some(zone.unwrap_or(3)).filter(|id| *id >= 3))
}

#[cfg(windows)]
pub(crate) fn stamp(path: &Path, zone: u8) -> io::Result<()> {
    std::fs::write(stream(path), format!("[ZoneTransfer]\r\nZoneId={zone}\r\n"))
}

#[cfg(not(windows))]
pub(crate) fn read(_: &Path) -> io::Result<Option<u8>> {
    Ok(None)
}
#[cfg(not(windows))]
pub(crate) fn stamp(_: &Path, _: u8) -> io::Result<()> {
    Ok(())
}
