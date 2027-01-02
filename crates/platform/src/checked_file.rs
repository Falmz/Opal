//! Read a regular file through one handle without allowing concurrent writes.
use std::fs::File;
use std::io::Read;
use std::os::windows::{
    fs::{MetadataExt, OpenOptionsExt},
    io::AsRawHandle,
};
use std::path::Path;
use windows::{
    core::{Owned, Result},
    Win32::{Foundation::HANDLE, Security::Cryptography::*, Storage::FileSystem::*},
};

pub fn digest(mut input: impl Read) -> Result<String> {
    let mut handle = BCRYPT_HASH_HANDLE::default();
    unsafe { BCryptCreateHash(BCRYPT_SHA256_ALG_HANDLE, &mut handle, None, None, 0).ok()? };
    let hash = unsafe { Owned::new(handle) };
    let mut buf = [0; 64 * 1024];
    loop {
        let n = match input.read(&mut buf) {
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if n == 0 {
            break;
        }
        unsafe { BCryptHashData(*hash, &buf[..n], 0).ok()? };
    }
    let mut sum = [0; 32];
    unsafe { BCryptFinishHash(*hash, &mut sum, 0).ok()? };
    Ok(sum.iter().map(|b| format!("{b:02x}")).collect())
}

pub fn open(path: &Path, allow_rename: bool) -> Option<File> {
    let sharing = if allow_rename { FILE_SHARE_READ | FILE_SHARE_DELETE } else { FILE_SHARE_READ };
    let flags = FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_SEQUENTIAL_SCAN;
    let file = File::options().read(true).share_mode(sharing.0).custom_flags(flags.0).open(path).ok()?;
    let meta = file.metadata().ok()?;
    (meta.is_file() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0).then_some(file)
}

pub fn identity(file: &File) -> Option<(u32, u32, u32)> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info).ok()? };
    Some((info.dwVolumeSerialNumber, info.nFileIndexHigh, info.nFileIndexLow))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{self, ErrorKind};

    #[test]
    fn streaming_matches_one_shot_across_short_reads_and_interruptions() {
        struct Chunks<'a>(&'a [u8], bool);
        impl Read for Chunks<'_> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                assert!(buf.len() <= 64 * 1024);
                self.1 = !self.1;
                if self.1 {
                    return Err(ErrorKind::Interrupted.into());
                }
                let n = buf.len().min(4093);
                self.0.read(&mut buf[..n])
            }
        }
        let bytes: Vec<_> = (0..256 * 1024 + 17).map(|i| (i % 251) as u8).collect();
        assert_eq!(digest(Chunks(&bytes, false)).unwrap(), crate::util::sha256(&bytes));
    }

    #[test]
    fn a_partial_read_error_never_returns_a_digest() {
        struct Broken;
        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(ErrorKind::UnexpectedEof.into())
            }
        }
        assert!(digest(b"prefix".as_slice().chain(Broken)).is_err());
    }
}
