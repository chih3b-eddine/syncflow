//! Chunked, resumable, hash-verified file transfer (plan §9).
//!
//! A transfer never writes directly to the destination path. Bytes land in
//! a staging `.part` file with a JSON checkpoint sidecar recording which
//! source content (size + hash) the partial bytes belong to and how many
//! bytes are durable. If the process dies or the SSD is unplugged, the
//! next run finds the `.part` + sidecar and resumes from the offset
//! instead of restarting.
//!
//! Only after the completed `.part` file's hash matches the expected
//! source hash is it atomically renamed into place. A hash mismatch
//! discards the partial file and raises [`Error::Integrity`] — the
//! destination keeps its previous content and the file is never marked
//! synced. Mirrors `transfer.py` in the Python reference engine.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::control::CancellationToken;
use crate::error::{Error, Result};
use crate::hash::{hash_bytes, hash_file};
use crate::util;

/// Default transfer chunk size: 1 MiB. Benchmark before finalizing
/// (plan §16); every chunk is fsynced and checkpointed in the sidecar.
pub const DEFAULT_CHUNK_SIZE: usize = 1024 * 1024;

/// `EXDEV`: staging and destination are on different filesystems, so a
/// plain rename cannot work and the copy-then-rename fallback is needed.
/// The numeric value is 18 on Linux, macOS and Android.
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

/// Return the `(.part, sidecar)` paths for a transfer of `relative_path`
/// inside `staging_dir`. The file name is keyed by a hash of the relative
/// path so same-named files in different folders never collide in staging.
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
    // Trust only bytes the sidecar checkpointed as durable. A crash
    // between writing a chunk and updating the sidecar can leave a torn
    // tail beyond `bytes_written`; resuming past it would append after
    // garbage and fail verification, discarding the whole partial. The
    // caller truncates the `.part` back to this offset.
    part_len.min(sidecar.bytes_written)
}

/// Copy `source_path` into the staging `.part` file, resuming if possible.
///
/// Returns the offset resumed from (0 for a fresh transfer). On success
/// the `.part` file is complete and hash-verified, ready for
/// [`move_into_place`]. Raises [`Error::Integrity`] if the completed
/// content does not match `expected_hash`; the partial file is then
/// discarded and the destination is left untouched.
pub fn copy_resumable(
    source_path: &Path,
    part_path: &Path,
    sidecar_path: &Path,
    relative_path: &str,
    expected_size: u64,
    expected_hash: &str,
    chunk_size: usize,
) -> Result<u64> {
    copy_resumable_with_control(
        source_path,
        part_path,
        sidecar_path,
        relative_path,
        expected_size,
        expected_hash,
        chunk_size,
        &CancellationToken::new(),
        &mut |_| Ok(()),
    )
}

/// [`copy_resumable`] with cooperative cancellation and byte progress.
///
/// `cancel` is checked before the first chunk, between chunks, and
/// before hash verification. When cancelled this returns
/// [`Error::Cancelled`] and leaves the `.part` + sidecar exactly as
/// checkpointed after the last durable chunk, so the next run resumes;
/// nothing is renamed into place. `on_bytes` is called with the durable
/// byte count for this file (starting with the resumed offset, then
/// after each chunk); returning an error from it (e.g. lease lost)
/// aborts the transfer the same way, leaving staging resumable.
#[allow(clippy::too_many_arguments)]
pub fn copy_resumable_with_control(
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
        while offset < expected_size {
            cancel.wait_while_paused();
            if cancel.is_cancelled() {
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
            part.sync_all()?;
            offset += read as u64;
            write_sidecar(
                sidecar_path,
                relative_path,
                expected_size,
                expected_hash,
                offset,
            )?;
            on_bytes(offset)?;
        }
    }

    if cancel.is_cancelled() {
        return Err(Error::Cancelled(format!(
            "transfer of {relative_path} cancelled at {offset}/{expected_size} \
             bytes; partial file left in staging for resume"
        )));
    }
    let actual_hash = hash_file(part_path)?;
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

/// Atomically rename a verified `.part` file onto its destination.
///
/// Falls back to copy-into-target-directory + rename when staging and
/// destination are on different filesystems (e.g. two-way sync writing
/// back to the source device). The caller preserves any existing
/// destination file first (see [`preserve_file`]), so the target path is
/// normally absent here.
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

/// Move `existing_path` under `preserve_root`, keeping its relative path.
///
/// Used for overwritten files (`versions/`) and deletions (`trash/`):
/// SyncFlow never silently discards user data (plan §4, §10, §11). If the
/// preserve destination already exists, a unique suffix is added instead
/// of overwriting an earlier preserved copy.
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
