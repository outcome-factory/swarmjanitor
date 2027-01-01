//! The folder rules the walk finds besides the repository folders and the session scratch folders: the entries of the
//! user temp folder (`temp-entries`), the folders of the shared temp folder (`private-tmp-folders`) and every folder
//! right inside a backstop root that no rule found (`no-rule-folder`). Ported from `folderFinders` of `src/rules.mjs`
//! and the two temp rules. Each candidate gets the number of its rule in the walk's set; a folder two rules find
//! keeps the lowest number, so `no-rule-folder` (the highest) only gets what no other rule found.

use crate::candset::CandSet;
use crate::temprules::{list_entries_packed, window_packed, ListSpec, PER_PASS};
use std::os::unix::fs::MetadataExt;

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
    /// The shared temp folder: each folder or file of this user in it is a `private-tmp-folders` candidate.
    pub shared_temp: Option<String>,
    /// The folders whose every folder no rule found is a `no-rule-folder` candidate.
    pub backstop: Vec<String>,
    /// Claude's scratch root, as it resolves. Its folders are group folders that hold sessions' folders, so none is
    /// ever a `no-rule-folder`.
    pub scratch_root: Option<String>,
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

/// Names each candidate of the three rules and the number of its rule, as they are on the disk now. The unlisted names of
/// the user temp folder are taken from `*next`, the place the pass before left off, and `*next` is where this one ends.
fn visit(t: &TempRoots, next: &mut usize, f: &mut dyn FnMut(&str, u8)) {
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
        for e in list_entries_packed(&spec, &mut |names| window_packed(names, PER_PASS, next)) {
            f(&e.path, TAG_TEMP_ENTRIES);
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
            folders: false,
            skip: &t.skip,
        };
        for e in list_entries_packed(&spec, &mut |names| {
            names.sorted().map(String::from).collect()
        }) {
            // The folder is every user's: only this user's own, and never a link.
            let own = std::fs::symlink_metadata(&e.path)
                .is_ok_and(|m| !m.file_type().is_symlink() && m.uid() == t.uid);
            if own {
                f(&e.path, TAG_PRIVATE_TMP);
            }
        }
    }
    for root in &t.backstop {
        // The scratch root's folders hold sessions' folders: none is a spare folder.
        if t.scratch_root.as_deref() == Some(root.as_str()) {
            continue;
        }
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
            // Nor is a folder that is, or holds, a place with rules of its own.
            let inside = format!("{path}/");
            if !t
                .backstop
                .iter()
                .any(|b| *b == path || b.starts_with(&inside))
            {
                f(&path, TAG_NO_RULE);
            }
        }
    }
}

/// Adds the candidates of the three rules to `set`, as hashes only: `each_again` lists them when they are asked, so a
/// temp folder of tens of thousands of entries holds 8 bytes for each, never its path.
pub fn add_candidates(t: &mut TempRoots, set: &mut CandSet) {
    set.temp_from = t.next;
    let mut next = t.next;
    visit(t, &mut next, &mut |p, tag| set.add_listed(p, tag));
    t.next = next;
}

/// Names the candidates `add_candidates` added again, each with its rule number, from the disk as it is now: the same
/// window of the user temp folder, and a folder that came or went since is named or missed, never acted on here.
pub fn each_again(t: &TempRoots, set: &CandSet, f: &mut dyn FnMut(String, u8)) {
    let mut next = set.temp_from;
    visit(t, &mut next, &mut |p, tag| f(p.to_string(), tag));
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
            scratch_root: None,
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
        // The folders are kept as hashes only, and named again from the disk with the number of their rule.
        let mut again = Vec::new();
        each_again(&t, &set, &mut |p, tag| again.push((p, tag)));
        again.sort();
        assert_eq!(
            again,
            [
                (format!("{root}/a"), TAG_NO_RULE),
                (format!("{root}/b"), TAG_NO_RULE)
            ]
        );
        let _ = std::fs::remove_dir_all(&base);
    }
}
