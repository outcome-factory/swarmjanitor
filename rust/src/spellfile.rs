//! The one file the Rust engine writes: `rust-spell.json` in the settings folder, the open memory spell kept while no
//! engine runs (the Node engine keeps its own `spell.json` the same way, `src/spells.mjs`, so neither takes the other's). This is the only source file
//! that `tests/no_harm.rs` lets name a write, a rename or a remove, and it holds no other path: the name is the
//! constant below, never an argument.

use std::fs;
use std::path::Path;

/// The file an open spell is kept in.
pub const SPELL_FILE: &str = "rust-spell.json";

/// Keeps `text` as `rust-spell.json`, written to a temporary name and renamed over it, so a reader never sees half a file.
pub fn save(dir: &Path, text: &str) -> std::io::Result<()> {
    let tmp = dir.join(format!("{SPELL_FILE}.{}.tmp", std::process::id()));
    fs::write(&tmp, text)?;
    fs::rename(&tmp, dir.join(SPELL_FILE))
}

/// Reads `rust-spell.json` and removes it, so a spell is carried once. `None` when there is none.
pub fn take(dir: &Path) -> Option<String> {
    let path = dir.join(SPELL_FILE);
    let text = fs::read_to_string(&path).ok()?;
    let _ = fs::remove_file(&path);
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_then_take_gives_the_text_once_and_leaves_nothing() {
        let dir = std::env::temp_dir().join(format!("sj-spellfile-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        assert_eq!(take(&dir), None);
        save(&dir, "{\"a\":1}").unwrap();
        assert_eq!(take(&dir).as_deref(), Some("{\"a\":1}"));
        assert_eq!(take(&dir), None);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_file_is_never_the_one_the_node_engine_opens() {
        let dir = std::env::temp_dir().join(format!("sj-spellfile-own-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        // Node's spell.json holds a Node spell; the Rust engine neither takes it nor ends it.
        fs::write(dir.join("spell.json"), "{\"node\":1}").unwrap();
        assert_eq!(take(&dir), None);
        save(&dir, "{\"rust\":1}").unwrap();
        assert_eq!(
            fs::read_to_string(dir.join("spell.json")).unwrap(),
            "{\"node\":1}"
        );
        assert_eq!(take(&dir).as_deref(), Some("{\"rust\":1}"));
        assert!(dir.join("spell.json").exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
