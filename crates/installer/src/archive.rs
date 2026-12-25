//! Self-extracting gzipped bundle reader (`CRUSTPKG` overlay format).
//!
//! Layout appended to the end of `CrustSetup.exe`:
//! - Gzip stream containing repeated entries:
//!   - `path_len: u32` (LE; `0` = end of archive)
//!   - `rel_path: [u8; path_len]` (UTF-8, forward-slash separated)
//!   - `file_len: u64` (LE)
//!   - `contents: [u8; file_len]`
//! - Fixed 32-byte trailer at EOF:
//!   - `magic: [u8; 8]` = `b"CRUSTPKG"`
//!   - `payload_offset: u64` (LE)
//!   - `payload_len: u64` (LE)
//!   - `total_uncompressed: u64` (LE)

use flate2::read::GzDecoder;
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};

pub const MAGIC: &[u8; 8] = b"CRUSTPKG";
pub const TRAILER_LEN: u64 = 32;
/// Hard safety caps to defeat malformed archive / gzip-bomb payloads.
const MAX_ENTRIES: usize = 16_384;
const MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 2 * 1024 * 1024 * 1024;

fn is_windows_reserved_name(component: &str) -> bool {
    let stem = component.split('.').next().unwrap_or(component);
    matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trailer {
    pub payload_offset: u64,
    pub payload_len: u64,
    pub total_uncompressed: u64,
}

impl Trailer {
    pub fn read_from(file: &mut File) -> io::Result<Option<Self>> {
        let len = file.metadata()?.len();
        if len < TRAILER_LEN {
            return Ok(None);
        }
        file.seek(SeekFrom::End(-(TRAILER_LEN as i64)))?;
        let mut buf = [0u8; TRAILER_LEN as usize];
        file.read_exact(&mut buf)?;
        if &buf[0..8] != MAGIC {
            return Ok(None);
        }
        let payload_offset = u64::from_le_bytes(buf[8..16].try_into().unwrap());
        let payload_len = u64::from_le_bytes(buf[16..24].try_into().unwrap());
        let total_uncompressed = u64::from_le_bytes(buf[24..32].try_into().unwrap());
        let end = payload_offset
            .checked_add(payload_len)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid payload range"))?;
        if end > len - TRAILER_LEN {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "corrupted installer payload bounds",
            ));
        }
        Ok(Some(Self {
            payload_offset,
            payload_len,
            total_uncompressed,
        }))
    }
}

/// Validates that an archive entry path is relative, Windows-safe, and cannot escape `dest`.
pub fn safe_relative_path(rel: &str) -> io::Result<PathBuf> {
    if rel.is_empty()
        || rel.contains('\\')
        || rel.starts_with('/')
        || rel.contains(':')
        || rel.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid archive path: {rel:?}"),
        ));
    }
    let mut out = PathBuf::new();
    for comp in Path::new(rel).components() {
        match comp {
            Component::Normal(part) => {
                let s = part.to_string_lossy();
                if s.ends_with('.') || s.ends_with(' ') || is_windows_reserved_name(&s) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("unsafe Windows filename component in {rel:?}"),
                    ));
                }
                out.push(part);
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("unsafe archive path component in {rel:?}"),
                ));
            }
        }
    }
    if out.as_os_str().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "empty archive path",
        ));
    }
    Ok(out)
}

fn reject_symlink(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("refusing to write through symlink: {}", path.display()),
        )),
        _ => Ok(()),
    }
}

/// Extracts all entries from the `CRUSTPKG` overlay in `exe_path` into `dest`.
/// Calls `on_progress(written_bytes, total_bytes, current_file)` as extraction proceeds.
pub fn extract_from_exe<F>(exe_path: &Path, dest: &Path, mut on_progress: F) -> io::Result<u64>
where
    F: FnMut(u64, u64, &str),
{
    let mut file = File::open(exe_path)?;
    let trailer = Trailer::read_from(&mut file)?.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "This CrustSetup.exe does not contain an installation payload.",
        )
    })?;
    if trailer.total_uncompressed > MAX_TOTAL_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "installer payload exceeds maximum permitted size",
        ));
    }
    file.seek(SeekFrom::Start(trailer.payload_offset))?;
    let limited = file.take(trailer.payload_len);
    let mut decoder = GzDecoder::new(BufReader::with_capacity(64 * 1024, limited));

    fs::create_dir_all(dest)?;
    reject_symlink(dest)?;
    let mut written_total: u64 = 0;
    let mut entry_count: usize = 0;
    let mut copy_buf = vec![0u8; 64 * 1024];

    loop {
        let mut len_buf = [0u8; 4];
        decoder.read_exact(&mut len_buf)?;
        let path_len = u32::from_le_bytes(len_buf) as usize;
        if path_len == 0 {
            break;
        }
        entry_count += 1;
        if entry_count > MAX_ENTRIES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "archive exceeds maximum file count",
            ));
        }
        if path_len > 4096 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "archive path too long",
            ));
        }
        let mut path_bytes = vec![0u8; path_len];
        decoder.read_exact(&mut path_bytes)?;
        let rel_str = String::from_utf8(path_bytes)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "non-UTF-8 archive path"))?;
        let rel_path = safe_relative_path(&rel_str)?;

        let mut size_buf = [0u8; 8];
        decoder.read_exact(&mut size_buf)?;
        let mut remaining = u64::from_le_bytes(size_buf);
        if remaining > MAX_FILE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("archive entry {rel_str:?} exceeds maximum file size"),
            ));
        }

        let target = dest.join(&rel_path);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
            reject_symlink(parent)?;
        }
        reject_symlink(&target)?;
        let mut out = BufWriter::with_capacity(64 * 1024, File::create(&target)?);
        while remaining > 0 {
            let want = (remaining as usize).min(copy_buf.len());
            let n = decoder.read(&mut copy_buf[..want])?;
            if n == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    format!("unexpected EOF while extracting {rel_str}"),
                ));
            }
            written_total = written_total
                .checked_add(n as u64)
                .filter(|&t| t <= MAX_TOTAL_BYTES)
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        "archive exceeded maximum total extracted size",
                    )
                })?;
            out.write_all(&copy_buf[..n])?;
            remaining -= n as u64;
            on_progress(written_total, trailer.total_uncompressed, &rel_str);
        }
        out.flush()?;
    }

    Ok(written_total)
}

/// Copies only the executable stub (`0..payload_offset`) to `dest_setup`, so the
/// installed uninstaller stays tiny (~250 KB) instead of duplicating the compressed payload.
pub fn copy_uninstaller_stub(exe_path: &Path, dest_setup: &Path) -> io::Result<()> {
    let mut src = File::open(exe_path)?;
    let stub_len = match Trailer::read_from(&mut src)? {
        Some(trailer) => trailer.payload_offset,
        None => src.metadata()?.len(),
    };
    src.seek(SeekFrom::Start(0))?;
    if let Some(parent) = dest_setup.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut dst = File::create(dest_setup)?;
    io::copy(&mut src.take(stub_len), &mut dst)?;
    dst.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::GzEncoder;

    #[test]
    fn rejects_unsafe_paths() {
        assert!(safe_relative_path("../evil.dll").is_err());
        assert!(safe_relative_path("/abs.dll").is_err());
        assert!(safe_relative_path("a\\b.dll").is_err());
        assert!(safe_relative_path("").is_err());
        assert!(safe_relative_path("crust.exe:ads").is_err());
        assert!(safe_relative_path("C:/Windows/win.ini").is_err());
        assert!(safe_relative_path("dir/CON.txt").is_err());
        assert!(safe_relative_path("dir/NUL").is_err());
        assert!(safe_relative_path("dir/file. ").is_err());
        assert!(safe_relative_path("dir/file.").is_err());
        assert!(safe_relative_path("a\0b").is_err());
        assert_eq!(
            safe_relative_path("locales/en-US.pak").unwrap(),
            PathBuf::from("locales").join("en-US.pak")
        );
    }

    #[test]
    fn round_trips_payload_and_uninstaller_stub() {
        let dir = std::env::temp_dir().join(format!("crust-inst-arch-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let fake_exe = dir.join("CrustSetup.exe");
        let stub_bytes = b"MZ-FAKE-STUB-HEADER";
        let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
        for (name, data) in [
            ("crust.exe", b"hello-crust".as_slice()),
            ("locales/en-US.pak", b"pack-data".as_slice()),
        ] {
            gz.write_all(&(name.len() as u32).to_le_bytes()).unwrap();
            gz.write_all(name.as_bytes()).unwrap();
            gz.write_all(&(data.len() as u64).to_le_bytes()).unwrap();
            gz.write_all(data).unwrap();
        }
        gz.write_all(&0u32.to_le_bytes()).unwrap();
        let compressed = gz.finish().unwrap();

        let mut blob = Vec::new();
        blob.extend_from_slice(stub_bytes);
        let offset = blob.len() as u64;
        blob.extend_from_slice(&compressed);
        blob.extend_from_slice(MAGIC);
        blob.extend_from_slice(&offset.to_le_bytes());
        blob.extend_from_slice(&(compressed.len() as u64).to_le_bytes());
        blob.extend_from_slice(&20u64.to_le_bytes());
        fs::write(&fake_exe, &blob).unwrap();

        let out_dir = dir.join("out");
        let mut updates = 0usize;
        let extracted = extract_from_exe(&fake_exe, &out_dir, |_, _, _| updates += 1).unwrap();
        assert_eq!(extracted, 20);
        assert!(updates >= 2);
        assert_eq!(fs::read(out_dir.join("crust.exe")).unwrap(), b"hello-crust");
        assert_eq!(
            fs::read(out_dir.join("locales").join("en-US.pak")).unwrap(),
            b"pack-data"
        );

        let uninstaller = dir.join("setup.exe");
        copy_uninstaller_stub(&fake_exe, &uninstaller).unwrap();
        assert_eq!(fs::read(&uninstaller).unwrap(), stub_bytes);

        let _ = fs::remove_dir_all(&dir);
    }
}
