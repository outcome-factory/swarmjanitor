//! A list of strings kept in one buffer: the bytes of every string end to end and the end of each one. A `Vec<String>`
//! of 30,000 paths holds 24 bytes for each `String` and a heap block for each (about 56 bytes a path with the
//! allocator's rounding); this holds the path bytes and 6 bytes each, and its sorted order is one more 4 bytes each.
//!
//! Nothing here grows by doubling: a vector that doubles leaves each buffer it grew out of in the process's footprint
//! (the allocator keeps them), about as much again as the list holds. The bytes lie in blocks of `BYTE_BLOCK` and the
//! numbers in blocks of `NUM_BLOCK`, each block made whole once and never moved; only the first block of each grows,
//! and it stops at the size of one block.

/// Bytes one block of string bytes can span, and the most bytes the first block holds. A string never crosses a block, so
/// a string is at most `FIRST_BYTES` bytes long.
const BYTE_BLOCK: usize = 1 << 16;
const FIRST_BYTES: usize = 1 << 16;
/// Numbers in one block of starts or lengths after the first block, and in the first block.
const NUM_BLOCK: usize = 8192;
const FIRST_NUMS: usize = 8192;

/// A column that grows by whole blocks that are never copied. The first block grows as a vector does, up to
/// `FIRST_NUMS`; every later block is made at its full size.
#[derive(Debug, Default, Clone)]
struct Blocks<T> {
    blocks: Vec<Vec<T>>,
    len: usize,
}

impl<T: Copy> Blocks<T> {
    fn push(&mut self, v: T) {
        let full = |b: &Vec<T>, first: bool| b.len() == if first { FIRST_NUMS } else { NUM_BLOCK };
        if self
            .blocks
            .last()
            .is_none_or(|b| full(b, self.blocks.len() == 1))
        {
            self.blocks
                .push(Vec::with_capacity(if self.blocks.is_empty() {
                    0
                } else {
                    NUM_BLOCK
                }));
        }
        if let Some(b) = self.blocks.last_mut() {
            b.push(v);
        }
        self.len += 1;
    }

    fn get(&self, i: usize) -> T {
        if i < FIRST_NUMS {
            self.blocks[0][i]
        } else {
            let j = i - FIRST_NUMS;
            self.blocks[1 + j / NUM_BLOCK][j % NUM_BLOCK]
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct Packed {
    bytes: Vec<Vec<u8>>,
    /// Where each string starts: its block number times `BYTE_BLOCK`, plus its place in the block.
    starts: Blocks<u32>,
    lens: Blocks<u16>,
    /// Indexes in the order of the strings; empty until `sort`.
    order: Vec<u32>,
}

impl Packed {
    pub fn push(&mut self, s: &str) {
        let b = s.as_bytes();
        let len = b.len().min(FIRST_BYTES - 1);
        let limit = |first: bool| if first { FIRST_BYTES } else { BYTE_BLOCK };
        if self
            .bytes
            .last()
            .is_none_or(|l| l.len() + len > limit(self.bytes.len() == 1))
        {
            self.bytes
                .push(Vec::with_capacity(if self.bytes.is_empty() {
                    0
                } else {
                    BYTE_BLOCK
                }));
        }
        let at = (self.bytes.len() - 1) * BYTE_BLOCK + self.bytes.last().map_or(0, Vec::len);
        if let Some(l) = self.bytes.last_mut() {
            l.extend_from_slice(&b[..len]);
        }
        self.starts.push(at as u32);
        self.lens.push(len as u16);
    }

    pub fn len(&self) -> usize {
        self.starts.len
    }

    pub fn is_empty(&self) -> bool {
        self.starts.len == 0
    }

    /// String number `i`, in the order it was pushed.
    pub fn get(&self, i: usize) -> &str {
        let at = self.starts.get(i) as usize;
        let len = self.lens.get(i) as usize;
        let block = &self.bytes[at / BYTE_BLOCK];
        std::str::from_utf8(&block[at % BYTE_BLOCK..at % BYTE_BLOCK + len]).unwrap_or("")
    }

    /// Orders the strings by their bytes. `sorted` and `find` read this order; `get` still reads push order.
    pub fn sort(&mut self) {
        // The list is whole now: give back the room the last blocks hold past what they use.
        if let Some(l) = self.bytes.last_mut() {
            l.shrink_to_fit();
        }
        if let Some(b) = self.starts.blocks.last_mut() {
            b.shrink_to_fit();
        }
        if let Some(b) = self.lens.blocks.last_mut() {
            b.shrink_to_fit();
        }
        let mut order: Vec<u32> = (0..self.len() as u32).collect();
        order.sort_unstable_by(|a, b| self.get(*a as usize).cmp(self.get(*b as usize)));
        self.order = order;
    }

    /// Number (in push order) of the string equal to `s`; needs `sort` first.
    pub fn find(&self, s: &str) -> Option<usize> {
        self.order
            .binary_search_by(|i| self.get(*i as usize).cmp(s))
            .ok()
            .map(|p| self.order[p] as usize)
    }

    /// The strings in sorted order; needs `sort` first.
    pub fn sorted(&self) -> impl Iterator<Item = &str> + '_ {
        self.order.iter().map(|i| self.get(*i as usize))
    }
}

impl FromIterator<String> for Packed {
    fn from_iter<I: IntoIterator<Item = String>>(it: I) -> Packed {
        let mut p = Packed::default();
        for s in it {
            p.push(&s);
        }
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_wider_than_one_block_reads_back_whole() {
        let mut p = Packed::default();
        let all: Vec<String> = (0..30000)
            .map(|i| format!("dir-{i:05}-{}", "z".repeat(i % 90)))
            .collect();
        for s in &all {
            p.push(s);
        }
        p.sort();
        for (i, s) in all.iter().enumerate() {
            assert_eq!(p.get(i), s);
        }
        assert_eq!(p.find(&all[29999]), Some(29999));
        assert_eq!(p.sorted().next(), Some(all[0].as_str()));
    }

    #[test]
    fn sorts_finds_and_keeps_push_order() {
        let mut p = Packed::default();
        for s in ["/r/b", "/r/a", "", "/r/c"] {
            p.push(s);
        }
        p.sort();
        assert_eq!(p.get(0), "/r/b");
        assert_eq!(
            p.sorted().collect::<Vec<_>>(),
            vec!["", "/r/a", "/r/b", "/r/c"]
        );
        assert_eq!(p.find("/r/a"), Some(1));
        assert_eq!(p.find("/r/z"), None);
    }
}
