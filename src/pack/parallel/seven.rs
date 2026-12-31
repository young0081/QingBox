//! Split the work either between independent solid blocks, or inside a
//! streaming LZMA2 block. Never create a full thread pool per worker.
use super::{Source, batches, ordered};
use crate::{BLOCK, MAX_BYTES, Progress, workers};
use anyhow::{Result, ensure};
use sevenz_rust2::{
    ArchiveEntry, ArchiveWriter, EncoderConfiguration, EncoderMethod, SourceReader,
    encoder_options::{AesEncoderOptions, Lzma2Options},
    prepare_block,
};
use std::{
    cell::RefCell,
    fs::File,
    io::{self, BufReader, Read, Seek, SeekFrom, Write},
    sync::Arc,
};

const MIB: u64 = 1 << 20;
const MAX_THREADS: usize = 16;
const BUFFERED: u64 = 4 * MIB;
const MAX_DICT: u64 = 24 * MIB;

#[derive(Clone, Copy)]
struct Budget {
    threads: usize,
    max_chunk: u64,
    fast: bool,
}

impl Budget {
    fn new(cpus: usize, available: Option<u64>, fast: bool) -> Self {
        // Approximate per-lane cost including the dictionary, match finder,
        // input and queued results. Leave room for other apps and the cache.
        let available = available.unwrap_or(1024 * MIB);
        let memory = if !fast && available >= 6 * 1024 * MIB {
            available / 4
        } else {
            available / 8
        };
        let (per_thread, max_chunk) = if !fast && memory >= 1536 * MIB {
            (288 * MIB, 64 * MIB)
        } else if !fast && memory >= 512 * MIB {
            (128 * MIB, 24 * MIB)
        } else if memory >= 384 * MIB {
            (48 * MIB, 6 * MIB)
        } else {
            (32 * MIB, 2 * MIB)
        };
        Self {
            threads: cpus
                .min((memory / per_thread) as usize)
                .clamp(1, MAX_THREADS),
            max_chunk,
            fast,
        }
    }

    fn options(self, size: u64) -> Lzma2Options {
        // Spread the input over the available workers while retaining enough
        // contiguous history to match repeated data across file boundaries.
        let waves = if self.fast { 2 } else { 1 };
        let chunk = (size / (self.threads as u64 * waves)).clamp(MIB, self.max_chunk);
        let threads = self.threads.min(size.div_ceil(chunk) as usize);
        let mut lzma = if threads <= 1 {
            Lzma2Options::from_level(1)
        } else {
            Lzma2Options::from_level_mt(1, threads as u32, chunk)
        };
        let dict = dictionary_size(size.next_power_of_two().min(chunk).min(self.max_chunk / 2));
        lzma.set_dictionary_size(dict as u32);
        lzma
    }
}

// A 7z LZMA2 dictionary property can represent only 2^n or 3*2^n.
// A size between these values would be rounded down in the header only.
fn dictionary_size(limit: u64) -> u64 {
    let limit = limit.clamp(1 << 18, MAX_DICT);
    let power = 1u64 << limit.ilog2();
    if limit >= power + power / 2 {
        power + power / 2
    } else {
        power
    }
}

// Keep directory entries in traversal order. Within a single directory tree,
// adjacent files with the same extension and size often share long matches.
pub(super) fn order_for_solid(sources: &mut [Source]) {
    sources.sort_by_cached_key(|source| {
        if source.directory {
            return None;
        }
        let name = source
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        let ext = source
            .path
            .extension()
            .unwrap_or_default()
            .to_string_lossy();
        Some((
            ext.to_ascii_lowercase(),
            source.size,
            name.to_ascii_lowercase(),
        ))
    });
}

pub(super) fn write(
    writer: impl Write + Seek,
    sources: &[Source],
    password: Option<&str>,
    progress: &Progress,
    fast: bool,
) -> Result<()> {
    #[cfg(windows)]
    let available = qingbox_windows::available_memory();
    #[cfg(not(windows))]
    let available = None;
    let budget = Budget::new(workers(MAX_THREADS), available, fast);
    // LZMA2 increments the counter directly after encoding, rather than
    // crediting the potentially large read-ahead queue as completed work.
    let total = sources.iter().map(|s| s.size).sum::<u64>();
    ensure!(
        total <= MAX_BYTES.saturating_sub(progress.bytes()),
        "超过单次任务 64 GiB 上限"
    );
    let aes = password.map(|p| AesEncoderOptions::new(p.into()));
    let mut out = ArchiveWriter::new(writer)?;
    // The header also needs the key for archives with only empty files.
    out.set_encrypt_header(aes.is_some());
    if let Some(options) = &aes {
        out.set_content_methods(vec![options.clone().into()]);
    }
    let scratch = input();
    let mut probe = None;
    // Bound both initial sampling latency and the number of queued entries.
    let (bytes, entries) = if fast {
        (256 * MIB, 4096)
    } else {
        (1024 * MIB, 16384)
    };
    for window in batches(sources, bytes, entries) {
        let jobs = plan(window, budget, progress, &mut probe)?;
        let mut pending = jobs.as_slice();
        while let Some(job) = pending.first() {
            progress.check()?;
            if job.buffered() {
                let n = pending.iter().take_while(|j| j.buffered()).count();
                ordered(
                    &pending[..n],
                    budget.threads,
                    1,
                    input,
                    |buffer, job| {
                        progress.check()?;
                        let methods = job.methods(
                            Budget {
                                threads: 1,
                                ..budget
                            },
                            aes.as_ref(),
                            progress,
                        );
                        let readers = readers(job, buffer, progress);
                        Ok(prepare_block(Arc::new(methods), job.entries(), readers)?)
                    },
                    |_, block| {
                        progress.check()?;
                        out.push_prepared_block(block)?;
                        Ok(())
                    },
                )?;
                pending = &pending[n..];
            } else {
                if job.size == 0 {
                    for source in job.sources {
                        progress.check()?;
                        if !source.directory {
                            source.open()?;
                        }
                        out.push_archive_entry(entry(source), None::<io::Empty>)?;
                    }
                } else {
                    out.set_content_methods(job.methods(budget, aes.as_ref(), progress));
                    let readers = readers(job, &scratch, progress);
                    out.push_archive_entries(job.entries(), readers)?;
                }
                pending = &pending[1..];
            }
        }
    }
    progress.check()?;
    out.finish()?.flush()?;
    Ok(())
}

struct Job<'a> {
    sources: &'a [Source],
    size: u64,
    store: bool,
}

impl Job<'_> {
    fn buffered(&self) -> bool {
        self.size > 0 && self.size <= BUFFERED
    }

    fn entries(&self) -> Vec<ArchiveEntry> {
        self.sources.iter().map(entry).collect()
    }

    fn methods(
        &self,
        budget: Budget,
        aes: Option<&AesEncoderOptions>,
        progress: &Progress,
    ) -> Vec<EncoderConfiguration> {
        let mut methods = Vec::with_capacity(2);
        if let Some(aes) = aes {
            methods.push(aes.clone().into());
        }
        if self.store {
            methods.push(EncoderMethod::COPY.into());
        } else {
            let mut lzma = budget.options(self.size);
            lzma.set_progress(progress.0.bytes.clone());
            lzma.set_cancellation(progress.0.cancel.clone());
            methods.push(lzma.into());
        }
        methods
    }
}

// Keep independent blocks for short jobs and tiny file trees. Large runs
// share an encoder across file boundaries, including consecutive big files.
fn plan<'a>(
    sources: &'a [Source],
    budget: Budget,
    progress: &Progress,
    probe: &mut Option<Probe>,
) -> Result<Vec<Job<'a>>> {
    let mut jobs = Vec::new();
    let mut first = 0;
    let count = budget.threads;
    // Keep archives and other high-entropy files in the solid stream when
    // another version of the same file may fit into the history.
    let shared = if !budget.fast && sources.len() > 8 {
        MAX_DICT.min(budget.max_chunk / 2)
    } else {
        0
    };
    for (i, source) in sources.iter().enumerate() {
        progress.check()?;
        if source.size < MIB || source.size <= shared {
            continue;
        }
        let probe = match probe {
            Some(p) => p,
            None => probe.insert(Probe::new()?),
        };
        if probe.incompressible(source, progress)? {
            group(&mut jobs, &sources[first..i], count);
            jobs.push(Job {
                sources: &sources[i..=i],
                size: source.size,
                store: true,
            });
            first = i + 1;
        }
    }
    group(&mut jobs, &sources[first..], count);
    Ok(jobs)
}

fn group<'a>(jobs: &mut Vec<Job<'a>>, sources: &'a [Source], count: usize) {
    let total = sources.iter().map(|s| s.size).sum::<u64>();
    if sources.is_empty() {
        return;
    }
    if total == 0 || total > 32 * MIB || sources.iter().any(|s| s.size > BUFFERED) {
        jobs.push(Job {
            sources,
            size: total,
            store: false,
        });
        return;
    }
    let bytes = total.div_ceil(count as u64).clamp(MIB, BUFFERED);
    let files = sources.len().div_ceil(count).clamp(2, 256);
    for part in batches(sources, bytes, files) {
        jobs.push(Job {
            sources: part,
            size: part.iter().map(|s| s.size).sum(),
            store: false,
        });
    }
}

// Probe several parts together so repeated samples still get compressed.
// Zstd is only a cheap trial. The actual output is always 7z Copy or LZMA2.
struct Probe {
    codec: zstd::bulk::Compressor<'static>,
    sample: Vec<u8>,
    output: Vec<u8>,
}

impl Probe {
    fn new() -> Result<Self> {
        Ok(Self {
            codec: zstd::bulk::Compressor::new(1)?,
            sample: vec![0; 8 * 8192],
            output: vec![0; 128 << 10],
        })
    }
    fn incompressible(&mut self, source: &Source, progress: &Progress) -> Result<bool> {
        let mut file = source.open()?;
        // Include both ends and stagger the other offsets: regularly spaced
        // samples can all land on the noisy half of periodic binary data.
        let mut zip = false;
        let positions = [0, 11, 29, 43, 50, 73, 89, 100];
        for (percent, buf) in positions.into_iter().zip(self.sample.chunks_mut(8192)) {
            progress.check()?;
            // ZIP's central directory is plain metadata even for compressed
            // members. Sample the payload just before it instead.
            let percent = if zip && percent == 100 { 97 } else { percent };
            let end = source.size - buf.len() as u64;
            // An aligned sample catches repeated power-of-two binary records,
            // even when the record itself looks like random data.
            let offset = if percent == 50 {
                1u64 << end.ilog2()
            } else {
                end * percent / 100
            };
            file.seek(SeekFrom::Start(offset))?;
            file.read_exact(buf)?;
            if percent == 0 {
                zip = buf.starts_with(b"PK\x03\x04");
                if self.codec.compress_to_buffer(buf, &mut self.output[..])? < buf.len() * 9 / 10 {
                    return Ok(false);
                }
            }
        }
        let n = self
            .codec
            .compress_to_buffer(&self.sample, &mut self.output[..])?;
        Ok(n >= self.sample.len() * 99 / 100)
    }
}

fn entry(source: &Source) -> ArchiveEntry {
    if source.directory {
        ArchiveEntry::new_directory(&source.name)
    } else {
        let mut entry = ArchiveEntry::new_file(&source.name);
        entry.has_stream = source.size != 0;
        entry
    }
}

// sevenz asks for all the readers together, then drains each one to EOF.
// Keep one reusable BufReader per lane, releasing each file before the next.
#[derive(Default)]
struct Current(Option<File>);
impl Read for Current {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0
            .as_mut()
            .ok_or_else(|| io::Error::other("源文件未打开"))?
            .read(buf)
    }
}
type Input = RefCell<BufReader<Current>>;
fn input() -> Input {
    RefCell::new(BufReader::with_capacity(BLOCK, Current::default()))
}
fn readers<'a>(
    job: &Job<'a>,
    input: &'a Input,
    progress: &'a Progress,
) -> Vec<SourceReader<LazyReader<'a>>> {
    job.sources
        .iter()
        .map(|source| {
            SourceReader::new(LazyReader {
                source,
                progress,
                input,
                store: job.store,
                remaining: source.size,
                done: source.directory,
            })
        })
        .collect()
}

struct LazyReader<'a> {
    source: &'a Source,
    progress: &'a Progress,
    input: &'a Input,
    store: bool,
    remaining: u64,
    done: bool,
}

impl Read for LazyReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.progress.check()?;
        if self.done || buf.is_empty() {
            return Ok(0);
        }
        let mut reader = self.input.borrow_mut();
        if reader.get_ref().0.is_none() {
            reader.get_mut().0 = Some(self.source.open().map_err(io::Error::other)?);
        }
        let n = reader.read(buf)?;
        if n == 0 {
            self.done = true;
            reader.get_mut().0 = None;
            if self.remaining != 0 {
                return Err(io::Error::other("源文件已截断"));
            }
        }
        self.remaining = self
            .remaining
            .checked_sub(n as u64)
            .ok_or_else(|| io::Error::other("源文件大小变化"))?;
        if self.store {
            self.progress.account(n)?;
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn source(size: u64) -> Source {
        Source {
            name: "test".into(),
            path: PathBuf::new(),
            directory: false,
            size,
        }
    }

    #[test]
    fn dictionary_is_exactly_representable_in_the_7z_header() {
        assert_eq!(dictionary_size(5 * MIB), 4 * MIB);
        assert_eq!(dictionary_size(6 * MIB), 6 * MIB);
        assert_eq!(dictionary_size(15 * MIB), 12 * MIB);
        for limit in (1 << 18..=128 * MIB).step_by(65537) {
            let dict = dictionary_size(limit);
            assert!(dict <= limit);
            assert!((0..40).any(|p| ((2u64 | (p & 1)) << (p / 2 + 11)) == dict));
        }
    }

    #[test]
    fn budget_respects_ram_cpu_and_minimum() {
        for fast in [true, false] {
            assert_eq!(Budget::new(16, Some(0), fast).threads, 1);
            assert_eq!(Budget::new(16, Some(512 * MIB), fast).threads, 2);
            assert_eq!(Budget::new(16, None, fast).threads, 4);
            assert_eq!(Budget::new(16, None, fast).max_chunk, 2 * MIB);
            assert_eq!(Budget::new(3, Some(8192 * MIB), fast).threads, 3);
            assert_eq!(
                Budget::new(64, Some(32 * 1024 * MIB), fast).threads,
                MAX_THREADS
            );
        }
        assert_eq!(Budget::new(16, Some(8192 * MIB), true).max_chunk, 6 * MIB);
        assert_eq!(Budget::new(16, Some(8192 * MIB), false).max_chunk, 64 * MIB);
    }

    #[test]
    fn adjacent_large_files_share_one_stream_and_large_entries_stay_bounded() {
        let input = [
            source(9 * MIB),
            source(10 * MIB),
            source(0),
            source(12 * MIB),
        ];
        let mut jobs = Vec::new();
        group(&mut jobs, &input, 16);
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].size, 31 * MIB);
        assert!(!jobs[0].buffered());
        let big = [source(64 * 1024 * MIB)];
        let mut jobs = Vec::new();
        group(&mut jobs, &big, 16);
        assert_eq!(jobs.len(), 1);
        assert!(!jobs[0].buffered());
    }

    #[test]
    fn cancelled_probe_and_changed_source_are_reported() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data");
        File::create(&path).unwrap().set_len(MIB).unwrap();
        let sources = [Source {
            path,
            ..source(MIB)
        }];
        let progress = Progress::default();
        let budget = Budget::new(4, None, false);
        let jobs = plan(&sources, budget, &progress, &mut None).unwrap();
        assert_eq!(progress.bytes(), 0);
        std::fs::write(&sources[0].path, b"changed").unwrap();
        let buffer = input();
        let mut readers = readers(&jobs[0], &buffer, &progress);
        assert!(readers[0].read(&mut [0; 1024]).is_err());
        progress.cancel();
        assert!(plan(&sources, budget, &progress, &mut None).is_err());
        assert_eq!(progress.bytes(), 0);
    }
}
