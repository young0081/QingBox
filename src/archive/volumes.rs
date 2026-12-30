use crate::Progress;
use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::Arc,
};

pub(super) const MAX_PARTS: usize = 512;

use super::names::split_base;

pub(super) fn safe_part(path: &Path) -> Result<fs::Metadata> {
    let meta =
        fs::symlink_metadata(path).with_context(|| format!("无法读取分卷 {}", path.display()))?;
    ensure!(meta.is_file() && meta.len() > 0, "分卷为空或不是普通文件");
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(meta.file_attributes() & 0x400 == 0, "不支持重解析点分卷");
    }
    Ok(meta)
}

struct Part {
    start: u64,
    path: PathBuf,
}

/// 使用偏移表随机定位，读跨卷内容时只需保持一个文件句柄。
pub(super) struct Parts {
    parts: Arc<[Part]>,
    end: u64,
    pos: u64,
    active: usize,
    current: File,
}

impl Parts {
    /// Reuse the volume map, but never duplicate the OS file cursor with try_clone.
    pub(super) fn reopen(&self) -> io::Result<Self> {
        let current = File::open(&self.parts[0].path)?;
        if current.metadata()?.len() != self.parts.get(1).map_or(self.end, |p| p.start) {
            return Err(io::Error::other("读取过程中压缩包大小变化"));
        }
        Ok(Self {
            parts: self.parts.clone(),
            end: self.end,
            pos: 0,
            active: 0,
            current,
        })
    }

    pub fn zone(&self) -> Result<Option<u8>> {
        let mut zone = None;
        for part in self.parts.iter() {
            zone = zone.max(super::zone::read(&part.path)?);
        }
        Ok(zone)
    }

    pub fn open(first: &Path, progress: &Progress) -> Result<Self> {
        if let Some(ext) = first.extension().and_then(|x| x.to_str())
            && ext.len() == 3
            && ext != "001"
            && ext.bytes().all(|b| b.is_ascii_digit())
            && split_base(&first.with_extension("001")).is_some()
        {
            anyhow::bail!("请打开 .001 首卷，并将所有分卷放在同一目录");
        }
        let current = File::open(first).context("无法打开压缩包")?;
        let mut end = current.metadata()?.len();
        let mut parts = vec![Part {
            start: 0,
            path: first.to_owned(),
        }];
        if split_base(first).is_some() {
            safe_part(first)?;
            for number in 2..=MAX_PARTS + 1 {
                progress.check()?;
                let path = first.with_extension(format!("{number:03}"));
                if !path.try_exists()? {
                    if first
                        .with_extension(format!("{:03}", number + 1))
                        .try_exists()?
                    {
                        anyhow::bail!("缺少分卷 {}", path.display());
                    }
                    break;
                }
                ensure!(number <= MAX_PARTS, "分卷数量超过 {MAX_PARTS}");
                let meta = safe_part(&path)?;
                parts.push(Part { start: end, path });
                end = end.checked_add(meta.len()).context("分卷总长度溢出")?;
            }
        }
        Ok(Self {
            parts: parts.into(),
            end,
            pos: 0,
            active: 0,
            current,
        })
    }
}

impl Read for Parts {
    fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
        if data.is_empty() || self.pos >= self.end {
            return Ok(0);
        }
        let i = self.parts.partition_point(|v| v.start <= self.pos) - 1;
        if self.active != i {
            let mut file = File::open(&self.parts[i].path)?;
            file.seek(SeekFrom::Start(self.pos - self.parts[i].start))?;
            self.current = file;
            self.active = i;
        }
        let stop = self.parts.get(i + 1).map_or(self.end, |v| v.start);
        let limit = (stop - self.pos).min(data.len() as u64) as usize;
        let n = self.current.read(&mut data[..limit])?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "文件或分卷已截断",
            ));
        }
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for Parts {
    fn stream_position(&mut self) -> io::Result<u64> {
        Ok(self.pos)
    }

    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let offset = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::Current(n) => self.pos.checked_add_signed(n),
            SeekFrom::End(n) => self.end.checked_add_signed(n),
        }
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "文件偏移量越界"))?;
        if offset != self.pos
            && offset >= self.parts[self.active].start
            && self
                .parts
                .get(self.active + 1)
                .is_none_or(|v| offset < v.start)
        {
            self.current
                .seek(SeekFrom::Start(offset - self.parts[self.active].start))?;
        }
        self.pos = offset;
        Ok(offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reopened_volume_readers_keep_independent_offsets() {
        let root = tempfile::tempdir().unwrap();
        let first = root.path().join("parts.zip.001");
        fs::write(&first, b"abcde").unwrap();
        fs::write(first.with_extension("002"), b"fghij").unwrap();
        let mut a = Parts::open(&first, &Progress::default()).unwrap();
        a.seek(SeekFrom::Start(3)).unwrap();
        let mut b = a.reopen().unwrap();
        assert!(Arc::ptr_eq(&a.parts, &b.parts));
        let mut buf = [0; 3];
        b.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"abc");
        a.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"def");
        b.seek(SeekFrom::End(-3)).unwrap();
        b.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"hij");
        a.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"ghi");
        b.seek(SeekFrom::Start(4)).unwrap();
        b.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"efg");
    }
}
