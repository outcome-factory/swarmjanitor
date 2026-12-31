//! The error-ticket pass, in Rust: each new Swarm Janitor error class in PostHog opens one fix ticket on Linear under
//! the parent outcome, and a class that has a ticket is not filed again. It is the same pass as the old Node job
//! (`ops/error-tickets.mjs`), with one more rule: a parent outcome that is closed gets no ticket, and the pass says so.
//! It runs on the maintainer's machine from the `errtickets` program and holds no key: the caller gives both.
//! The network goes through a `Transport`, so a test feeds it fake answers; the real one is `curl`, started by the
//! `errtickets` program (this library starts no program).

use crate::cli::parse_iso;
use crate::json::{parse, Json};
use crate::log::{iso, now_ms};
use std::collections::HashMap;

pub const POSTHOG_URL: &str = "https://us.posthog.com/api/projects/673207/query/";
pub const LINEAR_URL: &str = "https://api.linear.app/graphql";
pub const LABEL: &str = "dev.swarmjanitor.error-tickets";
/// The open outcome of nit fixes the tickets go under when the caller names none.
pub const DEFAULT_PARENT: &str = "OSS-8589";
/// The most tickets one pass files: the write key is public, so anyone can post made-up classes.
pub const MAX_FILED_PER_PASS: usize = 5;
const HOUR_MS: i64 = 3_600_000;
const TRIES: u32 = 3;
const PRODUCT: &str = "swarmjanitor";

const PLACES: [&str; 13] = [
    "fast-loop",
    "slow-loop",
    "verdict",
    "guard-fseventsd",
    "guard-spotlight",
    "guard-services",
    "probe",
    "relief",
    "report",
    "error-tickets",
    "canary",
    "update",
    "engine",
];
const NAMES: [&str; 15] = [
    "Error",
    "TypeError",
    "RangeError",
    "SyntaxError",
    "ReferenceError",
    "AbortError",
    "TimeoutError",
    "Exited",
    "NotLoaded",
    "PassFailed",
    "Stale",
    "Refused",
    "FetchFailed",
    "RollbackFailed",
    "Rollback",
];
/// The Node ERR_ codes the engine can emit; any other ERR_ name is made up.
const NODE_CODES: [&str; 8] = [
    "ERR_INVALID_ARG_TYPE",
    "ERR_INVALID_ARG_VALUE",
    "ERR_OUT_OF_RANGE",
    "ERR_UNHANDLED_ERROR",
    "ERR_STREAM_PREMATURE_CLOSE",
    "ERR_FS_EISDIR",
    "ERR_CHILD_PROCESS_STDIO_MAXBUFFER",
    "ERR_SOCKET_CLOSED",
];
/// The error numbers of macOS, by name: an E-code kind outside this list is made up.
const ERRNO: &[&str] = &[
    "E2BIG",
    "EACCES",
    "EADDRINUSE",
    "EADDRNOTAVAIL",
    "EAFNOSUPPORT",
    "EAGAIN",
    "EALREADY",
    "EBADF",
    "EBADMSG",
    "EBUSY",
    "ECANCELED",
    "ECHILD",
    "ECONNABORTED",
    "ECONNREFUSED",
    "ECONNRESET",
    "EDEADLK",
    "EDESTADDRREQ",
    "EDOM",
    "EDQUOT",
    "EEXIST",
    "EFAULT",
    "EFBIG",
    "EHOSTUNREACH",
    "EIDRM",
    "EILSEQ",
    "EINPROGRESS",
    "EINTR",
    "EINVAL",
    "EIO",
    "EISCONN",
    "EISDIR",
    "ELOOP",
    "EMFILE",
    "EMLINK",
    "EMSGSIZE",
    "EMULTIHOP",
    "ENAMETOOLONG",
    "ENETDOWN",
    "ENETRESET",
    "ENETUNREACH",
    "ENFILE",
    "ENOBUFS",
    "ENODATA",
    "ENODEV",
    "ENOENT",
    "ENOEXEC",
    "ENOLCK",
    "ENOLINK",
    "ENOMEM",
    "ENOMSG",
    "ENOPROTOOPT",
    "ENOSPC",
    "ENOSR",
    "ENOSTR",
    "ENOSYS",
    "ENOTCONN",
    "ENOTDIR",
    "ENOTEMPTY",
    "ENOTSOCK",
    "ENOTSUP",
    "ENOTTY",
    "ENXIO",
    "EOPNOTSUPP",
    "EOVERFLOW",
    "EPERM",
    "EPIPE",
    "EPROTO",
    "EPROTONOSUPPORT",
    "EPROTOTYPE",
    "ERANGE",
    "EROFS",
    "ESPIPE",
    "ESRCH",
    "ESTALE",
    "ETIME",
    "ETIMEDOUT",
    "ETXTBSY",
    "EWOULDBLOCK",
    "EXDEV",
];

fn code_shape(kind: &str) -> bool {
    let ok = |s: &str, min: usize, max: usize| {
        (min..=max).contains(&s.len())
            && s.bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
    };
    if let Some(rest) = kind.strip_prefix("ERR_") {
        rest.bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
            && (2..=60).contains(&rest.len())
    } else if let Some(rest) = kind.strip_prefix('E') {
        ok(rest, 2, 20)
    } else {
        false
    }
}

/// True for a value of the `<place>:<kind>` shape the engine makes, and nothing else.
pub fn is_class(v: &str) -> bool {
    match v.split_once(':') {
        Some((place, kind)) => {
            PLACES.contains(&place) && (NAMES.contains(&kind) || code_shape(kind))
        }
        None => false,
    }
}

/// A class is real only when an E-code kind is an errno name of this platform and an ERR_ kind is a listed Node code.
pub fn real_class(c: &str) -> bool {
    if !is_class(c) {
        return false;
    }
    let kind = &c[c.find(':').unwrap_or(0) + 1..];
    if kind.starts_with("ERR_") {
        NODE_CODES.contains(&kind)
    } else if kind.len() > 1
        && kind.starts_with('E')
        && kind
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
    {
        ERRNO.contains(&kind)
    } else {
        true
    }
}

pub fn marker(cls: &str) -> String {
    format!("[sj-error {cls}]")
}

/// The class in a ticket title's `[sj-error <class>]` marker.
fn marker_class(title: &str) -> Option<&str> {
    let a = title.find("[sj-error ")? + "[sj-error ".len();
    let rest = &title[a..];
    let z = rest.find(']')?;
    let c = &rest[..z];
    (!c.is_empty() && !c.contains(char::is_whitespace)).then_some(c)
}

/// A time as PostHog and Linear write it (a `Z` or an offset, any fraction), in milliseconds since the epoch.
pub fn parse_time(s: &str) -> Option<i64> {
    if let Some(ms) = parse_iso(s) {
        return Some(ms);
    }
    let (body, off) = if let Some(b) = s.strip_suffix("+00:00") {
        (b, 0)
    } else if s.len() > 6
        && matches!(s.as_bytes()[s.len() - 6], b'+' | b'-')
        && s.as_bytes()[s.len() - 3] == b':'
    {
        let sign = if s.as_bytes()[s.len() - 6] == b'-' {
            -1
        } else {
            1
        };
        let h: i64 = s.get(s.len() - 5..s.len() - 3)?.parse().ok()?;
        let m: i64 = s.get(s.len() - 2..)?.parse().ok()?;
        (&s[..s.len() - 6], sign * (h * 60 + m) * 60_000)
    } else {
        (s, 0)
    };
    let (body, off) = (body.replace(' ', "T"), off);
    parse_iso(&format!("{body}Z")).map(|ms| ms - off)
}

pub struct Reply {
    pub status: u16,
    pub body: String,
}

/// One HTTPS POST. `auth` is the whole authorization header value; `timeout_s` bounds the call.
pub trait Transport {
    fn post(&self, url: &str, auth: &str, body: &str, timeout_s: u32) -> Result<Reply, String>;
}

/// POST with a bounded retry. `safe` false (a Linear mutation) retries only a 429, which ran nothing, never a 5xx or a
/// dropped connection, which may have made the ticket already.
fn post_retry(
    t: &dyn Transport,
    sleep: &dyn Fn(u64),
    url: &str,
    auth: &str,
    body: &str,
    timeout_s: u32,
    safe: bool,
) -> Result<Reply, String> {
    let mut i = 1;
    loop {
        match t.post(url, auth, body, timeout_s) {
            Err(e) => {
                if !safe || i >= TRIES {
                    return Err(e);
                }
            }
            Ok(r) => {
                let again = if safe {
                    r.status == 429 || r.status >= 500
                } else {
                    r.status == 429
                };
                if i >= TRIES || !again {
                    return Ok(r);
                }
            }
        }
        sleep(1000 * u64::from(i));
        i += 1;
    }
}

fn jstr(s: &str) -> String {
    Json::Str(s.to_string()).render()
}

/// One Linear GraphQL call; an error never carries the key.
fn linear(
    t: &dyn Transport,
    sleep: &dyn Fn(u64),
    key: &str,
    query: &str,
    variables: &str,
) -> Result<Json, String> {
    let body = format!("{{\"query\":{},\"variables\":{variables}}}", jstr(query));
    let safe = !query.trim_start().starts_with("mutation");
    for i in 1.. {
        let r = post_retry(t, sleep, LINEAR_URL, key, &body, 30, safe)?;
        let parsed = parse(&r.body).unwrap_or(Json::Null);
        let errors = parsed.get("errors").map(Json::arr).unwrap_or(&[]);
        // Linear answers a rate limit with HTTP 400 and a RATELIMITED error, not 429; it ran nothing, so any call retries it.
        let limited = errors.iter().any(|e| {
            e.get("extensions")
                .and_then(|x| x.get("code"))
                .and_then(Json::as_str)
                == Some("RATELIMITED")
        });
        if limited && i < TRIES {
            sleep(1000 * u64::from(i));
            continue;
        }
        if !(200..300).contains(&r.status) || !errors.is_empty() {
            let msg = errors
                .first()
                .and_then(|e| e.get("message"))
                .and_then(Json::as_str)
                .unwrap_or("");
            return Err(format!("Linear call failed: {} {msg}", r.status)
                .trim()
                .to_string());
        }
        return Ok(parsed.get("data").cloned().unwrap_or(Json::Null));
    }
    unreachable!()
}

/// An error class that PostHog saw: when it was first and last seen, in milliseconds.
#[derive(Debug, Clone, PartialEq)]
pub struct Seen {
    pub cls: String,
    pub first: i64,
    pub last: i64,
}

fn error_classes(t: &dyn Transport, sleep: &dyn Fn(u64), key: &str) -> Result<Vec<Seen>, String> {
    let query = format!(
        "select properties.error_class as c, min(timestamp) as first, max(timestamp) as last from events where event = '$exception' and properties.product = '{PRODUCT}' and timestamp > now() - interval 30 day group by c order by first"
    );
    // force_blocking: without it PostHog can answer from a cache up to an hour old and miss a new class.
    let body = format!(
        "{{\"query\":{{\"kind\":\"HogQLQuery\",\"query\":{}}},\"refresh\":\"force_blocking\"}}",
        jstr(&query)
    );
    let r = post_retry(
        t,
        sleep,
        POSTHOG_URL,
        &format!("Bearer {key}"),
        &body,
        60,
        true,
    )?;
    if !(200..300).contains(&r.status) {
        return Err(format!("PostHog query failed: {}", r.status));
    }
    let parsed = parse(&r.body).unwrap_or(Json::Null);
    let mut out = Vec::new();
    for row in parsed.get("results").map(Json::arr).unwrap_or(&[]) {
        let cells = row.arr();
        let (Some(cls), Some(first)) = (
            cells.first().and_then(Json::as_str),
            cells.get(1).and_then(Json::as_str),
        ) else {
            continue;
        };
        let Some(first) = parse_time(first) else {
            continue;
        };
        if !real_class(cls) {
            continue;
        }
        let last = cells
            .get(2)
            .and_then(Json::as_str)
            .and_then(parse_time)
            .unwrap_or(first);
        out.push(Seen {
            cls: cls.to_string(),
            first,
            last,
        });
    }
    Ok(out)
}

struct Parent {
    id: String,
    team_id: String,
    label_ids: Vec<String>,
    state_id: Option<String>,
    closed: bool,
}

fn parent_of(
    t: &dyn Transport,
    sleep: &dyn Fn(u64),
    key: &str,
    parent: &str,
) -> Result<Parent, String> {
    let data = linear(
        t,
        sleep,
        key,
        "query($id: String!) { issue(id: $id) { id state { type } team { id states(filter: { type: { eq: \"unstarted\" } }) { nodes { id position } } } labels { nodes { id } } } }",
        &format!("{{\"id\":{}}}", jstr(parent)),
    )?;
    let issue = data
        .get("issue")
        .filter(|i| i.is_object())
        .ok_or("The parent ticket was not found")?;
    let team = issue.get("team").ok_or("The parent ticket has no team")?;
    let mut states: Vec<(f64, String)> = team
        .get("states")
        .and_then(|s| s.get("nodes"))
        .map(Json::arr)
        .unwrap_or(&[])
        .iter()
        .filter_map(|n| {
            Some((
                n.get("position")?.as_f64()?,
                n.get("id")?.as_str()?.to_string(),
            ))
        })
        .collect();
    states.sort_by(|a, b| a.0.total_cmp(&b.0));
    let closed = matches!(
        issue
            .get("state")
            .and_then(|s| s.get("type"))
            .and_then(Json::as_str),
        Some("completed" | "canceled")
    );
    Ok(Parent {
        id: issue
            .get("id")
            .and_then(Json::as_str)
            .unwrap_or("")
            .to_string(),
        team_id: team
            .get("id")
            .and_then(Json::as_str)
            .unwrap_or("")
            .to_string(),
        label_ids: issue
            .get("labels")
            .and_then(|l| l.get("nodes"))
            .map(Json::arr)
            .unwrap_or(&[])
            .iter()
            .filter_map(|l| l.get("id").and_then(Json::as_str).map(str::to_string))
            .collect(),
        state_id: states.into_iter().next().map(|s| s.1),
        closed,
    })
}

/// Every class that has a ticket, in any state, archived too: class -> when its tickets stop covering it (`i64::MAX`
/// for an open or canceled ticket; a completed one covers only what was last seen before it was completed).
fn ticketed_classes(
    t: &dyn Transport,
    sleep: &dyn Fn(u64),
    key: &str,
) -> Result<HashMap<String, i64>, String> {
    let mut found: HashMap<String, i64> = HashMap::new();
    let mut after = Json::Null;
    for page in 0..20 {
        let data = linear(
            t,
            sleep,
            key,
            "query($after: String) { issues(first: 250, after: $after, includeArchived: true, filter: { title: { contains: \"[sj-error \" } }) { nodes { title completedAt } pageInfo { hasNextPage endCursor } } }",
            &format!("{{\"after\":{}}}", after.render()),
        )?;
        let issues = data.get("issues").ok_or("Linear gave no issues")?;
        for n in issues.get("nodes").map(Json::arr).unwrap_or(&[]) {
            let Some(cls) = n.get("title").and_then(Json::as_str).and_then(marker_class) else {
                continue;
            };
            let until = n
                .get("completedAt")
                .and_then(Json::as_str)
                .and_then(parse_time)
                .unwrap_or(i64::MAX);
            let e = found.entry(cls.to_string()).or_insert(i64::MIN);
            *e = (*e).max(until);
        }
        let info = issues.get("pageInfo");
        if !info
            .and_then(|p| p.get("hasNextPage"))
            .is_some_and(Json::is_true)
        {
            break;
        }
        if page == 19 {
            return Err("The ticket read is cut: page 20 has a next page".into());
        }
        after = info
            .and_then(|p| p.get("endCursor"))
            .cloned()
            .unwrap_or(Json::Null);
    }
    Ok(found)
}

fn description(cls: &str) -> String {
    let (place, kind) = cls.split_once(':').unwrap_or((cls, ""));
    [
        format!("Swarm Janitor sent a new error class to PostHog: `{cls}`."),
        String::new(),
        format!("Find where `{place}` fails with `{kind}`, fix the cause, and add a test that makes this error and shows it handled."),
        String::new(),
        "Filed by the hourly error-ticket job. The class marker in the title stops a second ticket.".to_string(),
    ]
    .join("\n")
}

/// What one pass did. `parent_closed` is true when the parent outcome is closed: nothing was filed under it.
#[derive(Debug, Default, PartialEq)]
pub struct PassResult {
    pub classes: usize,
    pub ticketed: usize,
    pub filed: Vec<String>,
    pub failed: usize,
    pub reason: Option<String>,
    pub unticketed_over_hour: usize,
    pub parent_closed: bool,
}

impl PassResult {
    /// The one log line a pass prints.
    pub fn line(&self, at_ms: i64, parent: &str) -> String {
        let filed: Vec<String> = self.filed.iter().map(|f| jstr(f)).collect();
        let mut s = format!(
            "{{\"at\":\"{}\",\"classes\":{},\"ticketed\":{},\"filed\":[{}],\"failed\":{}",
            iso(at_ms),
            self.classes,
            self.ticketed,
            filed.join(","),
            self.failed
        );
        if let Some(r) = &self.reason {
            s.push_str(&format!(",\"reason\":{}", jstr(r)));
        }
        s.push_str(&format!(
            ",\"unticketedOverHour\":{}",
            self.unticketed_over_hour
        ));
        if self.parent_closed {
            s.push_str(&format!(
                ",\"parentClosed\":true,\"note\":{}",
                jstr(&format!(
                    "the parent outcome {parent} is closed: nothing is filed under it"
                ))
            ));
        }
        s.push('}');
        s
    }
}

pub struct Keys<'a> {
    pub posthog: &'a str,
    pub linear: &'a str,
}

/// One pass. `unticketed_over_hour` counts classes first seen over an hour ago that still have no ticket after the pass.
pub fn pass(
    t: &dyn Transport,
    sleep: &dyn Fn(u64),
    keys: &Keys,
    parent: &str,
    now: i64,
    dry_run: bool,
) -> Result<PassResult, String> {
    let classes = error_classes(t, sleep, keys.posthog)?;
    let mut ticketed = ticketed_classes(t, sleep, keys.linear)?;
    let covered =
        |s: &Seen, tk: &HashMap<String, i64>| tk.get(&s.cls).copied().unwrap_or(i64::MIN) >= s.last;
    let fresh: Vec<&Seen> = classes.iter().filter(|c| !covered(c, &ticketed)).collect();
    let mut out = PassResult {
        classes: classes.len(),
        ticketed: classes.len() - fresh.len(),
        ..Default::default()
    };
    if !fresh.is_empty() && !dry_run {
        let p = parent_of(t, sleep, keys.linear, parent)?;
        if p.closed {
            out.parent_closed = true;
        } else {
            for s in fresh.iter().take(MAX_FILED_PER_PASS) {
                let labels: Vec<String> = p.label_ids.iter().map(|l| jstr(l)).collect();
                let state = p
                    .state_id
                    .as_deref()
                    .map(jstr)
                    .unwrap_or_else(|| "null".into());
                let vars = format!(
                    "{{\"i\":{{\"teamId\":{},\"parentId\":{},\"stateId\":{state},\"labelIds\":[{}],\"title\":{},\"description\":{}}}}}",
                    jstr(&p.team_id),
                    jstr(&p.id),
                    labels.join(","),
                    jstr(&format!("Fix the Swarm Janitor error {}", marker(&s.cls))),
                    jstr(&description(&s.cls))
                );
                let made = linear(
                    t,
                    sleep,
                    keys.linear,
                    "mutation($i: IssueCreateInput!) { issueCreate(input: $i) { success issue { identifier } } }",
                    &vars,
                )
                .and_then(|d| {
                    let c = d.get("issueCreate").ok_or("not created")?;
                    if !c.get("success").is_some_and(Json::is_true) {
                        return Err("not created".to_string());
                    }
                    Ok(c.get("issue").and_then(|i| i.get("identifier")).and_then(Json::as_str).unwrap_or("").to_string())
                });
                match made {
                    Ok(id) => {
                        out.filed.push(id);
                        ticketed.insert(s.cls.clone(), i64::MAX);
                    }
                    Err(e) => {
                        out.failed += 1;
                        out.reason.get_or_insert(e);
                    }
                }
            }
        }
    }
    out.unticketed_over_hour = classes
        .iter()
        .filter(|c| !covered(c, &ticketed) && now - c.first > HOUR_MS)
        .count();
    Ok(out)
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn sh(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// The launchd agent: a pass at load and every hour, through a login shell so `op` finds its sign-in. It runs the Rust
/// program itself, so no Node is on its path.
pub fn plist(
    program: &str,
    parent: &str,
    posthog_key_ref: &str,
    linear_key_file: &str,
    log_file: &str,
    env: Option<&str>,
) -> Result<String, String> {
    let env_block = match env {
        None => String::new(),
        Some(e) => {
            let (n, v) = e
                .split_once('=')
                .filter(|(n, _)| {
                    !n.is_empty()
                        && !n.starts_with(|c: char| c.is_ascii_digit())
                        && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                })
                .ok_or("--env takes NAME=value")?;
            format!(
                "\t<key>EnvironmentVariables</key><dict><key>{}</key><string>{}</string></dict>\n",
                xml(n),
                xml(v)
            )
        }
    };
    let line = format!(
        "exec {} run --parent {} --posthog-key-ref {} --linear-key-file {}",
        sh(program),
        sh(parent),
        sh(posthog_key_ref),
        sh(linear_key_file)
    );
    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n\t<key>Label</key><string>{LABEL}</string>\n\t<key>ProgramArguments</key>\n\t<array><string>/bin/zsh</string><string>-lc</string><string>{}</string></array>\n{env_block}\t<key>RunAtLoad</key><true/>\n\t<key>StartInterval</key><integer>3600</integer>\n\t<key>StandardOutPath</key><string>{}</string>\n\t<key>StandardErrorPath</key><string>{}</string>\n</dict>\n</plist>\n",
        xml(&line),
        xml(log_file),
        xml(log_file)
    ))
}

/// The time now, for the program.
pub fn now() -> i64 {
    now_ms()
}
