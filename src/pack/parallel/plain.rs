//! Unencrypted ZIP, methods 0 and 8. A prepared file in zip-rs owns the
//! entire compressed payload. Here even a ZIP64 entry can be assembled as
//! pieces arrive, with no scratch archive or per-entry flush.
use super::{PackFormat, Progress, Source, ordered, workers};
use anyhow::{Context, Result, ensure};
use crc32fast::Hasher;
use flate2::{Compress, Compression, FlushCompress, Status};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
};

const CHUNK: u64 = 1 << 20;
const MAX32: u64 = u32::MAX as u64;

struct Piece<'a> {
    file: &'a Source,
    offset: u64,
    len: usize,
}

impl Piece<'_> {
    fn last(&self) -> bool {
        self.offset + self.len as u64 == self.file.size
    }
}

struct Encoder<'a> {
    deflate: Option<Compress>,
    input: Vec<u8>,
    current: Option<(&'a Source, File)>,
}

struct Encoded {
    bytes: Vec<u8>,
    crc: Hasher,
    method: u16,
}

impl<'a> Encoder<'a> {
    fn encode(&mut self, piece: &Piece<'a>, progress: &Progress) -> Result<Encoded> {
        progress.check()?;
        let mut crc = Hasher::new();
        if piece.file.directory {
            return Ok(Encoded {
                bytes: Vec::new(),
                crc,
                method: 0,
            });
        }
        // Retain at most one handle per worker across chunks of a large file.
        let mut file = match self.current.take() {
            Some((source, file)) if std::ptr::eq(source, piece.file) => file,
            _ => piece.file.open()?,
        };
        if piece.offset != 0 {
            file.seek(SeekFrom::Start(piece.offset))?;
        }
        self.input.resize(piece.len, 0);
        file.read_exact(&mut self.input)?;
        if piece.last() {
            ensure!(file.read(&mut [0])? == 0, "压缩过程中源文件大小变化");
        } else {
            self.current = Some((piece.file, file));
        }
        progress.account(piece.len)?;
        crc.update(&self.input);
        let Some(deflate) = &mut self.deflate else {
            return Ok(Encoded {
                bytes: std::mem::take(&mut self.input),
                crc,
                method: 0,
            });
        };
        // Sync ends with a byte-aligned, non-final stored block. Only the
        // last piece sets BFINAL. No history is referenced across pieces.
        deflate.reset();
        let flush = if piece.last() {
            FlushCompress::Finish
        } else {
            FlushCompress::Sync
        };
        let mut bytes = Vec::with_capacity(deflate_bound(piece.len as u64) as usize);
        let status = deflate.compress_vec(&self.input, &mut bytes, flush)?;
        ensure!(
            deflate.total_in() == piece.len as u64
                && bytes.len() < bytes.capacity()
                && if piece.last() {
                    status == Status::StreamEnd
                } else {
                    status == Status::Ok
                },
            "DEFLATE 压缩块不完整"
        );
        // Only a complete entry can switch methods. Earlier pieces of a
        // multi-piece entry may already be on disk as a DEFLATE stream.
        if piece.offset == 0 && piece.last() && bytes.len() >= piece.len {
            bytes.clear();
            bytes.extend_from_slice(&self.input);
            return Ok(Encoded {
                bytes,
                crc,
                method: 0,
            });
        }
        Ok(Encoded {
            bytes,
            crc,
            method: 8,
        })
    }
}

pub(super) fn write(
    mut out: impl Write + Seek,
    sources: &[Source],
    format: PackFormat,
    progress: &Progress,
) -> Result<()> {
    let level = super::zip_level(format).map(Compression::new);
    let mut pieces = Vec::new();
    for file in sources {
        for offset in (0..file.size.max(1)).step_by(CHUNK as usize) {
            pieces.push(Piece {
                file,
                offset,
                len: (file.size - offset).min(CHUNK) as usize,
            });
        }
    }
    let mut records = Vec::with_capacity(sources.len());
    let mut pos = 0;
    let mut record = Record::default();
    let mut crc = Hasher::new();
    ordered(
        &pieces,
        // Each worker holds one input and at most two compressed chunks,
        // plus the single chunk the assembler is currently writing.
        workers(8),
        1,
        || Encoder {
            deflate: level.map(|c| Compress::new(c, false)),
            input: Vec::new(),
            current: None,
        },
        |encoder, piece| {
            encoder
                .encode(piece, progress)
                .with_context(|| format!("压缩 {} 失败", piece.file.name))
        },
        |piece,
         Encoded {
             bytes,
             crc: hash,
             method,
         }| {
            progress.check()?;
            if piece.offset == 0 {
                record = Record {
                    offset: pos,
                    method,
                    ..Default::default()
                };
                crc = hash;
            } else {
                crc.combine(&hash);
            }
            record.compressed += bytes.len() as u64;
            if piece.last() {
                record.crc = crc.clone().finalize();
            }
            if piece.offset == 0 {
                pos += record.header(&mut out, piece.file, false)?;
            }
            out.write_all(&bytes)?;
            pos += bytes.len() as u64;
            if piece.last() {
                if piece.offset != 0 {
                    out.seek(SeekFrom::Start(record.offset))?;
                    record.header(&mut out, piece.file, false)?;
                    out.seek(SeekFrom::Start(pos))?;
                }
                records.push(record);
            }
            Ok(())
        },
    )?;
    ensure!(records.len() == sources.len(), "ZIP 归档条目数量不一致");
    let start = pos;
    let mut large = false;
    for (record, source) in records.iter().zip(sources) {
        progress.check()?;
        pos += record.header(&mut out, source, true)?;
        large |= record.wide_sizes(source);
    }
    footer(&mut out, records.len() as u64, start, pos - start, large)?;
    out.flush()?;
    Ok(())
}

// Conservative zlib bound plus space for a byte-aligned sync marker per
// piece. CHUNK is divisible by 64, so the sum rounds up only on the tail.
// Inputs have already passed the 64 GiB catalog limit.
fn deflate_bound(size: u64) -> u64 {
    size + size.div_ceil(8) + size.div_ceil(64) + 32 * size.div_ceil(CHUNK).max(1)
}

#[derive(Clone, Copy, Default)]
struct Record {
    offset: u64,
    method: u16,
    compressed: u64,
    crc: u32,
}

// APPNOTE 4.3.7, 4.3.12, 4.3.14–16 and 4.5.3. Keep on-disk widths explicit.
macro_rules! fields {
    ($out:expr, $($value:expr),+ $(,)?) => {
        $($out.write_all(&$value.to_le_bytes())?;)+
    };
}

impl Record {
    // Reserve the local ZIP64 fields before any compressed bytes are written.
    // Rewriting the header must never change the data offset.
    fn wide_sizes(&self, source: &Source) -> bool {
        source.size >= MAX32 || (self.method == 8 && deflate_bound(source.size) >= MAX32)
    }

    fn header(&self, out: &mut impl Write, source: &Source, central: bool) -> Result<u64> {
        let wide = self.wide_sizes(source);
        let offset64 = central && self.offset >= MAX32;
        let version = if wide || self.offset >= MAX32 {
            45u16
        } else {
            20u16
        };
        let name_len = u16::try_from(source.name.len() + usize::from(source.directory))?;
        let payload = u16::from(wide) * 16 + u16::from(offset64) * 8;
        let extra_len = if payload != 0 { payload + 4 } else { 0 };
        if central {
            fields!(out, 0x02014b50u32, 0x032du16);
        } else {
            fields!(out, 0x04034b50u32);
        }
        let compressed = if wide {
            u32::MAX
        } else {
            u32::try_from(self.compressed)?
        };
        let original = if wide {
            u32::MAX
        } else {
            u32::try_from(source.size)?
        };
        // UTF-8, DOS time/date 1980-01-01, no encryption or data descriptor.
        fields!(
            out,
            version,
            0x0800u16,
            self.method,
            0u16,
            0x21u16,
            self.crc,
            compressed,
            original,
            name_len,
            extra_len
        );
        if central {
            let attributes = if source.directory {
                (0o40755u32 << 16) | 0x10
            } else {
                0o100644u32 << 16
            };
            fields!(
                out,
                0u16,
                0u16,
                0u16,
                attributes,
                (self.offset.min(MAX32) as u32)
            );
        }
        out.write_all(source.name.as_bytes())?;
        if source.directory {
            out.write_all(b"/")?;
        }
        if payload != 0 {
            fields!(out, 1u16, payload);
            if wide {
                fields!(out, source.size, self.compressed);
            }
            if offset64 {
                fields!(out, self.offset);
            }
        }
        Ok(if central { 46 } else { 30 } + u64::from(name_len) + u64::from(extra_len))
    }
}

fn footer(out: &mut impl Write, count: u64, start: u64, size: u64, large: bool) -> Result<()> {
    if large || count >= u16::MAX as u64 || start >= MAX32 || size >= MAX32 {
        fields!(
            out,
            0x06064b50u32,
            44u64,
            0x032du16,
            45u16,
            0u32,
            0u32,
            count,
            count,
            size,
            start
        );
        fields!(out, 0x07064b50u32, 0u32, (start + size), 1u32);
    }
    let count = count.min(u16::MAX as u64) as u16;
    fields!(
        out,
        0x06054b50u32,
        0u32,
        count,
        count,
        (size.min(MAX32) as u32),
        (start.min(MAX32) as u32),
        0u16
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{self, Cursor};

    #[test]
    fn final_flush_error_reaches_caller() {
        #[derive(Default)]
        struct Broken(Cursor<Vec<u8>>);
        impl Seek for Broken {
            fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
                self.0.seek(to)
            }
        }
        impl Write for Broken {
            fn write(&mut self, data: &[u8]) -> io::Result<usize> {
                self.0.write(data)
            }
            fn flush(&mut self) -> io::Result<()> {
                Err(io::Error::other("flush failed"))
            }
        }
        let error = write(
            Broken::default(),
            &[],
            PackFormat::Zip,
            &Progress::default(),
        )
        .unwrap_err();
        assert_eq!(error.to_string(), "flush failed");
    }

    #[test]
    fn zip64_offsets_and_lengths_are_independent() {
        let mut file = Source {
            path: Default::default(),
            name: "a".into(),
            directory: false,
            size: 17,
        };
        let mut record = Record {
            offset: MAX32,
            compressed: 17,
            ..Record::default()
        };
        let mut central = Vec::new();
        record.header(&mut central, &file, true).unwrap();
        assert_eq!(&central[42..46], &u32::MAX.to_le_bytes());
        assert_eq!(&central[47..51], &[1, 0, 8, 0]);
        assert_eq!(&central[51..], &MAX32.to_le_bytes());
        file.size = MAX32 - 1;
        assert!(!record.wide_sizes(&file));
        record.method = 8;
        assert!(record.wide_sizes(&file));
        let mut local = Vec::new();
        record.header(&mut local, &file, false).unwrap();
        record.compressed = MAX32 + 9;
        let mut patched = Vec::new();
        record.header(&mut patched, &file, false).unwrap();
        assert_eq!(local.len(), patched.len());
        assert_eq!(&patched[18..26], &[255; 8]);
        assert_eq!(&patched[31..35], &[1, 0, 16, 0]);
        assert_eq!(&patched[35..43], &file.size.to_le_bytes());
        assert_eq!(&patched[43..], &record.compressed.to_le_bytes());
    }

    #[test]
    fn zip64_entry_count_preserves_all_names() {
        let mut out = Cursor::new(Vec::new());
        let entries = (0..=u16::MAX)
            .map(|i| Source {
                path: Default::default(),
                name: i.to_string(),
                size: 0,
                directory: true,
            })
            .collect::<Vec<_>>();
        write(&mut out, &entries, PackFormat::Zip, &Progress::default()).unwrap();
        let archive = zip::ZipArchive::new(out).unwrap();
        assert_eq!(archive.len(), 65_536);
        assert_eq!(
            archive.by_index_data(65_535).unwrap().name().unwrap(),
            "65535/"
        );
    }
}
