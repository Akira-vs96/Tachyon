use std::fs::File;
use std::io;
use std::sync::Arc;

#[derive(Clone)]
pub struct PositionedFile {
    file: Arc<File>,
}

impl PositionedFile {
    pub fn new(file: File) -> Self {
        Self {
            file: Arc::new(file),
        }
    }

    pub fn set_len(&self, size: u64) -> io::Result<()> {
        self.file.set_len(size)
    }

    pub fn sync_all(&self) -> io::Result<()> {
        self.file.sync_all()
    }

    #[cfg(unix)]
    pub fn write_all_at(&self, mut buf: &[u8], mut offset: u64) -> io::Result<()> {
        use std::os::unix::fs::FileExt;
        while !buf.is_empty() {
            let written = self.file.write_at(buf, offset)?;
            if written == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "failed to write bytes at offset",
                ));
            }
            buf = &buf[written..];
            offset += written as u64;
        }
        Ok(())
    }

    #[cfg(windows)]
    pub fn write_all_at(&self, mut buf: &[u8], mut offset: u64) -> io::Result<()> {
        use std::os::windows::fs::FileExt;
        while !buf.is_empty() {
            let written = self.file.seek_write(buf, offset)?;
            if written == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "failed to write bytes at offset",
                ));
            }
            buf = &buf[written..];
            offset += written as u64;
        }
        Ok(())
    }
}
