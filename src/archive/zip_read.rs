use super::{Job, PasswordRequired, ZipEncoding, create_staged, ordinary_mode, volumes::Parts};
use crate::{BLOCK, MAX_ENTRIES, Progress, workers, zip_io::ZipReader};
use anyhow::{Context, Result, ensure};
use std::{
    io::{self, Read, Write},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
        mpsc::sync_channel,
    },
    thread,
};
use zip::{CompressionMethod, ZipArchive, ZipReadOptions};

struct Member {
    index: usize,
    entry: usize,
}

struct PeerReader<'a, R> {
    inner: R,
    failed: &'a AtomicBool,
}

impl<R: Read> Read for PeerReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.failed.load(Relaxed) {
            return Err(io::Error::other("其他 ZIP 条目处理失败"));
        }
        self.inner.read(buf)
    }
}

impl Job<'_> {
    pub(super) fn zip(&mut self, source: Parts) -> Result<()> {
        let mut archive = ZipArchive::new(ZipReader::new(source))?;
        ensure!(archive.len() <= MAX_ENTRIES, "超过 10 万条目上限");
        ensure!(!archive.has_duplicate_names(), "ZIP 存在重复文件名");
        let mut tasks = Vec::new();
        let mut total = 0;
        for i in 0..archive.len() {
            let meta = archive.by_index_data(i)?;
            let encrypted = meta.encrypted();
            ensure!(
                !meta.is_symlink() && meta.external_attributes() & 0x400 == 0,
                "不支持链接或重解析点"
            );
            ordinary_mode(meta.unix_mode().unwrap_or_default())?;
            // ZIP 通用标志第 11 位明确指定 UTF-8，旧代码页只适用于未标记的文件名。
            let encoding = match self.options.encoding {
                ZipEncoding::Standard => None,
                ZipEncoding::Utf8 => Some(encoding_rs::UTF_8),
                ZipEncoding::Gbk => Some(encoding_rs::GBK),
                ZipEncoding::Big5 => Some(encoding_rs::BIG5),
                ZipEncoding::ShiftJis => Some(encoding_rs::SHIFT_JIS),
            };
            let name = if let Some(encoding) = encoding
                && meta.flags().as_u16() & (1 << 11) == 0
            {
                encoding
                    .decode_without_bom_handling_and_without_replacement(meta.name_raw())
                    .context("文件名无法按此编码读取，请改用其他编码")?
                    .into_owned()
            } else {
                meta.name()?.into_owned()
            };
            // 某些双字节字符的尾字节恰为 0x5C，需在解码后判断目录分隔符。
            let directory = name.ends_with(['/', '\\']);
            let size = meta.size();
            ensure!(!directory || size == 0, "目录不能包含文件数据");
            if directory && matches!(name.as_str(), "." | "./" | ".\\") {
                continue;
            }
            let entry = self
                .catalog
                .add(&name, directory, Some(size), self.progress)?;
            if !self.list && self.selected(&entry.name) {
                if directory {
                    self.writer(&entry.name, true, Some(size))?;
                } else {
                    if encrypted && self.options.password.is_none() {
                        return Err(PasswordRequired.into());
                    }
                    total += size;
                    self.prepare(&entry.name, false, Some(size))?;
                    tasks.push(Member {
                        index: i,
                        entry: self.entries.len(),
                    });
                }
            }
            self.entries.push(entry);
        }
        if tasks.is_empty() {
            return Ok(());
        }
        self.progress.set_total(total);
        if let [task] = tasks.as_slice() {
            let entry = &self.entries[task.entry];
            let meta = archive.by_index_data(task.index)?;
            if total >= 8 << 20
                && !meta.encrypted()
                && meta.compression() == CompressionMethod::Deflated
                && self.preview.is_none()
            {
                let crc = meta.crc32();
                let compressed = meta.compressed_size();
                let mut raw = archive.by_index_raw(task.index)?;
                let output = self
                    .root
                    .map(|root| create_staged(&root.join(&entry.name), self.zone))
                    .transpose()?;
                return inflate(&mut raw, output, compressed, total, crc, self.progress)
                    .with_context(|| format!("读取或写入 {} 失败", entry.name));
            }
        }

        let metadata = archive.metadata();
        let source = archive.into_inner();
        let small = total / tasks.len() as u64 <= 32 << 10;
        let count = workers(if small && self.root.is_some() { 4 } else { 8 }).min(tasks.len());
        let dictionary = Mutex::new(());
        let next = AtomicUsize::new(0);
        let failed = AtomicBool::new(false);
        // 以相邻条目为单位领取工作，小文件复用预读，大文件按单项调度。
        let batch = if small {
            (tasks.len() / (count * 4)).clamp(1, 32)
        } else {
            1
        };
        let decode = |mut reader: ZipReader<Parts>| -> Result<()> {
            let mut buffer = vec![0; BLOCK];
            loop {
                let start = next.fetch_add(batch, Relaxed);
                if start >= tasks.len() {
                    return Ok(());
                }
                for task in &tasks[start..(start + batch).min(tasks.len())] {
                    if failed.load(Relaxed) {
                        return Ok(());
                    }
                    self.progress.check()?;
                    let entry = &self.entries[task.entry];
                    let options =
                        ZipReadOptions::new().password(self.options.password.map(str::as_bytes));
                    let meta = metadata.entry(task.index)?;
                    // Only one potentially large dictionary at a time. Other
                    // workers can continue decoding ordinary DEFLATE entries.
                    let _permit = match meta.compression() {
                        CompressionMethod::Stored | CompressionMethod::Deflated => None,
                        _ => Some(
                            dictionary
                                .lock()
                                .map_err(|_| io::Error::other("ZIP 解码中断"))?,
                        ),
                    };
                    if failed.load(Relaxed) {
                        return Ok(());
                    }
                    let mut input = PeerReader {
                        inner: meta.with_reader(&mut reader, options)?,
                        failed: &failed,
                    };
                    let mut output: Box<dyn Write> = if let Some(root) = self.root {
                        Box::new(create_staged(&root.join(&entry.name), self.zone)?)
                    } else if let Some(preview) = &self.preview {
                        ensure!(
                            entry.size.unwrap_or(0) <= super::PREVIEW_LIMIT,
                            "仅支持预览 8 MiB 以内的文件"
                        );
                        Box::new(preview.clone())
                    } else {
                        Box::new(io::sink())
                    };
                    let result = super::extract_stream(
                        &mut input,
                        &mut output,
                        entry,
                        self.progress,
                        &mut buffer,
                    );
                    // A peer reports the original cause. Do not replace that
                    // error with a secondary interruption from this reader.
                    if failed.load(Relaxed) {
                        return Ok(());
                    }
                    result?;
                }
            }
        };
        if count == 1 {
            return decode(source);
        }
        thread::scope(|scope| {
            let mut handles = Vec::new();
            for _ in 1..count {
                let reader = ZipReader::new(
                    source
                        .get_ref()
                        .reopen()
                        .inspect_err(|_| failed.store(true, Relaxed))?,
                );
                let worker = &decode;
                let stop = &failed;
                handles.push(
                    thread::Builder::new()
                        .name("zip-decode".into())
                        .spawn_scoped(scope, move || {
                            worker(reader).inspect_err(|_| stop.store(true, Relaxed))
                        })
                        .inspect_err(|_| failed.store(true, Relaxed))?,
                );
            }
            let mut result = decode(source).inspect_err(|_| failed.store(true, Relaxed));
            for handle in handles {
                result = result.and(
                    handle
                        .join()
                        .unwrap_or_else(|_| Err(anyhow::anyhow!("ZIP 解码线程意外退出"))),
                );
            }
            result
        })
    }
}

// A single DEFLATE stream has a dependent history. Drive zlib-rs with larger
// slices and overlap the next inflate with CRC and output using three buffers.
fn inflate(
    input: &mut impl Read,
    mut output: Option<std::fs::File>,
    packed: u64,
    size: u64,
    crc: u32,
    progress: &Progress,
) -> Result<()> {
    use flate2::{Decompress, FlushDecompress, Status};
    thread::scope(|scope| {
        let (free, pool) = sync_channel(3);
        let (send, ready) = sync_channel::<(Vec<u8>, usize)>(2);
        for _ in 0..3 {
            free.send(vec![0; 512 << 10])
                .map_err(|_| io::Error::other("无法初始化写入缓冲"))?;
        }
        let writer = thread::Builder::new()
            .name("zip-crc-write".into())
            .spawn_scoped(scope, move || -> Result<u32> {
                let mut hash = crc32fast::Hasher::new();
                for (buf, n) in ready {
                    progress.check()?;
                    hash.update(&buf[..n]);
                    if let Some(file) = output.as_mut() {
                        file.write_all(&buf[..n])?;
                    }
                    let _ = free.send(buf);
                }
                if let Some(mut file) = output {
                    file.flush()?;
                }
                Ok(hash.finalize())
            })?;
        let mut decode = || -> Result<()> {
            let mut decoder = Decompress::new(false);
            let mut compressed = vec![0; 256 << 10];
            let (mut begin, mut end) = (0, 0);
            loop {
                progress.check()?;
                if begin == end {
                    begin = 0;
                    end = input.read(&mut compressed)?;
                }
                let mut buf = pool.recv().context("ZIP 写入线程已退出")?;
                let before = (decoder.total_in(), decoder.total_out());
                let status =
                    decoder.decompress(&compressed[begin..end], &mut buf, FlushDecompress::None)?;
                let used = (decoder.total_in() - before.0) as usize;
                begin += used;
                let n = (decoder.total_out() - before.1) as usize;
                ensure!(decoder.total_out() <= size, "数据长于声明大小");
                progress.account(n)?;
                send.send((buf, n))
                    .map_err(|_| io::Error::other("ZIP 写入线程已退出"))?;
                if status == Status::StreamEnd {
                    ensure!(
                        decoder.total_out() == size && decoder.total_in() == packed,
                        "条目长度不匹配"
                    );
                    return Ok(());
                }
                ensure!(n + used > 0, "DEFLATE 数据不完整");
            }
        };
        let result = decode();
        drop(send);
        let actual = writer
            .join()
            .map_err(|_| anyhow::anyhow!("ZIP 写入线程意外退出"))??;
        result?;
        ensure!(actual == crc, "ZIP 校验和不匹配");
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peer_error_stops_the_next_read_of_an_active_entry() {
        let failed = AtomicBool::new(false);
        let mut input = PeerReader {
            inner: &b"firstsecond"[..],
            failed: &failed,
        };
        let mut buf = [0; 5];
        input.read_exact(&mut buf).unwrap();
        failed.store(true, Relaxed);
        assert!(input.read(&mut buf).is_err());
        assert_eq!(input.inner, b"second");
    }

    #[test]
    fn cancelling_a_large_stream_joins_the_output_thread() {
        struct CancelOnRead(Progress);
        impl Read for CancelOnRead {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                self.0.cancel();
                buf[..2].copy_from_slice(&[3, 0]);
                Ok(2)
            }
        }
        let progress = Progress::default();
        let err = inflate(
            &mut CancelOnRead(progress.clone()),
            None,
            2,
            0,
            0,
            &progress,
        )
        .unwrap_err();
        assert!(err.to_string().contains("任务已取消"));
    }
}
