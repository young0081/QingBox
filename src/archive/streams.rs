use super::Job;
use crate::{MAX_BYTES, Progress};
use anyhow::{Context, Result, bail, ensure};
use std::{
    io::{self, BufRead, BufReader, Read},
    path::Path,
};

struct Bounded<'a> {
    inner: Box<dyn Read>,
    progress: &'a Progress,
    remaining: u64,
}

impl Read for Bounded<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.progress.check()?;
        let n = self.inner.read(buf)?;
        self.remaining = self
            .remaining
            .checked_sub(n as u64)
            .ok_or_else(|| io::Error::other("TAR 数据流过大"))?;
        Ok(n)
    }
}

impl Job<'_> {
    pub(super) fn stream(
        &mut self,
        path: &Path,
        magic: &[u8],
        source: impl Read + 'static,
    ) -> Result<&'static str> {
        let file = path
            .file_name()
            .and_then(|v| v.to_str())
            .context("无效文件名")?
            .to_ascii_lowercase();
        let (reader, single, compound): (Box<dyn Read>, _, _) = if magic.starts_with(b"\x1F\x8B") {
            (
                Box::new(flate2::bufread::MultiGzDecoder::new(
                    BufReader::with_capacity(256 << 10, source),
                )),
                "GZ",
                "TAR.GZ",
            )
        } else if magic.starts_with(b"\x28\xB5\x2F\xFD") {
            let mut decoder = zstd::stream::read::Decoder::new(source)?;
            decoder.window_log_max(28)?;
            (Box::new(decoder), "ZST", "TAR.ZST")
        } else if magic.starts_with(b"BZh") {
            (
                Box::new(bzip2::read::MultiBzDecoder::new(source)),
                "BZ2",
                "TAR.BZ2",
            )
        } else if magic.starts_with(b"\xFD7zXZ\x00") {
            (
                Box::new(lzma_rust2::XzReader::new_mem_limit(
                    source,
                    true,
                    256 * 1024,
                )),
                "XZ",
                "TAR.XZ",
            )
        } else if magic.get(257..262) == Some(b"ustar")
            || (magic.len() == 512 && file.ends_with(".tar"))
        {
            (Box::new(source), "TAR", "TAR")
        } else {
            bail!(
                "无法识别格式，请检查文件是否完整。\n可打开 ZIP、7Z、RAR、CAB、TAR、GZ、BZ2、XZ、ZST、ISO、WIM、LZH、CPIO、DEB 和 RPM。"
            )
        };

        // 额外 1 GiB 留给 TAR 头部、填充及尾块。条目本身仍受 64 GiB 的独立限制。
        let mut data = BufReader::with_capacity(
            if single == "TAR" {
                512 << 10
            } else {
                256 << 10
            },
            Bounded {
                inner: reader,
                progress: self.progress,
                remaining: MAX_BYTES + (1 << 30),
            },
        );
        if matches!(data.fill_buf()?.get(..6), Some(b"070701" | b"070702"))
            && file.contains(".cpio.")
        {
            self.cpio(data)?;
            return Ok("CPIO");
        }
        let is_tar = single == "TAR"
            || [
                ".tar.gz",
                ".tgz",
                ".tar.bz2",
                ".tbz2",
                ".tbz",
                ".tar.xz",
                ".txz",
                ".tar.zst",
                ".tzst",
                ".tar.zstd",
            ]
            .iter()
            .any(|ext| file.ends_with(ext))
            || data.fill_buf()?.get(257..262) == Some(b"ustar");
        if !is_tar {
            let name = path
                .file_stem()
                .and_then(|v| v.to_str())
                .context("无效文件名")?;
            self.visit(name, false, None, &mut data)?;
            return Ok(single);
        }
        let mut tar = tar::Archive::new(data);
        for raw in tar.entries()? {
            let mut item = raw.context("无法解析 TAR 头部")?;
            let kind = item.header().entry_type();
            ensure!(kind.is_dir() || kind.is_file(), "TAR 含有链接或特殊文件");
            let name =
                String::from_utf8(item.path_bytes().into_owned()).context("TAR 名称不是 UTF-8")?;
            self.visit(&name, kind.is_dir(), Some(item.size()), &mut item)?;
        }
        // 继续读取外层压缩流至结束，验证尾部，避免遗漏截断或校验错误。
        let mut trailing = tar.into_inner();
        loop {
            let n = trailing.read(&mut self.buffer)?;
            if n == 0 {
                break;
            }
            ensure!(
                self.buffer[..n].iter().all(|b| *b == 0),
                "TAR 尾部存在附加数据"
            );
        }
        Ok(compound)
    }
}
