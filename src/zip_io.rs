//! Keep prefetched bytes when zip seeks from a local header to its payload or
//! the next entry. Each reader owns the underlying cursor and starts at zero.
use std::io::{self, BufReader, Read, Seek, SeekFrom};

pub(crate) struct ZipReader<R> {
    inner: BufReader<R>,
    pos: u64,
}

impl<R: Read> ZipReader<R> {
    pub(crate) fn new(reader: R) -> Self {
        Self {
            inner: BufReader::with_capacity(64 << 10, reader),
            pos: 0,
        }
    }

    pub(crate) fn get_ref(&self) -> &R {
        self.inner.get_ref()
    }
}

impl<R: Read> Read for ZipReader<R> {
    fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(data)?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl<R: Read + Seek> Seek for ZipReader<R> {
    fn stream_position(&mut self) -> io::Result<u64> {
        Ok(self.pos)
    }

    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let target = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::Current(n) => self.pos.checked_add_signed(n),
            SeekFrom::End(_) => None,
        };
        if let Some(target) = target
            && let Ok(delta) = i64::try_from(i128::from(target) - i128::from(self.pos))
        {
            self.inner.seek_relative(delta)?;
            self.pos = target;
        } else {
            self.pos = self.inner.seek(to)?;
        }
        Ok(self.pos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn seeking_in_either_direction_reuses_prefetch() {
        let mut reader = ZipReader::new(Cursor::new((0..=255u8).collect::<Vec<_>>()));
        let mut buf = [0; 4];
        reader.read_exact(&mut buf).unwrap();
        for i in [80, 5, 200, 0] {
            reader.seek(SeekFrom::Start(i)).unwrap();
            assert_eq!(reader.get_ref().position(), 256);
            reader.read_exact(&mut buf).unwrap();
            assert_eq!(buf[0], i as u8);
            assert_eq!(reader.stream_position().unwrap(), i + 4);
        }
        assert_eq!(reader.seek(SeekFrom::End(-1)).unwrap(), 255);
        assert_eq!(reader.seek(SeekFrom::Current(-10)).unwrap(), 245);
        assert!(reader.seek(SeekFrom::Current(-246)).is_err());
        assert_eq!(reader.stream_position().unwrap(), 245);
    }
}
