//! Data-only readers. A software package is never installed and scripts are never run.
use super::{Job, ordinary_mode};
use crate::{MAX_BYTES, Progress};
use anyhow::{Context, Result, bail, ensure};
use std::io::{self, Read, Seek, SeekFrom};

struct Member<'a> {
    inner: io::Take<&'a mut dyn Read>,
    sum: Option<u32>,
    progress: Progress,
}
impl Read for Member<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.progress.check()?;
        let n = self.inner.read(buf)?;
        if let Some(sum) = self.sum.as_mut() {
            *sum = buf[..n]
                .iter()
                .fold(*sum, |total, &b| total.wrapping_add(b as u32));
        }
        Ok(n)
    }
}

fn padding(input: &mut dyn Read, size: u64, alignment: u64) -> Result<()> {
    let n = ((alignment - size % alignment) % alignment) as usize;
    input.read_exact(&mut [0; 8][..n])?;
    Ok(())
}

fn hex(bytes: &[u8]) -> Result<u32> {
    ensure!(bytes.iter().all(u8::is_ascii_hexdigit), "CPIO 头字段无效");
    Ok(u32::from_str_radix(std::str::from_utf8(bytes)?, 16)?)
}

fn read_be(bytes: &[u8]) -> Result<u64> {
    Ok(u32::from_be_bytes(bytes.try_into()?) as u64)
}

impl Job<'_> {
    fn member(
        &mut self,
        src: &mut dyn Read,
        name: &str,
        dir: bool,
        len: u64,
        crc: Option<u32>,
    ) -> Result<()> {
        ensure!(!dir || len == 0, "目录不能包含文件数据");
        let mut member = Member {
            inner: src.take(len),
            progress: self.progress.clone(),
            sum: crc.map(|_| 0),
        };
        self.visit(name, dir, Some(len), &mut member)?;
        if self.list {
            while member.read(&mut self.buffer)? != 0 {}
        }
        ensure!(member.inner.limit() == 0, "条目数据被截断");
        ensure!(member.sum == crc, "CPIO 条目校验和错误");
        Ok(())
    }

    pub(super) fn cpio(&mut self, mut source: impl Read) -> Result<()> {
        // SVR4 newc and crc share a fixed ASCII header. Each name includes one final NUL.
        let mut h = [0; 110];
        let mut overhead = 0u64;
        loop {
            self.progress.check()?;
            source.read_exact(&mut h).context("CPIO 缺少结束标记")?;
            ensure!(
                matches!(&h[..6], b"070701" | b"070702"),
                "仅支持 newc 和 crc 格式的 CPIO"
            );
            let mode = hex(&h[14..22])?;
            let nlink = hex(&h[38..46])?;
            let len = hex(&h[54..62])? as u64;
            let n = hex(&h[94..102])? as usize;
            let crc = hex(&h[102..110])?;
            ensure!((2..=16385).contains(&n), "CPIO 文件名长度无效");
            overhead += 110 + n as u64;
            ensure!(overhead <= 128 << 20, "CPIO 目录数据过大");
            let mut raw = vec![0; n];
            source.read_exact(&mut raw)?;
            ensure!(raw.pop() == Some(0), "CPIO 文件名缺少结束符");
            let name = std::str::from_utf8(&raw)?;
            padding(&mut source, 110 + n as u64, 4)?;
            if name == "TRAILER!!!" {
                ensure!(len == 0, "CPIO 结束标记无效");
                break;
            }
            ordinary_mode(mode)?;
            let dir = mode & 0o170000 == 0o040000;
            ensure!(dir || nlink <= 1, "不支持 CPIO 硬链接");
            self.member(
                &mut source,
                name,
                dir,
                len,
                (&h[..6] == b"070702").then_some(crc),
            )?;
            padding(&mut source, len, 4)?;
        }
        // Consume the codec trailer and surface a truncated or damaged outer stream.
        let mut tail = 0;
        loop {
            self.progress.check()?;
            let n = source.read(&mut self.buffer)?;
            if n == 0 {
                break;
            }
            tail += n;
            ensure!(
                tail <= 1 << 20 && self.buffer[..n].iter().all(|&v| v == 0),
                "CPIO 尾部存在多余数据"
            );
        }
        Ok(())
    }

    pub(super) fn rpm(&mut self, mut source: impl Read + Seek + 'static) -> Result<()> {
        let end = source.seek(SeekFrom::End(0))?;
        source.seek(SeekFrom::Start(96))?;
        for signature in [true, false] {
            self.progress.check()?;
            let mut h = [0; 16];
            source.read_exact(&mut h)?;
            ensure!(h[..4] == [0x8e, 0xad, 0xe8, 1], "RPM 头无效");
            let n = read_be(&h[8..12])? * 16 + read_be(&h[12..16])?;
            ensure!(
                n <= 128 << 20 && source.stream_position()? + n < end,
                "RPM 数据区越界"
            );
            source.seek(SeekFrom::Current(n as i64))?;
            if signature {
                padding(&mut source, n, 8)?;
            }
        }
        let mut magic = [0; 6];
        source.read_exact(&mut magic)?;
        source.seek(SeekFrom::Current(-6))?;
        let payload: Box<dyn Read> = if magic.starts_with(b"\x1f\x8b") {
            Box::new(flate2::read::MultiGzDecoder::new(source))
        } else if magic.starts_with(b"\x28\xb5\x2f\xfd") {
            let mut decoder = zstd::stream::read::Decoder::new(source)?;
            decoder.window_log_max(28)?;
            Box::new(decoder)
        } else if magic.starts_with(b"BZh") {
            Box::new(bzip2::read::MultiBzDecoder::new(source))
        } else if magic.starts_with(b"\xfd7zXZ\0") {
            Box::new(lzma_rust2::XzReader::new_mem_limit(
                source,
                true,
                256 * 1024,
            ))
        } else if magic.starts_with(b"07070") {
            Box::new(source)
        } else {
            bail!("RPM 载荷编码不支持")
        };
        self.cpio(io::BufReader::with_capacity(crate::BLOCK, payload))
    }

    pub(super) fn deb(&mut self, mut source: impl Read) -> Result<()> {
        let mut signature = [0; 8];
        source.read_exact(&mut signature)?;
        ensure!(&signature == b"!<arch>\n", "DEB 头无效");
        let mut count = 0;
        let (mut control, mut data) = (false, false);
        loop {
            self.progress.check()?;
            let mut h = [0; 60];
            if source.read(&mut h[..1])? == 0 {
                break;
            }
            source.read_exact(&mut h[1..])?;
            ensure!(&h[58..] == b"\x60\n", "DEB 成员头无效");
            let name = std::str::from_utf8(&h[..16])?
                .trim_end()
                .trim_end_matches('/');
            ensure!(
                !name.contains(['/', '\\']) && !name.is_empty(),
                "DEB 成员名称无效"
            );
            let len = std::str::from_utf8(&h[48..58])?.trim().parse::<u64>()?;
            ensure!(len <= MAX_BYTES, "DEB 成员过大");
            if count == 0 {
                ensure!(
                    name == "debian-binary" && len == 4,
                    "不支持的 Debian 软件包"
                );
                let mut version = [0; 4];
                source.read_exact(&mut version)?;
                ensure!(&version == b"2.0\n", "DEB 版本不支持");
                self.visit(name, false, Some(len), &mut version.as_slice())?;
            } else {
                self.member(&mut source, name, false, len, None)?;
                control |= name == "control.tar" || name.starts_with("control.tar.");
                data |= name == "data.tar" || name.starts_with("data.tar.");
            }
            padding(&mut source, len, 2)?;
            count += 1;
        }
        ensure!(control && data, "DEB 缺少控制信息或数据包");
        Ok(())
    }

    pub(super) fn lha(&mut self, source: impl Read) -> Result<()> {
        // Pull raw components before a library can discard '..' or a leading separator.
        let mut reader = delharc::LhaDecodeReader::new(source)
            .map_err(|e| anyhow::anyhow!("LHA 解析失败 {e}"))?;
        loop {
            self.progress.check()?;
            let h = reader.header();
            let mut file = &h.filename[..];
            let mut path = &[][..];
            for ext in h.iter_extra() {
                match ext {
                    [1, bytes @ ..] => file = bytes,
                    [2, bytes @ ..] => path = bytes,
                    [0x50, lo, hi, ..] => ordinary_mode(u16::from_le_bytes([*lo, *hi]) as u32)?,
                    _ => (),
                }
            }
            let mut raw = path.to_vec();
            if !raw.is_empty() && !raw.ends_with(&[0xff]) {
                raw.push(b'/');
            }
            raw.extend_from_slice(file);
            for b in &mut raw {
                if *b == 0xff {
                    *b = b'/';
                }
            }
            let name = std::str::from_utf8(&raw)
                .map(std::borrow::Cow::Borrowed)
                .ok()
                .or_else(|| {
                    encoding_rs::SHIFT_JIS.decode_without_bom_handling_and_without_replacement(&raw)
                })
                .context("LHA 文件名编码无效")?;
            let dir = h.is_directory();
            let size = h.original_size;
            ensure!(
                !dir || (size == 0 && h.compressed_size == 0),
                "LHA 目录含有数据"
            );
            ensure!(dir || reader.is_decoder_supported(), "LHA 压缩方式不支持");
            self.visit(&name, dir, Some(size), &mut reader)?;
            if !self.list && !dir {
                reader.crc_check()?;
            }
            if !reader
                .next_file()
                .map_err(|e| anyhow::anyhow!("LHA 下一个条目无效 {e}"))?
            {
                break;
            }
        }
        Ok(())
    }
}
