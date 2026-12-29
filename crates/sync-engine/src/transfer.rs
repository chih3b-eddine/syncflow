//! Resumable copies: data goes to a `.part` file, is verified, then renamed into place.
//! A sidecar file records how many bytes are safely on disk.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::control::CancellationToken;
use crate::error::{Error, Result};
use crate::hash::hash_bytes;
use crate::util;

/// Bytes copied at a time.
pub const DEFAULT_CHUNK_SIZE: usize = 1024 * 1024;

/// Staging and destination are on different filesystems, so rename cannot work.
const EXDEV: i32 = 18;

/// JSON sidecar written next to a staging `.part` file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct TransferSidecar {
    pub(crate) relative_path: String,
    pub(crate) source_size: u64,
    pub(crate) source_hash: String,
    pub(crate) bytes_written: u64,
    pub(crate) updated_at: String,
}

/// The `(.part, sidecar)` paths for a file, named by a hash of its path to avoid clashes.
pub fn staging_paths(staging_dir: &Path, relative_path: &str) -> (PathBuf, PathBuf) {
    let hash = hash_bytes(relative_path.as_bytes());
    let key = &hash[..16];
    let name = relative_path.rsplit('/').next().unwrap_or("file");
    let name = if name.is_empty() { "file" } else { name };
    let part = staging_dir.join(format!("{key}-{name}.part"));
    let mut sidecar_os = part.clone().into_os_string();
    sidecar_os.push(".json");
    (part, PathBuf::from(sidecar_os))
}

/// Bytes copied between two durable progress records.
pub(crate) const CHECKPOINT_BYTES: u64 = 32 * 1024 * 1024;

pub(crate) fn write_sidecar(
    sidecar_path: &Path,
    relative_path: &str,
    expected_size: u64,
    expected_hash: &str,
    bytes_written: u64,
) -> Result<()> {
    let sidecar = TransferSidecar {
        relative_path: relative_path.to_string(),
        source_size: expected_size,
        source_hash: expected_hash.to_string(),
        bytes_written,
        updated_at: util::utc_now_iso(),
    };
    util::write_json_atomic(sidecar_path, &sidecar)
}

/// Offset to resume from, or 0 if the partial file cannot be trusted
/// (missing, corrupt sidecar, or the source content changed since).
pub(crate) fn resume_offset(
    part_path: &Path,
    sidecar_path: &Path,
    relative_path: &str,
    expected_size: u64,
    expected_hash: &str,
) -> u64 {
    if !part_path.is_file() || !sidecar_path.is_file() {
        return 0;
    }
    let text = match fs::read_to_string(sidecar_path) {
        Ok(text) => text,
        Err(_) => return 0,
    };
    let sidecar: TransferSidecar = match serde_json::from_str(&text) {
        Ok(sidecar) => sidecar,
        Err(_) => return 0,
    };
    if sidecar.relative_path != relative_path
        || sidecar.source_size != expected_size
        || sidecar.source_hash != expected_hash
    {
        return 0;
    }
    let part_len = match fs::metadata(part_path) {
        Ok(metadata) => metadata.len(),
        Err(_) => return 0,
    };
    if part_len > expected_size {
        return 0;
    }
    // A crash can leave extra bytes that were never recorded, so do not trust them.
    part_len.min(sidecar.bytes_written)
}

/// Copy `source_path` to the `.part` file and verify it. Returns the offset resumed from.
/// On a wrong hash the partial copy is deleted.
/// If cancelled, or if `on_bytes` fails, the partial copy can be resumed.
#[allow(clippy::too_many_arguments)]
pub fn copy_resumable(
    source_path: &Path,
    part_path: &Path,
    sidecar_path: &Path,
    relative_path: &str,
    expected_size: u64,
    expected_hash: &str,
    chunk_size: usize,
    cancel: &CancellationToken,
    on_bytes: &mut dyn FnMut(u64) -> Result<()>,
) -> Result<u64> {
    if chunk_size == 0 {
        return Err(Error::InvalidInput(
            "chunk_size must be greater than zero".to_string(),
        ));
    }
    if let Some(parent) = part_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut offset = resume_offset(
        part_path,
        sidecar_path,
        relative_path,
        expected_size,
        expected_hash,
    );
    let resumed_from = offset;
    // Drop any torn tail beyond the sidecar's durable offset (see
    // `resume_offset`) so appends continue from checkpointed bytes.
    if offset > 0 {
        if let Ok(metadata) = fs::metadata(part_path) {
            if metadata.len() > offset {
                OpenOptions::new()
                    .write(true)
                    .open(part_path)?
                    .set_len(offset)?;
            }
        }
    }
    write_sidecar(
        sidecar_path,
        relative_path,
        expected_size,
        expected_hash,
        offset,
    )?;
    on_bytes(offset)?;

    // Hashed while it is copied, so the copy is not read again at the end.
    let mut hasher = blake3::Hasher::new();
    if offset > 0 {
        std::io::copy(&mut File::open(part_path)?.take(offset), &mut hasher)?;
    }
    {
        let mut source = File::open(source_path)?;
        source.seek(SeekFrom::Start(offset))?;
        let mut part = OpenOptions::new()
            .write(true)
            .create(true)
            .append(offset > 0)
            .truncate(offset == 0)
            .open(part_path)?;
        let mut buffer = vec![0u8; chunk_size];
        // Syncing to disk is slow, so progress is only made durable now and then.
        let checkpoint = |part: &File, offset: u64| -> Result<()> {
            part.sync_all()?;
            write_sidecar(
                sidecar_path,
                relative_path,
                expected_size,
                expected_hash,
                offset,
            )
        };
        let mut saved = offset;
        while offset < expected_size {
            if cancel.is_cancelled() {
                checkpoint(&part, offset)?;
                return Err(Error::Cancelled(format!(
                    "transfer of {relative_path} cancelled at {offset}/{expected_size} \
                     bytes; partial file left in staging for resume"
                )));
            }
            let remaining = expected_size - offset;
            let to_read = remaining.min(chunk_size as u64) as usize;
            let read = source.read(&mut buffer[..to_read])?;
            if read == 0 {
                break; // Source shrank mid-copy; hash check will fail.
            }
            part.write_all(&buffer[..read])?;
            hasher.update(&buffer[..read]);
            offset += read as u64;
            if offset - saved >= CHECKPOINT_BYTES {
                checkpoint(&part, offset)?;
                saved = offset;
            }
            if let Err(err) = on_bytes(offset) {
                checkpoint(&part, offset)?;
                return Err(err);
            }
        }
        checkpoint(&part, offset)?;
    }
    let actual_hash = hasher.finalize().to_hex().to_string();
    if offset != expected_size || actual_hash != expected_hash {
        let _ = fs::remove_file(part_path);
        let _ = fs::remove_file(sidecar_path);
        return Err(Error::Integrity(format!(
            "hash verification failed for {relative_path}: expected {expected_hash}, \
             got {actual_hash} ({offset}/{expected_size} bytes); partial file discarded, \
             destination left untouched"
        )));
    }
    Ok(resumed_from)
}

/// Rename a verified `.part` file into place, copying first if it is on another filesystem.
pub fn move_into_place(part_path: &Path, target_path: &Path) -> Result<()> {
    if let Some(parent) = target_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    match fs::rename(part_path, target_path) {
        Ok(()) => return Ok(()),
        Err(err) if err.raw_os_error() == Some(EXDEV) => {
            // Different filesystem: fall through to copy + rename.
        }
        Err(err) => return Err(Error::Io(err)),
    }

    let target_name = target_path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    let tmp_name = format!(".{target_name}.syncflow-tmp-{}", util::unique_suffix());
    let tmp_path = match target_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(tmp_name),
        _ => PathBuf::from(tmp_name),
    };
    let copy_result = (|| -> Result<()> {
        fs::copy(part_path, &tmp_path)?;
        let tmp_file = File::open(&tmp_path)?;
        tmp_file.sync_all()?;
        drop(tmp_file);
        fs::rename(&tmp_path, target_path)?;
        Ok(())
    })();
    if copy_result.is_err() {
        let _ = fs::remove_file(&tmp_path);
        return copy_result;
    }
    let _ = fs::remove_file(part_path);
    Ok(())
}

/// Move a file under `preserve_root` instead of deleting it. Earlier copies are never overwritten.
pub fn preserve_file(
    existing_path: &Path,
    preserve_root: &Path,
    relative_path: &str,
) -> Result<PathBuf> {
    let mut destination = util::resolve_under(preserve_root, relative_path)?;
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)?;
    }
    if destination.symlink_metadata().is_ok() {
        let stem = destination
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".to_string());
        let suffix = match destination.extension() {
            Some(extension) => format!(".{}", extension.to_string_lossy()),
            None => String::new(),
        };
        let unique_name = format!("{stem}-{}{suffix}", &util::unique_suffix()[..6]);
        destination = match destination.parent() {
            Some(parent) => parent.join(unique_name),
            None => PathBuf::from(unique_name),
        };
    }
    move_file(existing_path, &destination)?;
    Ok(destination)
}

/// Rename, with a copy+remove fallback across filesystems.
fn move_file(source_path: &Path, destination_path: &Path) -> Result<()> {
    match fs::rename(source_path, destination_path) {
        Ok(()) => Ok(()),
        Err(err) if err.raw_os_error() == Some(EXDEV) => {
            fs::copy(source_path, destination_path)?;
            let copied = File::open(destination_path)?;
            copied.sync_all()?;
            drop(copied);
            fs::remove_file(source_path)?;
            Ok(())
        }
        Err(err) => Err(Error::Io(err)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Copy `content` onto a partial copy holding `partial`, all of it recorded as safe.
    fn resume(content: &[u8], partial: &[u8]) -> (tempfile::TempDir, PathBuf, Result<u64>) {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        fs::write(&source, content).unwrap();
        let (part, sidecar) = staging_paths(&temp.path().join("staging"), "a.bin");
        fs::create_dir_all(part.parent().unwrap()).unwrap();
        fs::write(&part, partial).unwrap();
        let (size, hash) = (content.len() as u64, hash_bytes(content));
        write_sidecar(&sidecar, "a.bin", size, &hash, partial.len() as u64).unwrap();
        let copied = copy_resumable(
            &source,
            &part,
            &sidecar,
            "a.bin",
            size,
            &hash,
            4,
            &CancellationToken::new(),
            &mut |_| Ok(()),
        );
        (temp, part, copied)
    }

    #[test]
    fn a_copy_continues_where_it_stopped() {
        let (_temp, part, copied) = resume(b"hello world", b"hello");
        assert_eq!(copied.unwrap(), 5);
        assert_eq!(fs::read(part).unwrap(), b"hello world");
    }

    #[test]
    fn a_damaged_partial_copy_is_thrown_away() {
        let (_temp, part, copied) = resume(b"hello world", b"HELLO");
        assert!(matches!(copied, Err(Error::Integrity(_))));
        assert!(!part.exists());
    }
}
