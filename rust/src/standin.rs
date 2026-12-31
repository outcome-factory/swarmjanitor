//! `swarmjanitor api-standin [<socket>]` in the Rust build: a small stand-in for the engine's API (`api.rs`) that
//! serves the example of every read, and the first example of each action, in `docs/api/openapi.json` on the same kind
//! of socket, so a dashboard runs and is tested with no engine there. The same answers as `src/api-standin.mjs`. A read
//! with `since` set to the example's cursor answers `{ changed: false }`; a `limit` out of range gets the contract's
//! error example. It reads nothing but the contract, which the program holds.

use crate::json::{self, Json};
use std::io::{Read, Write};
use std::path::Path;

const CONTRACT: &str = include_str!("../../docs/api/openapi.json");

/// One answer: status, body text, and the `allow` header of a 405.
pub struct Answer {
    pub status: u16,
    pub body: String,
    pub allow: Option<&'static str>,
}

struct Get {
    path: String,
    ok: Json,
    error: Json,
}

struct Post {
    path: String,
    accepted: Option<Json>,
}

pub struct Standin {
    reads: Vec<Get>,
    actions: Vec<Post>,
}

fn example(item: &Json, op: &str, status: &str) -> Option<Json> {
    [
        op,
        "responses",
        status,
        "content",
        "application/json",
        "example",
    ]
    .iter()
    .try_fold(item, |v, k| v.get(k))
    .cloned()
}

fn plain(status: u16, body: String) -> Answer {
    Answer {
        status,
        body,
        allow: None,
    }
}

impl Standin {
    /// The stand-in of the contract text; `None` when it is not a contract.
    pub fn from_contract(text: &str) -> Option<Standin> {
        let spec = json::parse(text)?;
        let Json::Obj(paths) = spec.get("paths")? else {
            return None;
        };
        let mut reads = Vec::new();
        let mut actions = Vec::new();
        for (path, item) in paths {
            if item.get("get").is_some() {
                reads.push(Get {
                    path: path.clone(),
                    ok: example(item, "get", "200")?,
                    error: example(item, "get", "400")?,
                });
            }
            if item.get("post").is_some() {
                actions.push(Post {
                    path: path.clone(),
                    accepted: example(item, "post", "202"),
                });
            }
        }
        Some(Standin { reads, actions })
    }

    pub fn new() -> Standin {
        Standin::from_contract(CONTRACT).expect("the contract is built in")
    }

    /// The answer to one request line's method and target.
    pub fn answer(&self, method: &str, target: &str) -> Answer {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let refuse = |status, code: &str, message: &str, allow| Answer {
            status,
            body: format!("{{\"error\":{{\"code\":\"{code}\",\"message\":\"{message}\"}}}}"),
            allow,
        };
        if let Some(a) = self.actions.iter().find(|a| a.path == path) {
            return match (method, &a.accepted) {
                ("POST", Some(ex)) => plain(202, ex.render()),
                _ => refuse(405, "post-only", "starts a pass: POST", Some("POST")),
            };
        }
        if method != "GET" {
            return refuse(405, "read-only", "reads only: GET", Some("GET"));
        }
        let Some(read) = self.reads.iter().find(|r| r.path == path) else {
            return refuse(404, "not-found", "no such read", None);
        };
        let param = |name: &str| {
            query.split('&').find_map(|kv| {
                let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
                (decode(k) == name).then(|| decode(v))
            })
        };
        // `Number(text)`: a blank is 0; what is no finite number is NaN.
        let number = |s: &str| {
            let t = s.trim();
            if t.is_empty() {
                Some(0.0)
            } else {
                t.parse::<f64>().ok().filter(|n| n.is_finite())
            }
        };
        let whole = |n: Option<f64>| n.filter(|n| n.fract() == 0.0);
        let limit = param("limit");
        if let Some(l) = &limit {
            if !whole(number(l)).is_some_and(|n| (1.0..=200.0).contains(&n)) {
                return plain(400, read.error.render());
            }
        }
        let ok = &read.ok;
        if let (Some(since), Some(Json::Str(cursor))) = (param("since"), ok.get("cursor")) {
            if &since == cursor {
                let mut o = Vec::new();
                for k in ["apiVersion", "cursor"] {
                    o.push((k.to_string(), ok.get(k).cloned().unwrap_or(Json::Null)));
                }
                o.push(("changed".to_string(), Json::Bool(false)));
                return plain(200, Json::Obj(o).render());
            }
        }
        let after = whole(param("after").map_or(Some(0.0), |a| number(&a)));
        let n = limit.and_then(|l| number(&l)).unwrap_or(50.0);
        let (Json::Obj(members), Some(Json::Arr(items)), Some(after)) =
            (ok, ok.get("items"), after.filter(|a| *a >= 0.0))
        else {
            return plain(200, ok.render());
        };
        // A list is cut to the page asked for, as the engine cuts it.
        let (from, to) = (after as usize, (after + n) as usize);
        let page: Vec<Json> = items.iter().skip(from).take(to - from).cloned().collect();
        let next = if to < items.len() {
            Json::Str(to.to_string())
        } else {
            Json::Null
        };
        let mut o = members.clone();
        for (k, v) in [("items", Json::Arr(page)), ("next", next)] {
            match o.iter_mut().find(|(m, _)| m == k) {
                Some(slot) => slot.1 = v,
                None => o.push((k.to_string(), v)),
            }
        }
        plain(200, Json::Obj(o).render())
    }
}

impl Default for Standin {
    fn default() -> Self {
        Standin::new()
    }
}

/// A query part with `%xx` and `+` decoded.
fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if b.len() >= i + 3 && s.is_char_boundary(i + 1) && s.is_char_boundary(i + 3) => {
                match u8::from_str_radix(&s[i + 1..i + 3], 16) {
                    Ok(v) => {
                        out.push(v);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        404 => "Not Found",
        _ => "Method Not Allowed",
    }
}

/// Answers one client: reads its request line and writes the answer.
fn respond(standin: &Standin, mut c: std::os::unix::net::UnixStream) {
    let _ = c.set_read_timeout(Some(std::time::Duration::from_secs(2)));
    let mut head = Vec::new();
    let mut buf = [0u8; 1024];
    while head.len() < 16 * 1024 && !head.windows(4).any(|w| w == b"\r\n\r\n") {
        match c.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => head.extend_from_slice(&buf[..n]),
        }
    }
    let text = String::from_utf8_lossy(&head);
    let mut parts = text.lines().next().unwrap_or("").split(' ');
    let (method, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    if method.is_empty() || !target.starts_with('/') {
        return;
    }
    let a = standin.answer(method, target);
    let allow = a.allow.map_or(String::new(), |v| format!("allow: {v}\r\n"));
    let reply = format!(
        "HTTP/1.1 {} {}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n{allow}connection: close\r\n\r\n{}",
        a.status,
        reason(a.status),
        a.body.len(),
        a.body
    );
    let _ = c.write_all(reply.as_bytes());
}

/// `api-standin`: serves on `file` until a stop signal, then removes the socket and gives 0; 1 when the socket
/// cannot be made.
pub fn serve(file: &Path, out: &mut dyn Write) -> i32 {
    let standin = Standin::new();
    let sock = match crate::sys::apisock::bind_over(file) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("swarmjanitor: the socket cannot be made: {e}");
            return 1;
        }
    };
    crate::sys::stop_on_signals();
    let _ = writeln!(out, "serving the examples of docs/api/openapi.json");
    let _ = out.flush();
    while !crate::sys::stop_asked() {
        if sock.wait(200) {
            while let Some(c) = sock.accept() {
                respond(&standin, c);
            }
        }
    }
    sock.close();
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_read_gets_its_example_and_a_bad_limit_the_error_example() {
        let s = Standin::new();
        assert_eq!(s.answer("GET", "/v1/state").status, 200);
        assert_eq!(s.answer("GET", "/v1/state?limit=0").status, 400);
        assert_eq!(s.answer("GET", "/nope").status, 404);
        assert_eq!(s.answer("POST", "/v1/state").status, 405);
    }
}
