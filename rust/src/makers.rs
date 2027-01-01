//! Who made an item the engine clears: the port of `src/makers.mjs`, read from the same `src/makers.json`. The act
//! line's `maker` is `{ app, company, type, source, agent, session }`, each `unknown` when nothing shows it. The Rust
//! judge carries no owner reader name yet, so a folder's agent and session come from its rule and path alone, as in
//! Node when its verdict names no reader.

use crate::json::{self, Json};
use crate::minire::Pattern;
use std::path::Path;
use std::sync::OnceLock;

const DATA: &str = include_str!("../../src/makers.json");
pub const UNKNOWN: &str = "unknown";
const OTHER_TOOL: &str = "other tool";
const SHARED: &str = "shared";
const NAMED_BY_FOLDER: [&str; 2] = ["worktrees", "session-scratch"];
const BOARD_RULES: [&str; 3] = [
    "finished-board-runs",
    "listed-run-folders",
    "closed-ticket-folders",
];
const UNNAMED_KINDS: [&str; 5] = [
    "no-rule-folder",
    "uv-cache-entries",
    "temp-clones",
    "private-tmp-folders",
    "temp-entries",
];
const SHARED_KINDS: [&str; 6] = [
    "chrome-copies",
    "playwright-browsers",
    "rebuildable-folders",
    "dev-caches",
    "module-caches",
    "idle-node-modules",
];

#[derive(Debug, Clone, PartialEq)]
pub struct Maker {
    pub app: String,
    pub company: String,
    pub kind: String,
    pub source: String,
    pub agent: String,
    pub session: String,
}

impl Maker {
    /// The object as the act line writes it, in Node's key order.
    pub fn render(&self) -> String {
        crate::log::Obj::new()
            .str("app", &self.app)
            .str("company", &self.company)
            .str("type", &self.kind)
            .str("source", &self.source)
            .str("agent", &self.agent)
            .str("session", &self.session)
            .build()
    }
}

struct App {
    rule: Option<String>,
    re: Option<Pattern>,
    app: String,
    company: String,
    fallback: bool,
}

struct Data {
    types: Json,
    apps: Vec<App>,
    /// The owner readers: name, app and company.
    readers: Vec<(String, String, String)>,
}

fn data() -> &'static Data {
    static D: OnceLock<Data> = OnceLock::new();
    D.get_or_init(|| {
        let j = json::parse(DATA).unwrap_or(Json::Null);
        let text = |e: &Json, k: &str| e.get(k).and_then(Json::as_str).map(str::to_string);
        let apps = j
            .get("apps")
            .map(Json::arr)
            .unwrap_or(&[])
            .iter()
            .map(|e| App {
                rule: text(e, "rule"),
                re: text(e, "match").and_then(|m| Pattern::new(&m)),
                app: text(e, "app").unwrap_or_else(|| UNKNOWN.into()),
                company: text(e, "company").unwrap_or_else(|| UNKNOWN.into()),
                fallback: e.get("fallback").is_some_and(Json::is_true),
            })
            .collect();
        let readers = match j.get("readers") {
            Some(Json::Obj(by)) => by
                .iter()
                .map(|(k, e)| {
                    (
                        k.clone(),
                        text(e, "app").unwrap_or_else(|| UNKNOWN.into()),
                        text(e, "company").unwrap_or_else(|| UNKNOWN.into()),
                    )
                })
                .collect(),
            _ => Vec::new(),
        };
        Data {
            types: j.get("types").cloned().unwrap_or(Json::Null),
            apps,
            readers,
        }
    })
}

/// The remote of the git checkout at `path` as `host/owner/name`; `unknown` when none (`gitSource`).
pub fn git_source(path: &Path) -> String {
    let read = |p: &Path| std::fs::read_to_string(p).ok();
    let dot = path.join(".git");
    let Ok(meta) = dot.symlink_metadata() else {
        return UNKNOWN.into();
    };
    let config = if meta.is_dir() {
        dot.join("config")
    } else {
        let Some(text) = read(&dot) else {
            return UNKNOWN.into();
        };
        let Some(gitdir) = text
            .lines()
            .find_map(|l| l.strip_prefix("gitdir:"))
            .map(|g| g.trim().to_string())
            .filter(|g| !g.is_empty())
        else {
            return UNKNOWN.into();
        };
        let mut common = Path::new(&gitdir).to_path_buf();
        if let Some(c) = read(&common.join("commondir")) {
            common = common.join(c.trim());
        }
        common.join("config")
    };
    let Some(text) = read(&config) else {
        return UNKNOWN.into();
    };
    remote_name(&text).unwrap_or_else(|| UNKNOWN.into())
}

fn remote_name(config: &str) -> Option<String> {
    let at = config.find("[remote \"origin\"]")?;
    let rest = &config[at + 17..];
    let section = rest.split('[').next()?;
    let url = section.lines().find_map(|l| {
        let (k, v) = l.split_once('=')?;
        (k.trim() == "url").then(|| v.split_whitespace().next().unwrap_or("").to_string())
    })?;
    // `^(?:[a-z+]+://)?(?:[^@/]*@)?([^/:]+)[:/](.+?)(?:\.git)?/?$`
    let mut s = url.as_str();
    if let Some(i) = s.find("://") {
        if s[..i].chars().all(|c| c.is_ascii_alphabetic() || c == '+') && i > 0 {
            s = &s[i + 3..];
        }
    }
    if let Some(i) = s.find('@') {
        if !s[..i].contains('/') {
            s = &s[i + 1..];
        }
    }
    let split = s.find([':', '/'])?;
    let host = &s[..split];
    if host.is_empty() {
        return None;
    }
    let mut name = &s[split + 1..];
    name = name.strip_suffix('/').unwrap_or(name);
    name = name.strip_suffix(".git").unwrap_or(name);
    (!name.is_empty()).then(|| format!("{host}/{name}"))
}

fn agent_by_folder(rule: &str, path: &str) -> &'static str {
    if rule == "session-scratch" {
        return "claude";
    }
    if UNNAMED_KINDS.contains(&rule) {
        return OTHER_TOOL;
    }
    if SHARED_KINDS.contains(&rule) {
        return SHARED;
    }
    if rule != "worktrees" {
        return UNKNOWN;
    }
    if path.contains("/.claude/worktrees/") {
        return "desktop";
    }
    if path.contains("/.outcome-factory/") {
        "board"
    } else {
        "manual"
    }
}

fn base(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or("")
}

/// The agent and session a folder's rule and path alone name, as `maker_named` gives them with no owner reader:
/// `None` for a part that stays `unknown`. The light status row uses it when no reader knew the folder.
pub fn folder_names(rule: &str, path: &str) -> (Option<String>, Option<String>) {
    let by_board = BOARD_RULES.contains(&rule);
    let agent = if by_board {
        "board"
    } else {
        agent_by_folder(rule, path)
    };
    let session = if by_board || NAMED_BY_FOLDER.contains(&rule) {
        base(path)
    } else if UNNAMED_KINDS.contains(&rule) {
        OTHER_TOOL
    } else if SHARED_KINDS.contains(&rule) {
        SHARED
    } else {
        UNKNOWN
    };
    let some = |v: &str| (v != UNKNOWN && !v.is_empty()).then(|| v.to_string());
    (some(agent), some(session))
}

/// The maker of a folder (`subject` folder, the text its path) or a process (its command), for `rule`.
pub fn maker_of(
    is_process: bool,
    text: &str,
    rule: &str,
    source: impl Fn(&Path) -> String,
) -> Maker {
    maker_named(is_process, text, rule, None, source)
}

/// As `maker_of`, with the agent and session the owner reader gave (the judge's verdict in `src/makers.mjs`): the
/// reader names the agent (a trailing number is dropped) and the app when no entry matched; a session it names wins.
pub fn maker_named(
    is_process: bool,
    text: &str,
    rule: &str,
    owner: Option<(&str, &str)>,
    source: impl Fn(&Path) -> String,
) -> Maker {
    let d = data();
    let reader_name =
        owner.map(|(a, _)| a.trim_end_matches(|c: char| c.is_ascii_digit()).trim_end());
    let reader = reader_name.and_then(|n| d.readers.iter().find(|(k, _, _)| k == n));
    let kind = if is_process {
        "process".to_string()
    } else {
        d.types
            .get(rule)
            .and_then(Json::as_str)
            .unwrap_or(UNKNOWN)
            .to_string()
    };
    let hit =
        |e: &App| e.rule.as_deref() == Some(rule) || e.re.as_ref().is_some_and(|r| r.test(text));
    let found = d.apps.iter().find(|e| !e.fallback && hit(e));
    let from = found.or_else(|| d.apps.iter().find(|e| e.fallback && hit(e)));
    let by_board = !is_process && reader.is_none() && BOARD_RULES.contains(&rule);
    let named = !is_process && (by_board || NAMED_BY_FOLDER.contains(&rule));
    let agent = if let Some(n) = reader_name.filter(|n| !n.is_empty()) {
        n
    } else if by_board {
        "board"
    } else if is_process {
        UNKNOWN
    } else {
        agent_by_folder(rule, text)
    };
    let session = if let Some(id) = owner.map(|(_, s)| s).filter(|s| !s.is_empty()) {
        id
    } else if named {
        base(text)
    } else if !is_process && UNNAMED_KINDS.contains(&rule) {
        OTHER_TOOL
    } else if !is_process && SHARED_KINDS.contains(&rule) {
        SHARED
    } else {
        UNKNOWN
    };
    Maker {
        app: match (found, reader) {
            (Some(e), _) => e.app.clone(),
            (None, Some((_, a, _))) if a != UNKNOWN => a.clone(),
            _ => from.map_or(UNKNOWN.into(), |e| e.app.clone()),
        },
        company: match (found, reader) {
            (Some(e), _) => e.company.clone(),
            (None, Some((_, a, c))) if a != UNKNOWN => c.clone(),
            _ => from.map_or(UNKNOWN.into(), |e| e.company.clone()),
        },
        kind,
        source: if is_process {
            UNKNOWN.into()
        } else {
            source(Path::new(text))
        },
        agent: agent.into(),
        session: session.into(),
    }
}
