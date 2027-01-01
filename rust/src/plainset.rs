//! The plain copies of one walk, kept as 8-byte keys, not as paths. A home folder holds about 120,000 plain copies, and a
//! `Vec<(String, String)>` of them held about 30 MB of a walk that is limited to 5 MB. A copy is named by the upper 48
//! bits of the hash of its path beside the number of its repository (the lower 16 bits), so the set answers, for a path,
//! which repository it is a copy of, and whether a folder holds a copy, without a path. The paths come from the list
//! file when they are needed again (`each`), one line at a time.
//!
//! A path is named by its hash alone: two copies whose 48-bit hashes are equal (about 1 in 10^5 for 120,000 copies) are
//! one. The set only answers and lists; it acts on nothing, and every removal reads the disk again (`ownnow.rs`).

use crate::owners::fnv1a;
use std::collections::HashMap;
use std::io::BufRead;
use std::path::PathBuf;

const IDX_BITS: u32 = 16;
const IDX_MASK: u64 = (1 << IDX_BITS) - 1;

fn hash_of(path: &str) -> u64 {
    fnv1a(path) & !IDX_MASK
}

/// Where the paths of the copies are read from when they are listed again.
#[derive(Debug, Default, Clone)]
enum Source {
    #[default]
    None,
    /// The lines `P\t<copy>\t<repo>` of the list file; only the copies the set holds are listed.
    File(PathBuf),
    /// A list small enough to hold, for a walk with no list file.
    Mem(Vec<(String, String)>),
}

#[derive(Debug, Default, Clone)]
pub struct PlainSet {
    /// The repositories the copies copy, by number.
    repos: Vec<String>,
    /// Sorted: the hash of a copy's path above the number of its repository.
    keys: Vec<u64>,
    /// Sorted: the hash of each folder that holds a copy.
    above: Vec<u64>,
    source: Source,
}

/// Makes a `PlainSet` from the copies as they come, one at a time.
#[derive(Default)]
pub struct PlainBuilder {
    repos: Vec<String>,
    of: HashMap<String, u16>,
    keys: Vec<u64>,
    above: Vec<u64>,
    /// The folder of the last copy added: copies come in groups, so its folders were just noted.
    last_parent: String,
    above_limit: usize,
    mem: Vec<(String, String)>,
    keep_paths: bool,
}

impl PlainBuilder {
    /// A builder that keeps `count` copies (the count is known from the file, so no vector grows by doubling).
    pub fn with_capacity(count: usize) -> PlainBuilder {
        PlainBuilder {
            keys: Vec::with_capacity(count),
            ..PlainBuilder::default()
        }
    }

    /// A builder that holds the paths itself (no list file).
    pub fn in_memory() -> PlainBuilder {
        PlainBuilder {
            keep_paths: true,
            ..PlainBuilder::default()
        }
    }

    pub fn add(&mut self, copy: &str, repo: &str) {
        let idx = match self.of.get(repo) {
            Some(i) => *i,
            None => {
                let Ok(i) = u16::try_from(self.repos.len()) else {
                    // A copy of the 65,536th repository is left out: fewer candidates is safe.
                    return;
                };
                self.repos.push(repo.to_string());
                self.of.insert(repo.to_string(), i);
                i
            }
        };
        self.keys.push(hash_of(copy) | u64::from(idx));
        if let Some((parent, _)) = copy.rsplit_once('/') {
            if parent != self.last_parent {
                let mut at = parent;
                loop {
                    self.above.push(fnv1a(at));
                    match at.rsplit_once('/') {
                        Some((up, _)) if !up.is_empty() => at = up,
                        _ => break,
                    }
                }
                self.last_parent.clear();
                self.last_parent.push_str(parent);
                if self.above.len() >= self.above_limit.max(8192) {
                    self.above.sort_unstable();
                    self.above.dedup();
                    self.above_limit = self.above.len() * 2;
                }
            }
        }
        if self.keep_paths {
            self.mem.push((copy.to_string(), repo.to_string()));
        }
    }

    pub fn finish(mut self, file: Option<PathBuf>) -> PlainSet {
        self.keys.sort_unstable_by_key(|k| *k >> IDX_BITS);
        self.keys.dedup_by_key(|k| *k >> IDX_BITS);
        self.keys.shrink_to_fit();
        self.above.sort_unstable();
        self.above.dedup();
        self.above.shrink_to_fit();
        let source = match file {
            Some(f) => Source::File(f),
            None if self.keep_paths => Source::Mem(self.mem),
            None => Source::None,
        };
        PlainSet {
            repos: self.repos,
            keys: self.keys,
            above: self.above,
            source,
        }
    }
}

impl PlainSet {
    /// The set of the copies in `pairs`, held in memory.
    pub fn from_pairs(pairs: Vec<(String, String)>) -> PlainSet {
        let mut b = PlainBuilder::in_memory();
        for (c, r) in &pairs {
            b.add(c, r);
        }
        b.finish(None)
    }

    pub fn len(&self) -> usize {
        self.keys.len()
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    fn find(&self, path: &str) -> Option<u64> {
        let h = hash_of(path) >> IDX_BITS;
        let at = self.keys.partition_point(|k| (*k >> IDX_BITS) < h);
        self.keys.get(at).copied().filter(|k| (*k >> IDX_BITS) == h)
    }

    pub fn contains(&self, path: &str) -> bool {
        self.find(path).is_some()
    }

    /// The repository `path` is a copy of.
    pub fn repo_of(&self, path: &str) -> Option<&str> {
        let k = self.find(path)?;
        self.repos.get((k & IDX_MASK) as usize).map(String::as_str)
    }

    /// The place of `path` among the copies, in the order of their keys.
    pub fn position(&self, path: &str) -> Option<usize> {
        let h = hash_of(path) >> IDX_BITS;
        let at = self.keys.partition_point(|k| (*k >> IDX_BITS) < h);
        self.keys
            .get(at)
            .filter(|k| (**k >> IDX_BITS) == h)
            .map(|_| at)
    }

    /// Whether a copy's path has this 64-bit hash (`fnv1a`), as far as the set's 48 bits tell.
    pub fn has_hash(&self, fnv: u64) -> bool {
        let h = fnv >> IDX_BITS;
        let at = self.keys.partition_point(|k| (*k >> IDX_BITS) < h);
        self.keys.get(at).is_some_and(|k| (*k >> IDX_BITS) == h)
    }

    /// Whether `dir` is a copy or holds one.
    pub fn holds(&self, dir: &str) -> bool {
        let dir = dir.trim_end_matches('/');
        if dir.is_empty() {
            return !self.keys.is_empty();
        }
        self.contains(dir) || self.above.binary_search(&fnv1a(dir)).is_ok()
    }

    /// Names each copy and its repository, as they were listed. A list file is read one line at a time, and a line of a
    /// copy the set does not hold (it changed kind since the set was read) is passed over.
    pub fn each(&self, f: &mut dyn FnMut(&str, &str)) {
        match &self.source {
            Source::None => {}
            Source::Mem(v) => {
                for (c, r) in v {
                    f(c, r);
                }
            }
            Source::File(file) => {
                let Ok(file) = std::fs::File::open(file) else {
                    return;
                };
                let mut lines = std::io::BufReader::new(file);
                let mut line = String::new();
                while let Ok(n) = lines.read_line(&mut line) {
                    if n == 0 {
                        break;
                    }
                    if let Some(pair) = line.strip_prefix("P\t") {
                        if let Some((copy, repo)) = pair.trim_end_matches('\n').split_once('\t') {
                            if self.contains(copy) {
                                f(copy, repo);
                            }
                        }
                    }
                    line.clear();
                }
            }
        }
    }

    /// Every copy with its repository, held whole: for a test.
    pub fn to_pairs(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        self.each(&mut |c, r| out.push((c.to_string(), r.to_string())));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs() -> Vec<(String, String)> {
        [
            ("/w/g1/c1", "/r/a"),
            ("/w/g1/c2", "/r/b"),
            ("/w/g2/c1", "/r/a"),
        ]
        .map(|(c, r)| (c.to_string(), r.to_string()))
        .into()
    }

    #[test]
    fn a_copy_answers_with_its_repository_and_a_folder_above_it_holds_one() {
        let s = PlainSet::from_pairs(pairs());
        assert_eq!(s.len(), 3);
        assert_eq!(s.repo_of("/w/g1/c2"), Some("/r/b"));
        assert_eq!(s.repo_of("/w/g2/c1"), Some("/r/a"));
        assert_eq!(s.repo_of("/w/g2/c2"), None);
        assert!(s.holds("/w/g1") && s.holds("/w/") && s.holds("/w/g1/c1") && s.holds("/"));
        assert!(!s.holds("/w/g3") && !s.holds("/w/g1/c1/x"));
        let mut got = s.to_pairs();
        got.sort();
        assert_eq!(got, {
            let mut p = pairs();
            p.sort();
            p
        });
    }

    #[test]
    fn a_list_file_lists_only_the_copies_the_set_holds() {
        let file = std::env::temp_dir().join(format!("sj-plainset-{}", std::process::id()));
        std::fs::write(
            &file,
            "T\t1\t2\nR\t/r/a\nP\t/w/g1/c1\t/r/a\nP\t/w/gone\t/r/a\nE\t3\n",
        )
        .unwrap();
        let mut b = PlainBuilder::with_capacity(1);
        b.add("/w/g1/c1", "/r/a");
        let s = b.finish(Some(file.clone()));
        assert_eq!(s.to_pairs(), [("/w/g1/c1".to_string(), "/r/a".to_string())]);
        let _ = std::fs::remove_file(file);
    }
}
