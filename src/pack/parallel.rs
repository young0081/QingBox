//! One metadata walk for progress, ordering and limits. Workers only open files
//! when needed. Per-worker channels bound the number of outstanding batches even
//! when the first one is much slower than the rest.
mod plain;
use super::{PackFormat, Traversal, ordinary};
use crate::{BLOCK, Progress, transfer, workers};
use anyhow::{Context, Result, ensure};
use sevenz_rust2::{
    ArchiveEntry, ArchiveWriter, EncoderConfiguration, SourceReader,
    encoder_options::{AesEncoderOptions, Lzma2Options},
    prepare_block,
};
use std::{
    fs::File,
    io::{self, BufReader, Cursor, Read, Seek, Write},
    path::PathBuf,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicUsize, Ordering::Relaxed},
        mpsc::sync_channel,
    },
    thread,
};
use zip::{ZipWriter, write::SimpleFileOptions};

struct Source {
    path: PathBuf,
    name: String,
    size: u64,
    directory: bool,
}

impl Source {
    fn open(&self) -> Result<File> {
        let mut options = File::options();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // FILE_FLAG_OPEN_REPARSE_POINT: don't follow a replaced leaf.
            // Keep chunks read by different workers on one stable version
            // while a source is open. FILE_SHARE_READ still allows peers.
            options.custom_flags(0x0020_0000).share_mode(1);
        }
        #[cfg(not(windows))]
        ensure!(ordinary(&self.path.symlink_metadata()?), "源文件已变为链接");
        let file = options
            .open(&self.path)
            .with_context(|| format!("无法读取 {}", self.name))?;
        let meta = file.metadata()?;
        ensure!(
            ordinary(&meta) && meta.is_file() && meta.len() == self.size,
            "源文件已变化：{}",
            self.name
        );
        Ok(file)
    }
}

pub(super) fn pack(
    mut traversal: Traversal<'_>,
    inputs: &[PathBuf],
    writer: impl Write + Seek,
    format: PackFormat,
    password: Option<&str>,
) -> Result<()> {
    let mut sources = Vec::new();
    let mut total = 0;
    traversal.enumerate(inputs, &mut |entry, path| {
        let size = entry.size.unwrap_or_default();
        total += size; // Catalog already checked the sum against MAX_BYTES.
        sources.push(Source {
            name: entry.name,
            path: path.to_owned(),
            directory: entry.directory,
            size,
        });
        Ok(())
    })?;
    let progress = traversal.progress;
    drop(traversal);
    progress.set_total(total);
    ensure!(
        password.is_none() || sources.iter().any(|s| !s.directory),
        "仅含空目录，未找到可加密的文件"
    );
    if format == PackFormat::Seven {
        seven(writer, &sources, password, progress)
    } else if let Some(password) = password {
        encrypted_zip(writer, &sources, format, password, progress)
    } else {
        plain::write(writer, &sources, format, progress)
    }
}

// Never split an entry. A single oversized item forms a streaming batch.
fn batches(mut sources: &[Source], bytes: u64, files: usize) -> Vec<&[Source]> {
    let mut groups = Vec::new();
    while !sources.is_empty() {
        let mut n = 1;
        let mut size = sources[0].size;
        while n < sources.len().min(files) && size + sources[n].size <= bytes {
            size += sources[n].size;
            n += 1;
        }
        groups.push(&sources[..n]);
        sources = &sources[n..];
    }
    groups
}

fn ordered<I: Sync, S, T: Send>(
    groups: &[I],
    count: usize,
    ahead: usize,
    init: impl Fn() -> S + Sync,
    prepare: impl Fn(&mut S, &I) -> Result<T> + Sync,
    mut append: impl FnMut(&I, T) -> Result<()>,
) -> Result<()> {
    let count = count.min(groups.len());
    if count <= 1 {
        let mut state = init();
        for group in groups {
            append(group, prepare(&mut state, group)?)?;
        }
        return Ok(());
    }
    // One small owner tag per job. Unlike round-robin assignment this lets
    // idle encoders take the next piece even if a peer got a much larger file.
    // Each worker publishes its index before encoding, then sends in order
    // to its own bounded channel. No reordering buffer of payloads is needed.
    let owners: Vec<OnceLock<usize>> = (0..groups.len()).map(|_| OnceLock::new()).collect();
    let next = AtomicUsize::new(count);
    thread::scope(|scope| {
        let mut receivers = Vec::with_capacity(count);
        for id in 0..count {
            let (tx, rx) = sync_channel(ahead);
            receivers.push(rx);
            let (prepare, init, owners, next) = (&prepare, &init, &owners, &next);
            thread::Builder::new()
                .name("archive-encode".into())
                .spawn_scoped(scope, move || {
                    let mut index = id;
                    let _ = owners[index].set(id);
                    let mut state = init();
                    loop {
                        let result = prepare(&mut state, &groups[index]);
                        let failed = result.is_err();
                        if tx.send(result).is_err() || failed {
                            break;
                        }
                        index = next.fetch_add(1, Relaxed);
                        let Some(owner) = owners.get(index) else {
                            break;
                        };
                        let _ = owner.set(id);
                    }
                })?;
        }
        for (owner, group) in owners.iter().zip(groups) {
            let result = receivers[*owner.wait()]
                .recv()
                .context("压缩线程意外退出")??;
            append(group, result)?;
        }
        Ok(())
    })
}

fn encrypted_zip(
    writer: impl Write + Seek,
    sources: &[Source],
    format: PackFormat,
    password: &str,
    progress: &Progress,
) -> Result<()> {
    let mut options = zip::write::FileOptions::<()>::default();
    options = if format == PackFormat::ZipStore {
        options.compression_method(zip::CompressionMethod::Stored)
    } else {
        options
            .compression_method(zip::CompressionMethod::Deflated)
            .compression_level(Some(if format == PackFormat::ZipStandard {
                6
            } else {
                3
            }))
    };
    options = options.with_aes_encryption(zip::AesMode::Aes256, password);
    let mut out = ZipWriter::new(writer);
    let count = workers(8);
    let groups = batches(sources, 4 << 20, sources.len().div_ceil(count).clamp(1, 64));
    // A worker-local writer reuses its DEFLATE state across tiny files, and
    // also supports AES. merge_archive copies local records and rebases offsets.
    ordered(
        &groups,
        count,
        0,
        || (),
        |_, &group| {
            progress.check()?;
            if group[0].size > 8 << 20 || groups.len() == 1 {
                return Ok(None);
            }
            let mut part = ZipWriter::new(Cursor::new(Vec::new()));
            write_zip(&mut part, group, options, progress)?;
            Ok(Some(part.finish_into_readable()?))
        },
        |&group, part| {
            progress.check()?;
            if let Some(part) = part {
                out.merge_archive(part)?;
            } else {
                write_zip(&mut out, group, options, progress)?;
            }
            Ok(())
        },
    )?;
    out.finish()?.flush()?;
    Ok(())
}

fn write_zip(
    out: &mut ZipWriter<impl Write + Seek>,
    sources: &[Source],
    options: zip::write::FileOptions<'_, '_, ()>,
    progress: &Progress,
) -> Result<()> {
    let mut buffer = vec![0; BLOCK];
    for source in sources {
        progress.check()?;
        if source.directory {
            out.add_directory(format!("{}/", source.name), SimpleFileOptions::default())?;
        } else {
            let mut file = source.open()?;
            out.start_file(
                &source.name,
                options.large_file(source.size >= 4_000_000_000),
            )?;
            transfer(&mut file, out, Some(source.size), progress, &mut buffer)
                .with_context(|| format!("压缩 {} 失败", source.name))?;
        }
    }
    Ok(())
}

const SOLID_BYTES: u64 = 8 << 20;

fn seven(
    writer: impl Write + Seek,
    sources: &[Source],
    password: Option<&str>,
    progress: &Progress,
) -> Result<()> {
    let count = workers(4);
    let methods = |mut lzma: Lzma2Options| -> Vec<EncoderConfiguration> {
        lzma.set_cancellation(progress.0.cancel.clone());
        let mut methods = Vec::new();
        if let Some(password) = password {
            methods.push(AesEncoderOptions::new(password.into()).into());
        }
        methods.push(lzma.into());
        methods
    };
    let mut out = ArchiveWriter::new(writer)?;
    out.set_content_methods(methods(Lzma2Options::from_level_mt(
        2,
        count as u32,
        4 << 20,
    )));
    out.set_encrypt_header(password.is_some());
    let methods = Arc::new(methods(Lzma2Options::from_level(2)));
    let total = sources.iter().map(|s| s.size).sum::<u64>();
    let target = total.div_ceil(count as u64).clamp(1 << 20, SOLID_BYTES);
    let groups = batches(sources, target, sources.len().div_ceil(count).clamp(2, 128));
    ordered(
        &groups,
        count,
        0,
        || (),
        |_, &group| {
            progress.check()?;
            if group[0].size > SOLID_BYTES || group.iter().all(|s| s.size == 0) {
                return Ok(None);
            }
            let entries = group.iter().map(seven_entry).collect();
            let readers = group
                .iter()
                .map(|s| SourceReader::new(LazyReader::new(s, progress)))
                .collect();
            Ok(Some(prepare_block(methods.clone(), entries, readers)?))
        },
        |&group, block| {
            progress.check()?;
            if let Some(block) = block {
                out.push_prepared_block(block)?;
            } else {
                for source in group {
                    let reader = (source.size > 0).then(|| LazyReader::new(source, progress));
                    if source.size == 0 && !source.directory {
                        source.open()?;
                    }
                    let added = out.push_archive_entry(seven_entry(source), reader)?;
                    ensure!(source.size == added.size, "写入过程中源文件大小变化");
                }
            }
            Ok(())
        },
    )?;
    out.finish()?.flush()?;
    Ok(())
}

fn seven_entry(source: &Source) -> ArchiveEntry {
    if source.directory {
        ArchiveEntry::new_directory(&source.name)
    } else {
        let mut entry = ArchiveEntry::new_file(&source.name);
        entry.has_stream = source.size != 0;
        entry
    }
}

// sevenz requests all the readers for a solid block at once, but consumes
// them in order. Keep just one open file and read buffer per encoder.
struct LazyReader<'a> {
    source: &'a Source,
    progress: &'a Progress,
    file: Option<BufReader<File>>,
    remaining: u64,
    done: bool,
}

impl<'a> LazyReader<'a> {
    fn new(source: &'a Source, progress: &'a Progress) -> Self {
        Self {
            source,
            progress,
            file: None,
            remaining: source.size,
            done: source.directory,
        }
    }
}

impl Read for LazyReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.progress.check()?;
        if self.done || buf.is_empty() {
            return Ok(0);
        }
        if self.file.is_none() {
            let file = self.source.open().map_err(io::Error::other)?;
            let capacity = self.remaining.clamp(1, BLOCK as u64) as usize;
            self.file = Some(BufReader::with_capacity(capacity, file));
        }
        let n = self.file.as_mut().unwrap().read(buf)?;
        if n == 0 {
            self.done = true;
            self.file = None;
            if self.remaining != 0 {
                return Err(io::Error::other("源文件已截断"));
            }
        }
        self.remaining = self
            .remaining
            .checked_sub(n as u64)
            .ok_or_else(|| io::Error::other("源文件大小变化"))?;
        self.progress.account(n)?;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoders_can_overlap_and_emit_in_input_order() {
        let gate = std::sync::Barrier::new(2);
        let mut order = Vec::new();
        ordered(
            &[0, 1, 2, 3],
            2,
            1,
            || (),
            |_, &index| {
                if index < 2 {
                    gate.wait();
                }
                Ok((index, thread::current().id()))
            },
            |_, value| {
                order.push(value);
                Ok(())
            },
        )
        .unwrap();
        assert_ne!(order[0].1, order[1].1);
        assert_eq!(order.iter().map(|v| v.0).collect::<Vec<_>>(), [0, 1, 2, 3]);
    }

    #[test]
    fn worker_failure_drops_queued_results_and_preserves_the_error() {
        for ahead in [0, 1] {
            let mut written = Vec::new();
            let result = ordered(
                &(0..128).collect::<Vec<_>>(),
                4,
                ahead,
                || (),
                |_, &i| {
                    ensure!(i != 11, "cannot read source");
                    Ok(i)
                },
                |_, i| {
                    written.push(i);
                    Ok(())
                },
            );
            assert_eq!(result.unwrap_err().to_string(), "cannot read source");
            assert_eq!(written, (0..11).collect::<Vec<_>>());
        }
    }

    #[test]
    fn failed_assembly_unblocks_waiting_workers() {
        let result = ordered(
            &[0; 32],
            4,
            0,
            || (),
            |_, _| Ok(()),
            |_, _| anyhow::bail!("write failed"),
        );
        assert_eq!(result.unwrap_err().to_string(), "write failed");
    }
}
