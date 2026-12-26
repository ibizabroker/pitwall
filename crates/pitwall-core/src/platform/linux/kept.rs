use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;
use std::path::Path;

pub(super) struct KeptFile {
    file: File,
    buf: Vec<u8>,
}

impl KeptFile {
    pub(super) fn open(path: &Path) -> io::Result<Self> {
        Ok(Self {
            file: File::open(path)?,
            buf: Vec::new(),
        })
    }

    pub(super) fn open_readable(path: &Path) -> Option<Self> {
        let mut file = Self::open(path).ok()?;
        file.read().ok()?;
        Some(file)
    }

    pub(super) fn read(&mut self) -> io::Result<&str> {
        let mut filled = 0;
        loop {
            if filled == self.buf.len() {
                self.buf.resize((filled * 2).max(4096), 0);
            }
            match self.file.read_at(&mut self.buf[filled..], filled as u64) {
                Ok(0) => break,
                Ok(n) => filled += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        std::str::from_utf8(&self.buf[..filled])
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }

    pub(super) fn read_number<T: std::str::FromStr>(&mut self) -> Option<T> {
        self.read().ok()?.trim().parse().ok()
    }
}
