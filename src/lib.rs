//! 轻匣的归档核心。每个任务使用一个独立的 Progress。
mod archive;
#[cfg(windows)]
pub mod explorer;
mod guard;
mod pack;
mod staging;
mod zip_io;
pub use staging::{Interrupted, Stage};

pub use archive::{
    Action, PREVIEW_LIMIT, ReadOptions, Report, ZipEncoding, intended_folder, needs_password,
    process, process_with, suggested_folder,
};
pub use pack::{
    PackFormat, ZipPlan, copy_zip, create_archive, create_archive_with_password,
    create_with_options, create_zip, seven_item, zip_folder,
};

use anyhow::{Result, ensure};
use std::{
    io::{self, Read, Write},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
};

const MAX_BYTES: u64 = 64 << 30;
const MAX_ENTRIES: usize = 100_000;
const BLOCK: usize = 128 * 1024;

#[derive(Default)]
struct Counters {
    cancel: Arc<AtomicBool>,
    bytes: Arc<AtomicU64>,
    total: AtomicU64,
    entries: AtomicU64,
}

/// 可跨线程克隆的进度快照来源。取消在下一次条目或字节块检查时生效。
#[derive(Clone, Default)]
pub struct Progress(Arc<Counters>);

impl Progress {
    pub fn cancel(&self) {
        self.0.cancel.store(true, Relaxed);
    }

    pub fn cancelled(&self) -> bool {
        self.0.cancel.load(Relaxed)
    }

    pub fn bytes(&self) -> u64 {
        self.0.bytes.load(Relaxed)
    }

    pub fn entries(&self) -> u64 {
        self.0.entries.load(Relaxed)
    }

    /// A display hint only. Limits and final lengths are checked independently.
    pub fn total_bytes(&self) -> Option<u64> {
        let total = self.0.total.load(Relaxed);
        (total > 0).then_some(total)
    }

    fn set_total(&self, total: u64) {
        self.0.total.store(total, Relaxed);
    }

    fn check(&self) -> io::Result<()> {
        if self.cancelled() {
            return Err(io::Error::other("任务已取消"));
        }
        Ok(())
    }

    fn account(&self, amount: usize) -> io::Result<()> {
        self.check()?;
        self.0
            .bytes
            .fetch_update(Relaxed, Relaxed, |v| {
                v.checked_add(amount as u64).filter(|n| *n <= MAX_BYTES)
            })
            .map_err(|_| io::Error::other("超过单次任务 64 GiB 上限"))?;
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub directory: bool,
    pub size: Option<u64>,
}

/// 读到 EOF 以验证校验和。输出端由文件或归档的所有者负责结束和刷新。
fn transfer(
    input: &mut dyn Read,
    output: &mut dyn Write,
    size: Option<u64>,
    progress: &Progress,
    buffer: &mut [u8],
) -> Result<()> {
    let mut count = 0_u64;
    loop {
        progress.check()?;
        let n = input.read(buffer)?;
        if n == 0 {
            break;
        }
        progress.account(n)?;
        count = count
            .checked_add(n as u64)
            .ok_or_else(|| io::Error::other("长度溢出"))?;
        ensure!(size.is_none_or(|total| count <= total), "数据长于声明大小");
        output.write_all(&buffer[..n])?;
    }
    ensure!(size.is_none_or(|total| count == total), "条目数据不完整");
    Ok(())
}

fn workers(limit: usize) -> usize {
    std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(limit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfer_never_flushes_an_archive_entry() {
        struct Writer;
        impl Write for Writer {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                Ok(buf.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                panic!("a transfer must not flush a shared archive writer")
            }
        }
        transfer(
            &mut b"1234".as_slice(),
            &mut Writer,
            Some(4),
            &Progress::default(),
            &mut [0; 2],
        )
        .unwrap();
    }

    #[test]
    fn cancellation_between_blocks_stops_further_output() {
        struct CancelOnWrite(Progress);
        impl Write for CancelOnWrite {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.0.cancel();
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let progress = Progress::default();
        let mut output = CancelOnWrite(progress.clone());
        let input = b"12345678";
        let result = transfer(
            &mut input.as_slice(),
            &mut output,
            Some(8),
            &progress,
            &mut [0; 4],
        );
        assert!(result.is_err());
        assert_eq!(progress.bytes(), 4);
    }
}
