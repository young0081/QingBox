//! Read disk images in place. No mount privileges and no writes to an image.
use super::Job;
use crate::{MAX_BYTES, MAX_ENTRIES, Progress};
use anyhow::{Context, Result, bail, ensure};
use atlas_fs_core::{
    error::{Error, IoContext},
    fs::{DirBatch, DirProgress, FileSystem, NodeKind, Stream},
    io::block::{BlockSource, check_range},
};
use std::{
    collections::HashSet,
    io::{self, Read, Seek, SeekFrom, Write},
    sync::{Arc, Mutex},
};

struct Image<R> {
    reader: Mutex<R>,
    len: u64,
    progress: Progress,
}

impl<R: Read + Seek + Send> BlockSource for Image<R> {
    fn len(&self) -> u64 {
        self.len
    }
    fn sector_size(&self) -> u32 {
        512
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> atlas_fs_core::error::Result<()> {
        check_range(offset, buf.len(), self.len)?;
        let op = IoContext::Read {
            offset,
            len: buf.len() as u64,
        };
        let mut read = || -> io::Result<()> {
            self.progress.check()?;
            let mut source = self
                .reader
                .lock()
                .map_err(|_| io::Error::other("镜像读取中断"))?;
            source.seek(SeekFrom::Start(offset))?;
            source.read_exact(buf)
        };
        read().map_err(|e| Error::io(op, e))
    }
}

impl Job<'_> {
    pub(super) fn image(
        &mut self,
        mut reader: impl Read + Seek + Send + 'static,
        wim: bool,
    ) -> Result<()> {
        let len = reader.seek(SeekFrom::End(0))?;
        let input = Image {
            reader: Mutex::new(reader),
            len,
            progress: self.progress.clone(),
        };
        if wim {
            self.wim(&input)
        } else {
            self.iso(Arc::new(input))
        }
    }

    fn iso(&mut self, input: Arc<dyn BlockSource>) -> Result<()> {
        let iso = atlas_iso9660::mount(input)?;
        let mut stack = vec![(iso.root(), String::new())];
        let mut visited = HashSet::new();
        let mut batch = DirBatch::new();
        while let Some((node, parent)) = stack.pop() {
            ensure!(visited.insert(node), "ISO 目录存在循环");
            let mut dir = iso.read_dir(node)?;
            loop {
                self.progress.check()?;
                batch.clear();
                let state = dir.next_batch(&mut batch, 256)?;
                for item in batch.iter() {
                    ensure!(
                        matches!(item.kind, NodeKind::File | NodeKind::Directory),
                        "ISO 包含链接或特殊文件"
                    );
                    ensure!(
                        !item.name.is_empty()
                            && !item.name.contains(['/', '\\'])
                            && !matches!(item.name, "." | ".."),
                        "镜像内存在无效路径"
                    );
                    let folder = item.kind == NodeKind::Directory;
                    let name = format!("{parent}{}", item.name);
                    let size = if folder {
                        0
                    } else {
                        item.size.context("ISO 文件长度未知")?
                    };
                    let entry = self.catalog.add(&name, folder, Some(size), self.progress)?;
                    if folder {
                        stack.push((item.node, format!("{name}/")));
                    }
                    if !self.list && self.selected(&entry.name) {
                        let mut out = self.writer(&entry.name, folder, Some(size))?;
                        if !folder && size > 0 {
                            let file = iso.open(item.node, Stream::Data)?;
                            ensure!(file.len() == size, "ISO 长度不一致");
                            let mut at = 0;
                            while at < size {
                                self.progress.check()?;
                                let n = (size - at).min(self.buffer.len() as u64) as usize;
                                file.read_at(at, &mut self.buffer[..n])?;
                                self.progress.account(n)?;
                                out.write_all(&self.buffer[..n])?;
                                at += n as u64;
                            }
                            out.flush()?;
                        }
                    }
                    self.entries.push(entry);
                }
                if state == DirProgress::Done {
                    break;
                }
            }
        }
        Ok(())
    }

    fn wim(&mut self, input: &dyn BlockSource) -> Result<()> {
        use atlas_wim::{Data, Kind, Limits, Wim};
        let limits = Limits {
            max_entries: MAX_ENTRIES as u64,
            max_metadata: 64 << 20,
            max_output: MAX_BYTES,
        };
        let wim = Wim::parse(input, &limits)?;
        ensure!(wim.parts().1 <= 1, "不支持跨文件 WIM 镜像");
        for item in wim.entries() {
            ensure!(
                item.kind != Kind::Symlink && item.link.is_none() && item.attributes & 0x400 == 0,
                "WIM 中存在链接或重解析点"
            );
            let folder = item.kind == Kind::Dir;
            let entry = self
                .catalog
                .add(&item.path, folder, Some(item.size), self.progress)?;
            if !self.list && self.selected(&entry.name) {
                let inner = self.writer(&entry.name, folder, entry.size)?;
                let mut writer = super::formats::Metered {
                    inner,
                    progress: self.progress.clone(),
                };
                let size = match item.data {
                    Data::Resource(i) => wim.extract(input, i, &mut writer, &limits)?,
                    Data::None => 0,
                    Data::Missing => bail!("WIM 资源不完整"),
                };
                ensure!(size == item.size, "WIM 数据长度不匹配");
                writer.flush()?;
            }
            self.entries.push(entry);
        }
        Ok(())
    }
}
