//! The one way the engine replaces a state file: write a new file beside it, then rename it over the old one, so a
//! reader sees the old file or the whole new one and never half a file. Every state file the engine keeps goes through
//! `replace`; no other code names a temporary file or a rename. `roll` moves a log that grew too big to its old name. The temporary file is removed whenever the
//! write or the rename fails, and the old file is then as it was.

use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// Writes `path` anew: `write` fills a buffered writer on a temporary file beside it, which is flushed and renamed
/// over `path`. Gives what `write` gives. An error from `write`, the flush or the rename leaves no temporary file.
pub fn replace<T>(
    path: &Path,
    write: impl FnOnce(&mut BufWriter<File>) -> std::io::Result<T>,
) -> std::io::Result<T> {
    replace_with_mode(path, None, write)
}

/// As `replace`, with the new file made readable by its owner alone.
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
    let (draft, file) = Draft::open(path, &format!("tmp-{}", std::process::id()), mode)?;
    let mut out = BufWriter::new(file);
    let kept = write(&mut out)?;
    out.flush()?;
    draft.commit()?;
    Ok(kept)
}

/// A new file beside a state file, renamed over it by `commit`; dropped without that, it is removed and the state file
/// is as it was.
pub struct Draft {
    tmp: PathBuf,
    path: PathBuf,
}

impl Draft {
    /// The empty file `<name>.<suffix>` beside `path`, open to read and write.
    pub fn open(path: &Path, suffix: &str, mode: Option<u32>) -> std::io::Result<(Draft, File)> {
        let mut name = path
            .file_name()
            .ok_or_else(|| std::io::Error::other("no file name"))?
            .to_os_string();
        name.push(format!(".{suffix}"));
        let tmp = path.with_file_name(name);
        let mut open = OpenOptions::new();
        open.read(true).write(true).create(true).truncate(true);
        if let Some(mode) = mode {
            open.mode(mode);
        }
        let file = open.open(&tmp)?;
        let path = path.to_path_buf();
        Ok((Draft { tmp, path }, file))
    }

    pub fn commit(mut self) -> std::io::Result<()> {
        let (tmp, path) = (self.tmp.clone(), &self.path);
        fs::rename(&tmp, path)?;
        self.tmp = PathBuf::new();
        Ok(())
    }
}

impl Drop for Draft {
    fn drop(&mut self) {
        let tmp = std::mem::take(&mut self.tmp);
        if !tmp.as_os_str().is_empty() {
            let _ = fs::remove_file(&tmp);
        }
    }
}

/// Moves the log `path` to `old`, replacing any file there, so the next append starts a new log. A failed move leaves
/// the log where it was.
pub fn roll(path: &Path, old: &Path) {
    let _ = fs::rename(path, old);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("sj-replace-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn names(d: &Path) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(d)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn a_written_file_replaces_the_old_one_and_no_temporary_file_stays() {
        let d = scratch("ok");
        let f = d.join("state.json");
        fs::write(&f, "old").unwrap();
        let n = replace(&f, |w| w.write_all(b"new").map(|()| 3)).unwrap();
        assert_eq!(n, 3);
        assert_eq!(fs::read_to_string(&f).unwrap(), "new");
        assert_eq!(names(&d), ["state.json"]);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_failed_write_leaves_the_old_file_and_no_temporary_file() {
        let d = scratch("fail");
        let f = d.join("state.json");
        fs::write(&f, "old").unwrap();
        let r: std::io::Result<()> = replace(&f, |w| {
            w.write_all(b"half")?;
            Err(std::io::Error::other("cut"))
        });
        assert!(r.is_err());
        assert_eq!(fs::read_to_string(&f).unwrap(), "old");
        assert_eq!(names(&d), ["state.json"]);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_rolled_log_takes_the_old_name_and_drops_the_older_one() {
        let d = scratch("roll");
        let (log, old) = (d.join("a.jsonl"), d.join("a.old"));
        fs::write(&log, "new").unwrap();
        fs::write(&old, "older").unwrap();
        roll(&log, &old);
        assert_eq!(fs::read_to_string(&old).unwrap(), "new");
        assert_eq!(names(&d), ["a.old"]);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_failed_rename_leaves_no_temporary_file() {
        let d = scratch("rename");
        let f = d.join("state.json");
        fs::create_dir(&f).unwrap();
        assert!(replace(&f, |w| w.write_all(b"x")).is_err());
        assert_eq!(names(&d), ["state.json"]);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_private_file_is_readable_by_its_owner_alone() {
        use std::os::unix::fs::PermissionsExt;
        let d = scratch("mode");
        let f = d.join("state.json");
        replace_private(&f, |w| w.write_all(b"x")).unwrap();
        assert_eq!(
            fs::metadata(&f).unwrap().permissions().mode() & 0o777,
            0o600
        );
        fs::remove_dir_all(&d).unwrap();
    }
}
