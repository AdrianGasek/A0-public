use super::*;
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

/// A host grant for immutable editor snapshots in a trusted directory.
pub struct EditorStorage<'a> {
    program: &'a Program,
    root: PathBuf,
}

impl Program {
    /// The host chooses the root. Keep the directory and its ancestors stable
    /// and controlled by the host while the grant is active.
    pub fn grant_editor_storage(&self, root: &Path) -> Result<EditorStorage<'_>> {
        let root = root.canonicalize().map_err(io_error)?;
        if !root.metadata().map_err(io_error)?.is_dir() {
            return Err(error("E_CAPABILITY", 0, "storage root must be a directory"));
        }
        Ok(EditorStorage {
            program: self,
            root,
        })
    }
}

impl EditorStorage<'_> {
    /// Load and validate a snapshot before offering it to the editor.
    pub fn load(&self, handle: &str) -> Result<Value> {
        let path = self.path(handle)?;
        let mut bytes = Vec::new();
        open_snapshot(&path)?
            .take((MAX_JSON_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(io_error)?;
        if bytes.len() > MAX_JSON_BYTES {
            return Err(error("E_LIMIT", 0, "editor snapshot byte limit exceeded"));
        }
        let raw = std::str::from_utf8(&bytes).map_err(|e| error("E_UTF8", 0, e))?;
        let (values, sum) = self.validated(raw)?;
        Ok(json!({"values":values,"sum":sum}))
    }

    /// Save a new snapshot. A previously published handle cannot be replaced.
    /// Cancellation is checked after staging and before publication.
    pub fn save(&self, handle: &str, raw: &str, cancelled: impl FnOnce() -> bool) -> Result<()> {
        let path = self.path(handle)?;
        let (values, _) = self.validated(raw)?;
        let encoded = self.program.encode_json("buf", &values)?;
        let mut staged = tempfile::Builder::new()
            .prefix(".a0-data-")
            .tempfile_in(&self.root)
            .map_err(io_error)?;
        staged.write_all(encoded.as_bytes()).map_err(io_error)?;
        staged.as_file().sync_all().map_err(io_error)?;
        if cancelled() {
            return Err(error(
                "E_CANCELLED",
                0,
                "editor save cancelled before publication",
            ));
        }
        let staged = staged.into_temp_path();
        fs::hard_link(&staged, path).map_err(|e| {
            if e.kind() == io::ErrorKind::AlreadyExists {
                error("E_STALE", 0, "editor snapshot already exists")
            } else {
                io_error(e)
            }
        })
    }

    fn validated(&self, raw: &str) -> Result<(Value, i64)> {
        let values = self.program.decode_json("buf", raw)?;
        let sum = values
            .as_array()
            .unwrap()
            .iter()
            .try_fold(0i64, |sum, item| {
                sum.checked_add(item.as_i64().unwrap())
                    .ok_or_else(|| error("E_ARITH", 0, "editor snapshot sum overflow"))
            })?;
        Ok((values, sum))
    }

    fn path(&self, handle: &str) -> Result<PathBuf> {
        let device = matches!(handle, "aux" | "con" | "nul" | "prn")
            || (handle.len() == 4
                && ["com", "lpt"].iter().any(|prefix| {
                    handle
                        .strip_prefix(prefix)
                        .is_some_and(|suffix| suffix.bytes().all(|b| b.is_ascii_digit()))
                }));
        if device || parse::id(handle, 0).is_err() {
            return Err(error("E_CAPABILITY", 0, "invalid editor snapshot handle"));
        }
        Ok(self.root.join(format!("{handle}.json")))
    }
}

fn io_error(e: io::Error) -> Value {
    error("E_IO", 0, e)
}

fn denied_file() -> Value {
    error(
        "E_CAPABILITY",
        0,
        "editor snapshots must be ordinary files without symlinks or reparse points",
    )
}

#[cfg(windows)]
fn open_snapshot(path: &Path) -> Result<File> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    // Open final reparse points themselves and reject them on the opened handle.
    const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const REPARSE_POINT: u32 = 0x400;
    const SHARE_READ: u32 = 1;
    let file = fs::OpenOptions::new()
        .read(true)
        .share_mode(SHARE_READ)
        .custom_flags(OPEN_REPARSE_POINT | BACKUP_SEMANTICS)
        .open(path)
        .map_err(io_error)?;
    let metadata = file.metadata().map_err(io_error)?;
    if !metadata.is_file() || metadata.file_attributes() & REPARSE_POINT != 0 {
        return Err(denied_file());
    }
    Ok(file)
}

#[cfg(unix)]
fn open_snapshot(path: &Path) -> Result<File> {
    use rustix::fs::{Mode, OFlags, open};
    let file = open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map(File::from)
    .map_err(|e| {
        if e == rustix::io::Errno::LOOP {
            denied_file()
        } else {
            io_error(e.into())
        }
    })?;
    if !file.metadata().map_err(io_error)?.is_file() {
        return Err(denied_file());
    }
    Ok(file)
}

#[cfg(not(any(windows, unix)))]
fn open_snapshot(_path: &Path) -> Result<File> {
    Err(denied_file())
}
