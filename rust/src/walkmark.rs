//! The walk mark: `rust-walk.json` in the settings folder holds `{"pid":N,"walkSince":ms}` while a full walk runs and
//! `{"pid":N}` after it ends. The update job reads it (`engineWalking` in `src/setup.mjs`) and leaves a walking engine
//! running. Written through `replace`; never read here.

use std::path::Path;

/// The file name in the settings folder.
pub const FILE: &str = "rust-walk.json";

fn write(dir: &Path, text: &str) {
    let _ = crate::replace::replace(&dir.join(FILE), |w| {
        use std::io::Write;
        w.write_all(text.as_bytes())
    });
}

/// Records that a walk began at `now` (milliseconds).
pub fn begin(dir: &Path, now: i64) {
    write(
        dir,
        &format!("{{\"pid\":{},\"walkSince\":{now}}}\n", std::process::id()),
    );
}

/// Clears the walk start: the walk ended.
pub fn end(dir: &Path) {
    write(dir, &format!("{{\"pid\":{}}}\n", std::process::id()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_walk_writes_its_start_when_it_begins_and_clears_it_when_it_ends() {
        let dir = std::env::temp_dir().join(format!("sj-walkmark-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        begin(&dir, 1_234);
        let text = std::fs::read_to_string(dir.join(FILE)).unwrap();
        assert_eq!(
            text.trim(),
            format!("{{\"pid\":{},\"walkSince\":1234}}", std::process::id())
        );
        end(&dir);
        let text = std::fs::read_to_string(dir.join(FILE)).unwrap();
        assert!(!text.contains("walkSince"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
