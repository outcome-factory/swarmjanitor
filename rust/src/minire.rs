//! A small pattern matcher for `src/makers.json` (docs/rust.md allows no `regex`). It reads the subset those patterns
//! use and tests like a case-insensitive JavaScript `RegExp.test`: a match anywhere in the text. Supported: literals,
//! `.`, `\` escapes (`\d` and `\.`-style), classes with ranges and `^`, groups with `|`, `?` `*` `+` `{n}` and the
//! anchors `^` `$`. A pattern it cannot read never matches. Matching backtracks and is meant for short paths.

#[derive(Debug, Clone)]
enum Node {
    Char(char),
    Any,
    Class(bool, Vec<(char, char)>),
    Start,
    End,
    Group(Vec<Vec<Node>>),
    Rep(Box<Node>, usize, usize),
}

pub struct Pattern {
    alts: Vec<Vec<Node>>,
}

struct Parser<'a> {
    c: &'a [char],
    i: usize,
}

impl Parser<'_> {
    fn alts(&mut self) -> Option<Vec<Vec<Node>>> {
        let mut alts = vec![Vec::new()];
        while let Some(&ch) = self.c.get(self.i) {
            match ch {
                ')' => break,
                '|' => {
                    self.i += 1;
                    alts.push(Vec::new());
                }
                _ => {
                    let atom = self.atom()?;
                    let node = self.quantify(atom)?;
                    alts.last_mut()?.push(node);
                }
            }
        }
        Some(alts)
    }

    fn atom(&mut self) -> Option<Node> {
        let ch = self.c[self.i];
        self.i += 1;
        Some(match ch {
            '.' => Node::Any,
            '^' => Node::Start,
            '$' => Node::End,
            '(' => {
                let alts = self.alts()?;
                if self.c.get(self.i) != Some(&')') {
                    return None;
                }
                self.i += 1;
                Node::Group(alts)
            }
            '[' => self.class()?,
            '\\' => {
                let e = *self.c.get(self.i)?;
                self.i += 1;
                if e == 'd' {
                    Node::Class(false, vec![('0', '9')])
                } else {
                    Node::Char(e.to_ascii_lowercase())
                }
            }
            '*' | '+' | '?' | '{' | ')' => return None,
            c => Node::Char(c.to_ascii_lowercase()),
        })
    }

    fn class(&mut self) -> Option<Node> {
        let neg = self.c.get(self.i) == Some(&'^');
        if neg {
            self.i += 1;
        }
        let mut items: Vec<(char, char)> = Vec::new();
        loop {
            let mut ch = *self.c.get(self.i)?;
            self.i += 1;
            if ch == ']' {
                break;
            }
            if ch == '\\' {
                ch = *self.c.get(self.i)?;
                self.i += 1;
            }
            let lo = ch.to_ascii_lowercase();
            let is_range = self.c.get(self.i) == Some(&'-')
                && self.c.get(self.i + 1).is_some_and(|n| *n != ']');
            if is_range {
                let hi = self.c[self.i + 1].to_ascii_lowercase();
                self.i += 2;
                items.push((lo, hi));
            } else {
                items.push((lo, lo));
            }
        }
        Some(Node::Class(neg, items))
    }

    fn quantify(&mut self, atom: Node) -> Option<Node> {
        let (min, max) = match self.c.get(self.i) {
            Some('?') => (0, 1),
            Some('*') => (0, usize::MAX),
            Some('+') => (1, usize::MAX),
            Some('{') => {
                let end = self.c[self.i..].iter().position(|c| *c == '}')? + self.i;
                let body: String = self.c[self.i + 1..end].iter().collect();
                self.i = end;
                let n: usize = body.parse().ok()?;
                (n, n)
            }
            _ => return Some(atom),
        };
        self.i += 1;
        Some(Node::Rep(Box::new(atom), min, max))
    }
}

type Cont<'a> = &'a mut dyn FnMut(usize) -> bool;

fn one(node: &Node, text: &[char], pos: usize, k: Cont) -> bool {
    match node {
        Node::Char(c) => text.get(pos).is_some_and(|t| t == c) && k(pos + 1),
        Node::Any => pos < text.len() && text[pos] != '\n' && k(pos + 1),
        Node::Class(neg, items) => {
            text.get(pos)
                .is_some_and(|t| items.iter().any(|(a, b)| a <= t && t <= b) != *neg)
                && k(pos + 1)
        }
        Node::Start => pos == 0 && k(pos),
        Node::End => pos == text.len() && k(pos),
        Node::Group(alts) => alts.iter().any(|a| seq(a, text, pos, k)),
        Node::Rep(inner, min, max) => rep(inner, *min, *max, 0, text, pos, k),
    }
}

fn rep(inner: &Node, min: usize, max: usize, n: usize, text: &[char], pos: usize, k: Cont) -> bool {
    if n < max {
        let more = one(inner, text, pos, &mut |p| {
            p != pos && rep(inner, min, max, n + 1, text, p, k)
        });
        if more {
            return true;
        }
    }
    n >= min && k(pos)
}

fn seq(nodes: &[Node], text: &[char], pos: usize, k: Cont) -> bool {
    match nodes.split_first() {
        None => k(pos),
        Some((first, rest)) => one(first, text, pos, &mut |p| seq(rest, text, p, k)),
    }
}

impl Pattern {
    /// Reads `pattern`; `None` when it uses more than the supported subset.
    pub fn new(pattern: &str) -> Option<Pattern> {
        let chars: Vec<char> = pattern.chars().collect();
        let mut p = Parser { c: &chars, i: 0 };
        let alts = p.alts()?;
        (p.i == chars.len()).then_some(Pattern { alts })
    }

    /// True when the pattern matches anywhere in `text`, ignoring ASCII case.
    pub fn test(&self, text: &str) -> bool {
        let t: Vec<char> = text.chars().map(|c| c.to_ascii_lowercase()).collect();
        (0..=t.len()).any(|s| self.alts.iter().any(|a| seq(a, &t, s, &mut |_| true)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is(p: &str, t: &str) -> bool {
        Pattern::new(p).unwrap().test(t)
    }

    #[test]
    fn matches_the_shapes_makers_json_uses() {
        assert!(is(r"/node_modules(/|$)", "/a/node_modules"));
        assert!(is(r"/node_modules(/|$)", "/a/Node_Modules/x"));
        assert!(!is(r"/node_modules(/|$)", "/a/node_modules2"));
        assert!(is(r"/of-[^/]+(/|$)", "/tmp/of-abc/x"));
        assert!(!is(r"/of-[^/]+(/|$)", "/tmp/of-/x"));
        assert!(is(
            r"/devices/[0-9a-f-]{36}/",
            "/devices/12345678-1234-1234-1234-123456789abc/x"
        ));
        assert!(is(r"(^|/)python[0-9.]*( |$)", "/usr/bin/python3.11 -m x"));
        assert!(is(
            r"chrome[ -]for[ -]testing|google chrome",
            "/x/Chrome for Testing/y"
        ));
        assert!(is(r"/\.cache/pip|(^|/)pip[0-9.]*( |$)", "/h/.cache/pip/x"));
        assert!(!is(r"(^|/)go( |$)", "/h/gone"));
        assert!(Pattern::new("(a").is_none());
    }
}
