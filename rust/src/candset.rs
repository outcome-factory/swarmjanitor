//! The folders one walk asks about, kept as 62-bit hashes of their paths with the number of the rule that found each
//! (8 bytes a folder), not as paths. A `Vec<String>` of 31,000 session scratch folders held about 4 MB of a turn that
//! is limited to 5 MB. The paths come from the disk again when they are needed: the folders found beside a repository
//! (worktrees, plain copies) are kept packed, because finding them again costs a walk; the session scratch folders are
//! listed again from the scratch root, one group at a time.
//!
//! A folder is named by its hash alone, so two paths whose 62-bit hashes are equal (a chance of about 1 in 10^10 for
//! 31,000 folders) are one candidate; the walk only answers and compares, and acts on nothing.

use crate::owners::fnv1a;
use crate::packed::Packed;

/// The number of the rule that found a folder fits the low three bits of its key.
const TAG_MASK: u64 = 7;

fn key(path: &str, tag: u8) -> u64 {
    (fnv1a(path) & !TAG_MASK) | (u64::from(tag) & TAG_MASK)
}

/// A listing that names each folder to the function it is given.
pub type Lister<'a> = dyn FnMut(&mut dyn FnMut(String, u8)) + 'a;

/// The walk's candidates. `add_fixed` keeps a path (for the folders that cannot be listed again cheaply); `add_listed`
/// keeps its hash only, for a folder `each_listed` will name again.
#[derive(Default)]
pub struct CandSet {
    keys: Vec<u64>,
    fixed: Packed,
    fixed_tags: Vec<u8>,
    /// The plain copies, found by the first rule (number 0): their keys are the set's own, so they are held once. Their
    /// places follow the places of `keys`.
    plain: std::rc::Rc<crate::plainset::PlainSet>,
    /// Where the window of the user temp folder began (`foldwalk::each_again` starts there).
    pub temp_from: usize,
}

impl CandSet {
    /// Room for `n` more candidates, so the keys do not grow by doubling.
    pub fn reserve(&mut self, n: usize) {
        self.keys.reserve_exact(n);
    }

    /// The plain copies are candidates of rule 0. Call it before `finish`.
    pub fn set_plain(&mut self, plain: std::rc::Rc<crate::plainset::PlainSet>) {
        self.plain = plain;
    }

    pub fn add_fixed(&mut self, path: &str, tag: u8) {
        self.fixed.push(path);
        self.fixed_tags.push(tag);
        self.keys.push(key(path, tag));
    }

    pub fn add_listed(&mut self, path: &str, tag: u8) {
        self.keys.push(key(path, tag));
    }

    /// Sorts the keys. A folder two rules found keeps the lowest number (the first rule that asks about it).
    pub fn finish(&mut self) {
        self.keys.sort_unstable();
        self.keys
            .dedup_by(|b, a| (*a & !TAG_MASK) == (*b & !TAG_MASK));
        // A copy is asked under rule 0, whatever rule found its folder too.
        let plain = &self.plain;
        self.keys.retain(|k| !plain.has_hash(*k));
        self.keys.shrink_to_fit();
    }

    pub fn len(&self) -> usize {
        self.keys.len() + self.plain.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The place of `path` among the candidates, whatever rule found it.
    pub fn index_of(&self, path: &str) -> Option<usize> {
        if let Some(at) = self.plain.position(path) {
            return Some(self.keys.len() + at);
        }
        let h = fnv1a(path) & !TAG_MASK;
        let at = self.keys.partition_point(|k| (*k & !TAG_MASK) < h);
        self.keys
            .get(at)
            .filter(|k| (**k & !TAG_MASK) == h)
            .map(|_| at)
    }

    pub fn contains(&self, path: &str) -> bool {
        self.index_of(path).is_some()
    }

    /// The number of the rule that found candidate `i`.
    pub fn tag(&self, i: usize) -> u8 {
        if i >= self.keys.len() {
            return 0;
        }
        (self.keys[i] & TAG_MASK) as u8
    }

    /// The number of the rule that found `path`, when it is a candidate.
    pub fn tag_of(&self, path: &str) -> Option<u8> {
        self.index_of(path).map(|i| self.tag(i))
    }

    /// Names each candidate that `done` does not mark, once, marking it: the folders kept as paths, then those
    /// `each_listed` names. A folder found by a rule that is not the lowest to find it is left to that rule.
    pub fn each_unmarked(
        &self,
        done: &mut [bool],
        each_listed: &mut Lister,
        f: &mut dyn FnMut(String),
    ) {
        let mut take = |path: &str, tag: u8, f: &mut dyn FnMut(String)| {
            if let Some(i) = self.index_of(path) {
                if !done[i] && self.tag(i) == tag {
                    done[i] = true;
                    f(path.to_string());
                }
            }
        };
        for i in 0..self.fixed.len() {
            take(self.fixed.get(i), self.fixed_tags[i], f);
        }
        each_listed(&mut |p: String, tag: u8| take(&p, tag, f));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_two_rules_found_keeps_the_lowest_rule() {
        let mut s = CandSet::default();
        s.add_fixed("/a/x", 2);
        s.add_listed("/a/x", 1);
        s.add_listed("/a/y", 1);
        s.finish();
        assert_eq!(s.len(), 2);
        assert_eq!(s.tag_of("/a/x"), Some(1));
        assert_eq!(s.tag_of("/a/z"), None);
    }

    #[test]
    fn each_folder_is_named_once() {
        let mut s = CandSet::default();
        s.add_fixed("/a/w", 2);
        s.add_fixed("/a/x", 2);
        s.add_listed("/a/x", 1);
        s.add_listed("/a/y", 1);
        s.finish();
        let mut done = vec![false; s.len()];
        let mut got = Vec::new();
        let mut listed = |f: &mut dyn FnMut(String, u8)| {
            f("/a/x".to_string(), 1);
            f("/a/y".to_string(), 1);
            f("/a/y".to_string(), 1);
        };
        s.each_unmarked(&mut done, &mut listed, &mut |p| got.push(p));
        got.sort();
        // /a/x was found first as a worktree (rule 2) but the scratch rule (1) is lower: it is named by the listing.
        assert_eq!(got, ["/a/w", "/a/x", "/a/y"]);
    }
}
