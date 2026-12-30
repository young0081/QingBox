//! Seekable staging lets ZIP/7Z rewrite their headers without building a second copy.
use crate::{Progress, archive::publish};
use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

pub(super) enum Output {
    Single(tempfile::NamedTempFile, crate::Stage),
    Parts(Parts),
}

pub(super) struct Parts {
    stage: crate::Stage,
    limit: u64,
    pos: u64,
    end: u64,
    open: Option<(u64, File)>,
}

fn part(base: &Path, index: u64) -> PathBuf {
    let mut name = base.as_os_str().to_owned();
    name.push(format!(".{index:03}"));
    name.into()
}

fn ensure_unused(parent: &Path, output: &Path, progress: &Progress) -> Result<()> {
    let prefix = super::checked_name(output)?.to_uppercase();
    for entry in fs::read_dir(parent)? {
        progress.check()?;
        let name = entry?.file_name();
        if let Some((base, ext)) = name.to_str().and_then(|s| s.rsplit_once('.')) {
            ensure!(
                ext.len() != 3
                    || !ext.bytes().all(|b| b.is_ascii_digit())
                    || base.to_uppercase() != prefix,
                "目录中已有同名分卷，请更换名称"
            );
        }
    }
    Ok(())
}

impl Output {
    pub(super) fn new(
        parent: &Path,
        output: &Path,
        split: Option<u64>,
        progress: &Progress,
    ) -> Result<Self> {
        let stage = crate::Stage::new(parent)?;
        if let Some(limit) = split {
            ensure!(
                (64..=64u64 << 30).contains(&limit),
                "分卷大小应在 64 B 至 64 GiB 范围内"
            );
            ensure_unused(parent, output, progress)?;
            Ok(Self::Parts(Parts {
                stage,
                limit,
                pos: 0,
                end: 0,
                open: None,
            }))
        } else {
            Ok(Self::Single(
                tempfile::NamedTempFile::new_in(stage.path())?,
                stage,
            ))
        }
    }

    pub(super) fn publish(self, output: &Path, progress: &Progress) -> Result<PathBuf> {
        progress.check()?;
        match self {
            Self::Single(tmp, _stage) => {
                tmp.as_file().sync_all()?;
                progress.check()?;
                tmp.persist_noclobber(output)
                    .context("压缩包保存失败，请检查位置或更换文件名")?;
                Ok(output.to_owned())
            }
            Self::Parts(mut parts) => {
                parts.open.take();
                let count = parts.end.div_ceil(parts.limit);
                ensure!(count > 0, "压缩包为空");
                let parent = parts.stage.path().parent().context("分卷位置不正确")?;
                ensure_unused(parent, output, progress)?;
                let mut plan = Vec::with_capacity(count as usize);
                // Make the first volume visible last. A failed move rolls back earlier parts.
                for i in (1..=count).rev() {
                    progress.check()?;
                    let staged = parts.stage.path().join(i.to_string());
                    let f = OpenOptions::new().write(true).open(&staged)?;
                    ensure!(
                        f.metadata()?.len() == (parts.end - (i - 1) * parts.limit).min(parts.limit),
                        "分卷大小与期望不符"
                    );
                    f.sync_all()?;
                    plan.push((staged, part(output, i)));
                }
                progress.check()?;
                publish::commit(&plan)?;
                Ok(part(output, 1))
            }
        }
    }
}

impl Write for Output {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let p = match self {
            Self::Single(f, _) => return f.write(bytes),
            Self::Parts(p) => p,
        };
        if bytes.is_empty() {
            return Ok(0);
        }
        let index = p.pos / p.limit + 1;
        if index > 512 {
            return Err(io::Error::other("超过 512 卷，请增大每卷容量"));
        }
        if p.open.as_ref().is_none_or(|(i, _)| *i != index) {
            let file = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .open(p.stage.path().join(index.to_string()))?;
            p.open = Some((index, file));
        }
        let offset = p.pos % p.limit;
        let file = &mut p
            .open
            .as_mut()
            .ok_or_else(|| io::Error::other("无法创建压缩分卷"))?
            .1;
        file.seek(SeekFrom::Start(offset))?;
        let n = file.write(&bytes[..(bytes.len() as u64).min(p.limit - offset) as usize])?;
        p.pos += n as u64;
        p.end = p.end.max(p.pos);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Single(f, _) => f.flush(),
            Self::Parts(p) => p.open.as_mut().map_or(Ok(()), |(_, f)| f.flush()),
        }
    }
}
impl Seek for Output {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        match self {
            Self::Single(f, _) => f.seek(to),
            Self::Parts(p) => {
                let pos = match to {
                    SeekFrom::Start(n) => Some(n),
                    SeekFrom::Current(n) => p.pos.checked_add_signed(n),
                    SeekFrom::End(n) => p.end.checked_add_signed(n),
                }
                .filter(|v| *v <= p.limit * 512)
                .ok_or_else(|| io::Error::other("分卷偏移越界，请增大每卷容量"))?;
                p.pos = pos;
                Ok(pos)
            }
        }
    }
}
