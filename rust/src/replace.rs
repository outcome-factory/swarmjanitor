//! The one way the engine replaces a state file: the new text is written to a temporary file beside it and renamed
//! over it, so a reader never sees half a file. When the write or the rename fails, the temporary file is removed
//! and the old file stays. This is the only source file that names that rename (`tests/no_harm.rs`).

use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// The temporary name beside `path`, made for this process.
fn temp_of(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".tmp-{}", std::process::id()));
    path.with_file_name(name)
}

/// Replaces `path` with what `write` puts in the writer. The writer is a `BufWriter` (as large as it was before this
/// module), flushed here. The error of `write` is the error of the call.
pub fn replace<T>(
    path: &Path,
    write: impl FnOnce(&mut BufWriter<File>) -> std::io::Result<T>,
) -> std::io::Result<T> {
    replace_with_mode(path, None, write)
}

/// As `replace`, with the new file made readable by its owner alone (mode 0600).
pub fn replace_private<T>(
    path: &Path,
    write: impl FnOnce(&mut BufWriter<File>) -> std::io::Result<T>,
) -> std::io::Result<T> {
    replace_with_mode(path, Some(0o600), write)
}

fn replace_with_mode<T>(
    path: &Path,
    mode: Option<u32>,
    write: impl FnOnce(&mut BufWriter<File>) -> std::io::Result<T>,
) -> std::io::Result<T> {
    let tmp = temp_of(path);
    let done = (|| {
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        if let Some(mode) = mode {
            options.mode(mode);
        }
        let mut out = BufWriter::new(options.open(&tmp)?);
        let value = write(&mut out)?;
        out.flush()?;
        fs::rename(&tmp, path)?;
        Ok(value)
    })();
    if done.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sj-replace-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn a_written_file_replaces_the_old_one_and_leaves_no_temporary_file() {
        let dir = scratch("ok");
        let file = dir.join("state.txt");
        fs::write(&file, "old").unwrap();
        let n = replace(&file, |w| w.write_all(b"new").map(|()| 3)).unwrap();
        assert_eq!(n, 3);
        assert_eq!(fs::read_to_string(&file).unwrap(), "new");
        assert_eq!(names(&dir), ["state.txt"]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_failed_write_keeps_the_old_file_and_leaves_no_temporary_file() {
        let dir = scratch("fail");
        let file = dir.join("state.txt");
        fs::write(&file, "old").unwrap();
        let r: std::io::Result<()> = replace(&file, |w| {
            w.write_all(b"half")?;
            Err(std::io::Error::other("stopped"))
        });
        assert!(r.is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "old");
        assert_eq!(names(&dir), ["state.txt"]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_failed_rename_leaves_no_temporary_file() {
        let dir = scratch("rename");
        // A folder cannot be replaced by a file: the rename fails after the write.
        let file = dir.join("state.d");
        fs::create_dir_all(file.join("inner")).unwrap();
        let r = replace(&file, |w| w.write_all(b"x"));
        assert!(r.is_err());
        assert_eq!(names(&dir), ["state.d"]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_private_file_is_readable_by_its_owner_alone() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("mode");
        let file = dir.join("c.json");
        replace_private(&file, |w| w.write_all(b"{}")).unwrap();
        let mode = fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        fs::remove_dir_all(&dir).unwrap();
    }
}
