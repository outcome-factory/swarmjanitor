//! The folder rules the walk finds besides the repository folders and the session scratch folders: the entries of the
//! user temp folder (`temp-entries`), the folders of the shared temp folder (`private-tmp-folders`) and every folder
//! right inside a backstop root that no rule found (`no-rule-folder`). Ported from `folderFinders` of `src/rules.mjs`
//! and the two temp rules. Each candidate gets the number of its rule in the walk's set; a folder two rules find
//! keeps the lowest number, so `no-rule-folder` (the highest) only gets what no other rule found.

use crate::candset::CandSet;
use crate::temprules::{list_entries, window, ListSpec, PER_PASS};

/// The number of `temp-entries` in the walk's set.
pub const TAG_TEMP_ENTRIES: u8 = 3;
/// The number of `private-tmp-folders` in the walk's set.
pub const TAG_PRIVATE_TMP: u8 = 4;
/// The number of `no-rule-folder` in the walk's set.
pub const TAG_NO_RULE: u8 = 5;

/// The places the folder rules look in. A rule whose place is `None` (or an empty list) finds nothing.
pub struct TempRoots {
    /// The user's temp folder: each entry is a `temp-entries` candidate.
    pub user_temp: Option<String>,
    /// The shared temp folder: each folder of this user in it is a `private-tmp-folders` candidate.
    pub shared_temp: Option<String>,
    /// The folders whose every folder no rule found is a `no-rule-folder` candidate.
    pub backstop: Vec<String>,
    /// The user the engine runs as.
    pub uid: u32,
    /// Paths a temp entry may not be or hold (the scratch root and the user temp folder).
    pub skip: Vec<String>,
    /// The shape the user temp folder must resolve to.
    pub user_temp_ok: fn(&str) -> bool,
    /// The shape the shared temp folder must resolve to.
    pub shared_temp_ok: fn(&str) -> bool,
    /// Where the next pass of `temp-entries` starts in the unlisted names.
    pub next: usize,
}

/// Adds the candidates of the three rules to `set`.
pub fn add_candidates(t: &mut TempRoots, set: &mut CandSet) {
    if let Some(root) = t.user_temp.as_deref() {
        let spec = ListSpec {
            root,
            root_ok: &t.user_temp_ok,
            own: true,
            uid: t.uid,
            prefixes: &[],
            unlisted: true,
            folders: false,
            skip: &t.skip,
        };
        let next = &mut t.next;
        for e in list_entries(&spec, &mut |names| window(names, PER_PASS, next)) {
            set.add_fixed(&e.path, TAG_TEMP_ENTRIES);
        }
    }
    if let Some(root) = t.shared_temp.as_deref() {
        let spec = ListSpec {
            root,
            root_ok: &t.shared_temp_ok,
            own: false,
            uid: t.uid,
            prefixes: &[],
            unlisted: true,
            folders: true,
            skip: &t.skip,
        };
        for e in list_entries(&spec, &mut |names| names) {
            set.add_fixed(&e.path, TAG_PRIVATE_TMP);
        }
    }
    for root in &t.backstop {
        let Ok(rd) = std::fs::read_dir(root) else {
            continue;
        };
        for e in rd.flatten() {
            if !e.file_type().is_ok_and(|f| f.is_dir()) {
                continue;
            }
            let path = format!(
                "{}/{}",
                root.trim_end_matches('/'),
                e.file_name().to_string_lossy()
            );
            if !t.backstop.contains(&path) {
                set.add_fixed(&path, TAG_NO_RULE);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_a_rule_found_is_not_left_to_no_rule_folder() {
        let base = std::env::temp_dir().join(format!("sj-foldwalk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("a")).unwrap();
        std::fs::create_dir_all(base.join("b")).unwrap();
        let root = base.to_string_lossy().to_string();
        let mut set = CandSet::default();
        set.add_fixed(&format!("{root}/a"), 2);
        let mut t = TempRoots {
            user_temp: None,
            shared_temp: None,
            backstop: vec![root.clone()],
            uid: 0,
            skip: Vec::new(),
            user_temp_ok: |_| true,
            shared_temp_ok: |_| true,
            next: 0,
        };
        add_candidates(&mut t, &mut set);
        set.finish();
        assert_eq!(set.tag_of(&format!("{root}/a")), Some(2));
        assert_eq!(set.tag_of(&format!("{root}/b")), Some(TAG_NO_RULE));
        let _ = std::fs::remove_dir_all(&base);
    }
}
