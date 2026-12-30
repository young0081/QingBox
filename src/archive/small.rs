//! Decode in archive order. Independent, small ZIP writes can overlap without
//! sharing a seek cursor, weakening path checks or retaining an entire archive.
use crate::Progress;
use anyhow::{Context, Result, ensure};
use std::{
    io::Write,
    path::PathBuf,
    sync::mpsc::{SyncSender, sync_channel},
    thread::{self, JoinHandle},
};

pub(super) const LIMIT: u64 = 64 << 10;
type Item = (PathBuf, Vec<u8>);
#[derive(Default)]
pub(super) struct Writes {
    senders: Vec<SyncSender<Item>>,
    threads: Vec<JoinHandle<Result<()>>>,
    next: usize,
}

impl Writes {
    pub(super) fn new(progress: &Progress, zone: Option<u8>) -> Result<Self> {
        let count = thread::available_parallelism()
            .map_or(1, usize::from)
            .clamp(1, 4);
        let mut writes = Self::default();
        for _ in 0..count {
            let (tx, rx) = sync_channel::<Item>(8);
            let worker = progress.clone();
            writes.threads.push(
                thread::Builder::new()
                    .name("zip-write".into())
                    .stack_size(512 << 10)
                    .spawn(move || {
                        for (path, bytes) in rx {
                            worker.check()?;
                            let mut file = super::create_staged(&path, zone)?;
                            file.write_all(&bytes)?;
                            file.flush()?;
                        }
                        Ok(())
                    })?,
            );
            writes.senders.push(tx);
        }
        Ok(writes)
    }

    pub(super) fn send(&mut self, path: PathBuf, bytes: Vec<u8>) -> Result<()> {
        ensure!(bytes.len() <= LIMIT as usize, "小文件写入缓冲超限");
        if self.senders[self.next].send((path, bytes)).is_err() {
            self.finish()?;
            anyhow::bail!("文件写入线程已退出");
        }
        self.next = (self.next + 1) % self.senders.len();
        Ok(())
    }

    pub(super) fn finish(&mut self) -> Result<()> {
        self.senders.clear();
        let mut result = Ok(());
        for handle in self.threads.drain(..) {
            let current = handle
                .join()
                .unwrap_or_else(|_| Err(anyhow::anyhow!("写入线程意外退出")));
            result = result.and(current);
        }
        result.context("写入 ZIP 小文件失败")
    }
}

impl Drop for Writes {
    fn drop(&mut self) {
        // Always join before the extraction stage is discarded, even on a late CRC error.
        let _ = self.finish();
    }
}
