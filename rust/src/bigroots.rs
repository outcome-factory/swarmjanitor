//! The counts of the roots past the walk's cap, kept in `walk-big.list` of the settings folder so a restart does not
//! count them again. One line for each root: the root, the folders it held and the second of the count, tab apart.
//! A root's count is only a figure of the `walk` line (the loop reads nothing else from a pass), so a count that is a
//! few days old is as good as a fresh one. The file is written to a temporary name and renamed over the old one.

use std::fs;
use std::path::Path;

/// The file the counts are kept in.
pub const BIG_FILE: &str = "walk-big.list";

/// One root's count: the root, its folders and the Unix second it was counted.
pub type Count = (String, usize, u64);

/// The counts kept in `file`; a line that does not parse is left out.
pub fn load(file: &Path) -> Vec<Count> {
    let Ok(text) = fs::read_to_string(file) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|l| {
            let mut p = l.split('\t');
            let root = p.next().filter(|r| !r.is_empty())?;
            let n = p.next()?.parse().ok()?;
            let at = p.next()?.parse().ok()?;
            Some((root.to_string(), n, at))
        })
        .collect()
}

/// Keeps `counts` in `file`, written to a temporary name and renamed over it.
pub fn store(file: &Path, counts: &[Count]) -> std::io::Result<()> {
    let mut text = String::new();
    for (root, n, at) in counts {
        if root.contains(['\t', '\n']) {
            continue;
        }
        text.push_str(&format!("{root}\t{n}\t{at}\n"));
    }
    let tmp = file.with_extension(format!("{}.tmp", std::process::id()));
    fs::write(&tmp, text)?;
    fs::rename(&tmp, file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_are_kept_and_read_back_and_a_bad_line_is_left_out() {
        let dir = std::env::temp_dir().join(format!("sj-bigroots-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join(BIG_FILE);
        assert!(load(&file).is_empty());
        store(
            &file,
            &[("/a b".to_string(), 7, 100), ("/c".to_string(), 9, 200)],
        )
        .unwrap();
        fs::write(
            &file,
            format!("{}bad\n", fs::read_to_string(&file).unwrap()),
        )
        .unwrap();
        assert_eq!(
            load(&file),
            vec![("/a b".to_string(), 7, 100), ("/c".to_string(), 9, 200)]
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}
