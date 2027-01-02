//! The run loop. Each turn waits one watch (one second). With a `WalkJob` the loop also runs the disk walk at its
//! first turn and then every `every_turns` turns, and the slow pass over the repositories the finder names, and logs
//! what each found. The walk is paced by the memory pressure level (`walk::Pacer`). None of the parts may end a process or
//! remove a folder. The Node engine's `cache.json` is read, and written only when the job says the Rust engine owns
//! the file (`owns_cache`, for the day it replaces Node) and has a look of its own to judge with. After each walk the
//! file is rewritten a line at a time to keep the verdicts of the repositories the walk found and of any folder that still exists.

use crate::cache::Hit;
use crate::cache::{record_judged, record_look_judged, LookKeeps, LookNote, Verdicts};
use crate::cachefile::{each_chunk, rewrite_keeping_with, write_owned, CHUNK};
use crate::candset::CandSet;
use crate::consts::VERSION;
use crate::events::Dirty;
use crate::find::{find_found, plain_copies_walked, TopNames};
use crate::heat::{CpuSpells, Marks, Reading, Watch};
use crate::log::{Log, Obj, Value};
use crate::plainset::PlainSet;
use crate::readings::Pressure;
use crate::readings::Source;
use crate::report::Report;
use crate::slow::{
    record_judged as record_checked, slow_pass_noting, Candidate, Look as SlowLook, SlowPass,
};
use crate::spellfile;
use crate::spells::{MemorySpells, Seen};
use crate::types::Verdict;
use crate::walk::{Pacer, Walker};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Whether `settings.json` beside the cache file names the Rust engine now. The `--own-cache` flag only vetoes on top.
fn setting_names_rust(cache_file: Option<&std::path::Path>) -> bool {
    cache_file
        .and_then(|f| f.parent())
        .is_some_and(|d| crate::engineswitch::read_engine(d) == crate::engineswitch::Engine::Rust)
}

/// The disk walk as a job of the loop. `level` reads the memory pressure level and `rest` waits one rest; the caller
/// gives both, so a test runs with no clock and the engine gives the Mac's reading.
pub struct WalkJob<'a> {
    pub roots: Vec<String>,
    /// Claude's scratch root: each session folder in it is a candidate of the slow pass, as in Node.
    pub scratch_root: Option<String>,
    /// The places of the temp folder rules and the rule of the folders no rule found. `None` finds none of them.
    pub temp_roots: Option<crate::foldwalk::TempRoots>,
    /// The top-level names of a repository's remote default branch, for the plain-copy finder. `None` finds no plain
    /// copy; the engine gives the reader of `gitobj`, which starts no program.
    pub top_names: Option<&'a mut TopNames<'a>>,
    /// Turns between two walks (`WALK_EVERY_S` of one-second turns).
    pub every_turns: u64,
    /// The Node engine's `cache.json`, read for the verdicts the slow pass may reuse.
    pub cache_file: Option<PathBuf>,
    /// The Rust engine owns `cache.json`: each keep it judges is recorded with the folder's print, and the file is
    /// written whole in format 4 after the walk. Off while the Node engine runs (it owns the file; see docs/rust.md).
    pub owns_cache: bool,
    /// The walk's look print, with the rule its candidates are found by and whether space is low. With it (and
    /// `owns_cache`), the keeps the look decided are cached as look keeps and held keeps, and a cached one answers.
    pub look: Option<LookSpec>,
    /// The Mac's memory pressure level (1, 2 or 4); a change of it is logged as one `pressure` line.
    pub level: &'a mut dyn FnMut() -> Option<i32>,
    pub rest: &'a mut dyn FnMut(Duration),
    /// The file event stream: gives the folders it named since the last call. With it, the turns between two walks
    /// go to the list of repositories, the judge and the transcript reader. `None` keeps the timed walk alone.
    pub events: Option<&'a mut dyn FnMut() -> Dirty>,
    /// The judge for the folders the slow pass asks about; `None` leaves them asked and not judged.
    pub judge: Option<&'a mut dyn Judge>,
    /// The transcript reader, fed by the same stream: it gets the folders named, or the loss of events. Its folders
    /// are read in event mode (`attach_events`), so the caller attaches it before the loop.
    pub transcripts:
        Option<std::rc::Rc<std::cell::RefCell<crate::owners::transcripts::Transcripts>>>,
    /// A question the loop asks that reader every so many turns; it needs `transcripts`.
    pub ask: Option<TranscriptAsk<'a>>,
    /// The JSON text of the walk's rules print (Node's `lookRules`), read once for each walk. With it the slow pass
    /// reuses the cache's look keeps that were found under the same look; `None` reuses only keeps of the item's own.
    pub look_rules: Option<&'a mut dyn FnMut() -> String>,
}

/// One question for the transcript reader, asked on a turn of the loop. `ask` gives how many answers it got.
pub struct TranscriptAsk<'a> {
    pub every_turns: u64,
    pub ask: &'a mut dyn FnMut(&mut crate::owners::transcripts::Transcripts) -> usize,
}

/// One turn of the question: every `every_turns` turns the reader is asked, and one `transcripts` line says how many
/// folders the look trusted with no `lstat`, how many it opened, and the time of the look. A repeat that opens nothing and
/// says what the last line said writes no line.
fn transcript_turn<W: Write>(log: &mut Log<W>, job: &mut WalkJob, done: u64) {
    let (Some(rc), Some(a)) = (job.transcripts.as_ref(), job.ask.as_mut()) else {
        return;
    };
    if !done.is_multiple_of(a.every_turns.max(1)) {
        return;
    }
    let mut t = rc.borrow_mut();
    let start = std::time::Instant::now();
    let (trusted0, read0) = (t.folders_trusted, t.folders_read);
    // The question is the same every turn: a reader that kept its answers and saw nothing change gives the same count.
    let answers = match t.repeat_answers() {
        Some(n) => n,
        None => {
            let n = (a.ask)(&mut t);
            t.remember_answers(n);
            n
        }
    };
    t.end_look();
    let said = (
        answers,
        t.folders_trusted - trusted0,
        t.folders_read - read0,
    );
    // A repeat look that says what the last line said (nothing opened, the same answers) writes no line: a quiet turn
    // costs the look alone, with no clock read, no format and no write.
    if said.2 == 0 && t.last_turn == Some(said) {
        return;
    }
    t.last_turn = Some(said);
    log.write(&[
        ("engine", Value::Str("rust")),
        ("event", Value::Str("transcripts")),
        ("answers", Value::Int(said.0 as i64)),
        ("trusted", Value::Int(said.1 as i64)),
        ("opened", Value::Int(said.2 as i64)),
        ("cpuMs", Value::Int(start.elapsed().as_millis() as i64)),
    ]);
}

/// The look of a walk as the cache records it (see `cache::LookNote`).
pub struct LookSpec {
    pub print: String,
    pub low: bool,
}

/// Asked before a removal about (path, rule): why the path stays, or `None` when it may go (`ownnow.rs`).
pub type MayRemove<'a> = dyn FnMut(&str, Option<&str>) -> Option<&'static str> + 'a;

/// A folder the judge let go, waiting for its removal.
#[derive(Debug, Clone)]
pub struct Go {
    pub path: String,
    pub rule: Option<String>,
    pub why: String,
    pub judged: Option<String>,
    /// The agent and session the owner reader named when it said the folder's session is over.
    pub owner: Option<(String, String)>,
}

/// The judge as a job of a walk. `begin` takes one look at the machine when a walk has folders to judge; `ask` gives
/// the verdict for one folder. The verdicts are counted and logged, never acted on.
pub trait Judge {
    fn begin(&mut self);
    /// Called once a walk has judged its folders: the judge lets go of the look it took, so the process list it holds
    /// is not kept between two walks. The next `begin` takes a new look.
    fn end(&mut self) {}
    fn ask(&mut self, path: &str) -> Verdict;
    /// The verdict with the number of the question that decided it, which the cache records beside a keep. A judge
    /// that gives no number answers 0.
    fn ask_asked(&mut self, path: &str) -> (Verdict, u8) {
        (self.ask(path), 0)
    }
    /// The print of the look this walk would judge under (`lookPrint`), taking the look now; `None` when the judge has
    /// no look. The slow pass reuses a look keep only under the same print, so a different print costs a question and
    /// never removes anything. The look taken here answers the next `begin`.
    fn look_print(&mut self) -> Option<String> {
        None
    }
    /// Whether the look `look_print` took found the disk under the low mark.
    fn low_space(&self) -> bool {
        false
    }
    /// The verdict for a folder the rule `rule` found. The default asks as `ask_asked` does; a judge that knows the
    /// rules lets the rule have its word.
    fn ask_rule(&mut self, path: &str, _rule: Option<&str>) -> (Verdict, u8) {
        self.ask_asked(path)
    }
    /// `ask_rule` asked again at the moment of a removal.
    fn recheck_rule(&mut self, path: &str, rule: Option<&str>) -> (Verdict, u8) {
        self.ask_rule(path, rule)
    }
    /// What changes when the folder changes, read for a keep worth caching; `None` when it cannot be read.
    fn print(&mut self, path: &str) -> Option<String> {
        crate::find::folder_print(path)
    }
    /// What the file event stream named since the last turn, for a judge whose readers are fed by it.
    fn note_events(&mut self, _dirty: &crate::events::Dirty) {}
    /// The plain copies this walk found, each with the known repository it copies (copy path, repository path). A judge
    /// that knows the `plain-copies` rule asks that repository's git about the copy; the default ignores the list.
    fn note_plain(&mut self, _plain: std::rc::Rc<PlainSet>) {}
    /// The agent and session (the owner reader and the id it named) behind the last folder asked, when a reader said
    /// its session is over; the act line's maker carries them.
    fn owner_of(&mut self, _path: &str) -> Option<(String, String)> {
        None
    }
    /// The folders of this walk no rule matched, for the day line's list.
    fn note_unmatched(&mut self, _folders: Vec<String>) {}
    /// Removes the folders the judge let go of one walk, in the order of the relief plan (largest first; the ones that
    /// came back or were refused for want of permission only named). The default removes each in the order given.
    /// As `act_removes`, with `may` asked about each path: why it stays, or `None`. A judge that removes asks it
    /// inside its last check before each delete.
    /// Each act line goes to `emit` as the act is done, so a walk holds no list of them.
    fn act_removes_checked(
        &mut self,
        goes: Vec<Go>,
        now: i64,
        may: &mut MayRemove,
        emit: &mut dyn FnMut(String),
    ) {
        let goes = goes
            .into_iter()
            .filter(|g| may(&g.path, g.rule.as_deref()).is_none())
            .collect();
        self.act_removes(goes, now).into_iter().for_each(emit);
    }
    fn act_removes(&mut self, goes: Vec<Go>, _now: i64) -> Vec<String> {
        let mut lines = Vec::new();
        for g in goes {
            lines.extend(self.act_remove(&g.path, g.rule.as_deref(), &g.why, g.judged.as_deref()));
        }
        lines
    }
    /// The items of the rules the walk does not list on its own, each with its rule; the default has none.
    fn find_extra(&mut self) -> Vec<(String, &'static str)> {
        Vec::new()
    }
    /// The day line of the report when a day has passed since the last one, with the day's sums; the default has none.
    fn day_line(&mut self, _now: i64) -> Option<String> {
        None
    }
    /// Removes the folder `path` the judge let go (`judged` its print when it was judged, `why` the judge's reason) and
    /// gives the `act` log object, or `None` when nothing was done or logged. The default removes nothing.
    fn act_remove(
        &mut self,
        _path: &str,
        _rule: Option<&str>,
        _why: &str,
        _judged: Option<&str>,
    ) -> Option<String> {
        None
    }
}

/// The process list as a job of the loop: every `every_turns` turns it asks the kernel for the processes `rule`
/// accepts (it never builds the others) and logs one `processes` line. `read` gives the list; the caller passes
/// `readings::processes_where` with the candidate rule, and a test passes a fixed list.
pub struct ProcessJob<'a> {
    pub every_turns: u64,
    pub read: &'a mut dyn FnMut() -> Vec<crate::types::Process>,
    /// The look of the loop: with it, the candidates are put to the judge and one `look` line is logged.
    pub look: Option<LookJob<'a>>,
}

/// The loop's look as a job of the process turn. `all` gives the whole process list, read only when the turn has
/// candidates; the judge's process question needs nothing more (no file is read, see `look`).
pub struct LookJob<'a> {
    pub source: crate::lookloop::LookSource,
    pub all: &'a mut dyn FnMut() -> Vec<crate::types::Process>,
    /// Where the owner readers keep their records: with them, each candidate's owner is asked (otherwise it stays
    /// unknown and the judge keeps it).
    pub owners: Option<crate::owners::set::OwnerPaths>,
    /// Ends or holds each process the judge picks, through the acts of `act.rs`; with none, nothing is acted on.
    pub cleaner: Option<std::rc::Rc<std::cell::RefCell<crate::clean::Cleaner>>>,
}

/// One owner reader as a job of the loop: every `every_turns` turns it runs `pass` (one look of the reader over its
/// items; it gives how many it asked) and logs one `owners` line with the reader's `name`, the count and the CPU of
/// the pass. The caller gives the pass from `consts.rs` (`DESKTOP_PASS_EVERY_S` and the others), so each reader runs
/// at the pace that meets the CPU bar. The first pass runs at the first turn.
pub struct OwnerJob<'a> {
    pub name: &'static str,
    pub every_turns: u64,
    pub pass: &'a mut dyn FnMut() -> usize,
}

/// The watch as a job of the loop: each turn it reads memory pressure and CPU from `source`, logs the hot or cool
/// verdict changes and the cpu spell lines, and reads the process list when the watch says a fast pass is due. It
/// starts no program and never writes the verdict or status file.
pub struct WatchJob<'a> {
    pub source: &'a mut dyn Source,
    /// The standing guards, ticked each second with the watch's reading. They only log what they would do.
    pub guards: Option<GuardJob<'a>>,
}

/// The guards as a job of the watch. `dir` is the settings folder (the services record is looked for there), `mb`
/// reads fseventsd's memory in MB and is asked only when a reading is due. Each act the guards name is logged as one
/// preview line; no service, Spotlight setting, process or file is changed.
pub struct GuardJob<'a> {
    pub guards: crate::guards::Guards,
    pub settings: crate::services::Settings,
    pub dir: PathBuf,
    pub app: bool,
    pub verdict: crate::fseventsd::Verdict,
    pub mb: &'a mut dyn FnMut() -> Option<f64>,
}

impl GuardJob<'_> {
    /// One second: the lines of the acts the guards would take.
    pub fn tick(
        &mut self,
        t: i64,
        cpu_pct: Option<f64>,
        pressure: Option<crate::readings::Pressure>,
    ) -> Vec<String> {
        use crate::readings::Pressure;
        let name = match pressure {
            Some(Pressure::Warn) => "warn",
            Some(Pressure::Critical) => "critical",
            _ => "normal",
        };
        let world = crate::guards::World {
            reading: crate::services::Reading {
                cpu_pct,
                pressure: name,
            },
            settings: &self.settings,
            record_present: self.dir.join("services-acted.json").exists(),
            app: self.app,
            verdict: self.verdict.clone(),
        };
        self.guards
            .tick(t, &world, &mut *self.mb)
            .iter()
            .map(|a| crate::guards::preview_line(a))
            .collect()
    }
}

/// One fast pass: reads the process table and counts it (no list is built, to keep memory low); gives the line for the log. Starts no program.
pub fn fast_pass(source: &mut dyn Source, reason: &str) -> String {
    let t0 = source.now_ms();
    let count = source.process_count();
    Obj::new()
        .str("loop", "fast")
        .str("reason", reason)
        .int("processes", count as i64)
        .int("ms", source.now_ms() - t0)
        .build()
}

/// What changes when a folder is replaced or changed (`mtimeMs:ctimeMs:ino`, as Node's rules print it); `None` when it
/// cannot be read or is not a folder.
pub fn folder_print(path: &str) -> Option<String> {
    crate::lookread::folder_print(path)
}

/// The transcript reader as an owner pass of the loop: each turn it takes the history stream (`events`, as the walk
/// does). A turn the stream named nothing reads no folder and logs nothing; a turn it named something calls `refresh`
/// (which gives the folders opened) and logs one `transcripts` line. The first turn refreshes once, to fill the list.
pub struct TranscriptJob<'a> {
    pub events: &'a mut dyn FnMut() -> Dirty,
    pub refresh: &'a mut dyn FnMut() -> u64,
}

fn transcripts_once<W: Write>(log: &mut Log<W>, job: &mut TranscriptJob, first: bool) {
    let dirty = (job.events)();
    if !first && dirty.folders.is_empty() && !dirty.rescan {
        return;
    }
    let cpu0 = crate::cpu_ms();
    let opened = (job.refresh)();
    log.write(&[
        ("engine", Value::Str("rust")),
        ("event", Value::Str("transcripts")),
        ("named", Value::Int(dirty.folders.len() as i64)),
        ("rescan", Value::Bool(dirty.rescan)),
        ("opened", Value::Int(opened as i64)),
        ("cpuMs", Value::Int((crate::cpu_ms() - cpu0) as i64)),
    ]);
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// The handler of a memory pressure change: logs one `pressure` line with the level name. `last` is the level
/// logged before; a first normal reading and a repeat of the last level log nothing. Gives the level to keep.
pub fn pressure_event<W: Write>(log: &mut Log<W>, last: i32, level: Option<i32>) -> i32 {
    let Some(now) = level else { return last };
    if now == last {
        return last;
    }
    let name = match now {
        1 => "normal",
        2 => "warn",
        4 => "critical",
        _ => "unknown",
    };
    log.write(&[
        ("engine", Value::Str("rust")),
        ("event", Value::Str("pressure")),
        ("level", Value::Str(name)),
    ]);
    now
}

/// The folder that holds the session scratch folders, as the Node engine's `scratchRoot` names it on a Mac.
pub fn scratch_root() -> String {
    let base = std::env::var("CLAUDE_CODE_TMPDIR")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/private/tmp".to_string());
    format!("{base}/claude-{}", crate::sys::current_uid())
}

/// The name of the rule that found a candidate (its tag in the walk): Node's registry names, which the cache's keeps
/// record beside a look keep.
fn rule_name(tag: u8) -> &'static str {
    match tag {
        0 => "plain-copies",
        1 => "session-scratch",
        crate::foldwalk::TAG_TEMP_ENTRIES => "temp-entries",
        crate::foldwalk::TAG_PRIVATE_TMP => "private-tmp-folders",
        crate::foldwalk::TAG_NO_RULE => "no-rule-folder",
        _ => "worktrees",
    }
}

/// The agent and session the owner reader names for a folder the cache answered. The judge's look is taken first when
/// no folder of this walk was asked, as an asked folder takes it.
fn held_owner(
    judge: &mut Option<&mut dyn Judge>,
    begun: &mut bool,
    path: &str,
) -> Option<(String, String)> {
    let j = judge.as_deref_mut()?;
    if !*begun {
        j.begin();
        *begun = true;
    }
    j.owner_of(path)
}

/// What the judge did over the slices of one walk the loop does not own the cache of.
#[derive(Default)]
struct Tally {
    /// A cache file is given, so the keeps judged are written into it; with none, they are not held.
    record: bool,
    begun: bool,
    judged: i64,
    would_remove: i64,
    kept: i64,
    /// The folders the judge kept, with the time, so a keep less than `KEEP_REUSE_MS` old is answered with no look.
    kept_at: HashMap<u64, i64>,
    reused: i64,
    /// The folders kept, by the reason the judge gave.
    reasons: BTreeMap<String, i64>,
    /// The status of this walk, when the engine the setting names writes it.
    status: crate::status::Sink,
}

/// The reason of a keep as a short group name: the judge's words up to the first `:` or `(`, so folders kept for the
/// same cause count together whatever program or owner they name.
fn keep_group(why: &str) -> String {
    let end = why.find([':', '(']).unwrap_or(why.len());
    why[..end].trim().chars().take(60).collect()
}

/// The reason of a keep, with the rule that asked it in brackets, so a keep can be traced to its rule.
fn note_keep(reasons: &mut BTreeMap<String, i64>, why: &str, rule: Option<&str>) {
    let group = format!("{} [{}]", keep_group(why), rule.unwrap_or("no rule"));
    // Past 24 distinct reasons the rest count together for each rule, so the map stays small and names every rule.
    let key = if reasons.len() >= 24 && !reasons.contains_key(&group) {
        format!("other [{}]", rule.unwrap_or("no rule"))
    } else {
        group
    };
    *reasons.entry(key).or_insert(0) += 1;
}

/// The counts as one line text, most first: `reason=count; reason=count`.
fn render_reasons(reasons: &BTreeMap<String, i64>) -> String {
    let mut list: Vec<(&String, &i64)> = reasons.iter().collect();
    list.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    list.iter()
        .map(|(k, n)| format!("{k}={n}"))
        .collect::<Vec<_>>()
        .join("; ")
}

/// The key a judge's keep is held by: the path and the rule that asked, so one rule's keep never answers for another.
fn kept_key(path: &str, rule: Option<&str>) -> u64 {
    crate::owners::fnv1a(&format!("{}\n{path}", rule.unwrap_or("")))
}

/// The most keeps of the judge held for reuse between walks.
const KEPT_AT_MAX: usize = 4096;

/// Holds the judge's keep for reuse, unless it is about space: the disk may be under the low mark by the next walk.
fn hold_keep(kept_at: &mut HashMap<u64, i64>, path: &str, rule: Option<&str>, why: &str, now: i64) {
    // A full turn over a home of 100,000 folders keeps tens of thousands of folders: past the cap the rest are judged again
    // next walk (a keep is the safe answer, so this only costs time), and the map stays under half a megabyte.
    if !why.contains("space is not low") && kept_at.len() < KEPT_AT_MAX {
        kept_at.insert(kept_key(path, rule), now);
    }
}

impl Tally {
    /// Adds the counts of one slice of the slow pass to `total` and judges the folders it asked, one at a time, so the
    /// asked paths are never held together.
    #[allow(clippy::too_many_arguments)] // the judge parts, the slice, the three records of the walk, the clock and the rule reader
    fn take(
        &mut self,
        judge: &mut Option<&mut dyn Judge>,
        pacer: &mut Pacer,
        part: SlowPass,
        total: &mut SlowPass,
        recorded: &mut Verdicts,
        report: &mut Report,
        now: i64,
        rule_of: &dyn Fn(&str) -> Option<String>,
    ) {
        total.candidates += part.candidates;
        total.cached += part.cached;
        total.checked += part.checked;
        total.differs += part.differs;
        total.asked.clear();
        let Some(j) = judge.as_deref_mut() else {
            return;
        };
        for (at, path) in part.asked.iter().enumerate() {
            if self
                .kept_at
                .contains_key(&kept_key(path, rule_of(path).as_deref()))
            {
                // The keep of an earlier walk answers as a cached keep does: it is no new question.
                total.cached += 1;
                total.checked = total.checked.saturating_sub(1);
                if part.asked_had.get(at).copied().unwrap_or(false) {
                    total.differs = total.differs.saturating_sub(1);
                }
                self.reused += 1;
                self.kept += 1;
                note_keep(
                    &mut self.reasons,
                    "kept by an earlier walk",
                    rule_of(path).as_deref(),
                );
                let status = self.status.clone();
                status.held(path, rule_of(path).as_deref(), || {
                    if !self.begun {
                        j.begin();
                        self.begun = true;
                    }
                    j.owner_of(path)
                });
                continue;
            }
            if !self.begun {
                j.begin();
                self.begun = true;
            }
            pacer.before_folder();
            self.judged += 1;
            let rule = rule_of(path);
            let (answer, question) = j.ask_rule(path, rule.as_deref());
            self.status
                .seen(path, rule.as_deref(), j.owner_of(path), &answer, question);
            if let Some(node) = part.node_keeps.get(path) {
                report.compare(path, node, &answer, folder_print(path).as_deref());
            }
            if self.record {
                record_judged(recorded, path, &answer, j.print(path), now);
            }
            match answer {
                Verdict::Remove(_) => self.would_remove += 1,
                Verdict::Keep(why) | Verdict::Pause(why) => {
                    self.kept += 1;
                    note_keep(&mut self.reasons, &why, rule.as_deref());
                    hold_keep(&mut self.kept_at, path, rule.as_deref(), &why, now);
                }
            }
        }
    }
}

/// What a walk of the engine that owns the cache keeps between the lines of the file.
#[derive(Default)]
struct Owned {
    /// By candidate: its cached keep still holds, so the write carries it over.
    held: Vec<bool>,
    /// The new time of a keep of the item's own whose print was read again and still matched.
    moved: HashMap<usize, i64>,
    /// The look keep numbers the held verdicts name.
    used: BTreeSet<u32>,
    /// The verdicts judged this walk.
    recorded: crate::cachefile::Spool,
    goes: Vec<Go>,
    unmatched: Vec<String>,
    reasons: BTreeMap<String, i64>,
    begun: bool,
    judged: i64,
    would_remove: i64,
    kept: i64,
    recorded_own: i64,
}

impl Owned {
    /// Adds the counts of one slice of the slow pass to `total` and judges the folders it asked, against one look taken
    /// at the first of them (a keep is the answer when a part of the look cannot be read).
    #[allow(clippy::too_many_arguments)] // the job, the slice, the records of the walk and the clock
    fn judge(
        &mut self,
        judge: &mut Option<&mut dyn Judge>,
        pacer: &mut Pacer,
        part: SlowPass,
        total: &mut SlowPass,
        report: &mut Report,
        set: &CandSet,
        spec: Option<&LookSpec>,
        keeps: &mut LookKeeps,
        now: i64,
        status: &crate::status::Sink,
    ) {
        total.candidates += part.candidates;
        total.cached += part.cached;
        total.checked += part.checked;
        total.differs += part.differs;
        let Some(j) = judge.as_deref_mut() else {
            return;
        };
        for path in &part.asked {
            if !self.begun {
                j.begin();
                self.begun = true;
            }
            pacer.before_folder();
            self.judged += 1;
            let seen = crate::act::judged_print(path);
            let before = folder_print(path);
            let rule = set.tag_of(path).map(|t| rule_name(t).to_string());
            let answer = j.ask_rule(path, rule.as_deref());
            status.seen(path, rule.as_deref(), j.owner_of(path), &answer.0, answer.1);
            if let Some(node) = part.node_keeps.get(path) {
                report.compare(path, node, &answer.0, folder_print(path).as_deref());
            }
            match &answer.0 {
                Verdict::Remove(_) => self.would_remove += 1,
                Verdict::Keep(why) | Verdict::Pause(why) => {
                    self.kept += 1;
                    note_keep(&mut self.reasons, why, rule.as_deref());
                }
            }
            let after = folder_print(path);
            let own = record_checked(
                self.recorded.verdicts(),
                path,
                &answer,
                before.as_deref(),
                after.as_deref(),
                now,
            );
            let by_look = !own
                && spec.is_some_and(|l| {
                    let note = LookNote {
                        look: &l.print,
                        rule: set.tag_of(path).map(rule_name),
                        low: l.low,
                    };
                    record_look_judged(self.recorded.verdicts(), keeps, path, &answer, &note, now)
                });
            self.recorded_own += i64::from(own || by_look);
            self.recorded.settle();
            // The folder the judge let go is removed by the act of the engine, and its act line is logged.
            if rule.is_none() {
                self.unmatched.push(path.clone());
            }
            if let Verdict::Remove(why) = &answer.0 {
                self.goes.push(Go {
                    path: path.clone(),
                    rule,
                    why: why.clone(),
                    judged: seen.clone(),
                    owner: j.owner_of(path),
                });
            }
        }
        // A slice of folders read, judged and dropped leaves free blocks that still count in the footprint.
        crate::give_back_memory();
    }

    /// Writes the file: the keeps that still hold and the verdicts judged. With `keeps` (the walk recorded under its
    /// own look), only the look keeps some verdict names stay, numbered again.
    fn write(
        &mut self,
        file: &std::path::Path,
        set: &CandSet,
        keeps: Option<&mut LookKeeps>,
        known: usize,
    ) -> std::io::Result<bool> {
        // Nothing judged, moved or dropped, and every look keep still named: the file already says all of it.
        let same = self.recorded.is_empty()
            && self.moved.is_empty()
            && self.held.iter().filter(|held| **held).count() == known
            && file.exists();
        let mut keeps_same = true;
        let (numbers, list) = match keeps {
            Some(keeps) => {
                let before = keeps.to_json();
                self.recorded.close();
                self.used.extend(self.recorded.numbers());
                let numbers = keeps.compact_numbers(&self.used);
                let after = keeps.to_json();
                keeps_same = before == after;
                (Some(numbers), Some(after))
            }
            None => (None, None),
        };
        if same && keeps_same {
            return Ok(false);
        }
        let mut pick = |path: &str, hit: &mut Hit| {
            let Some(i) = set.index_of(path).filter(|i| self.held[*i]) else {
                return false;
            };
            // Once: a path the file names twice is carried over once.
            self.held[i] = false;
            if let (Hit::Own(o), Some(until)) = (&mut *hit, self.moved.get(&i)) {
                o.until = *until;
            }
            match (hit.number_mut(), &numbers) {
                (Some(n), Some(map)) => map.get(n).map(|new| *n = *new).is_some(),
                _ => true,
            }
        };
        let mut remap = |hit: &mut Hit| {
            if let (Some(n), Some(map)) = (hit.number_mut(), &numbers) {
                *n = map.get(n).copied().unwrap_or(*n);
            }
        };
        write_owned(
            file,
            list.as_ref(),
            &mut pick,
            &mut self.recorded,
            &mut remap,
        )
        .map(|()| true)
    }
}

/// What the file at `path` is now: a write or a rename over it changes it.
fn file_stamp(path: &std::path::Path) -> Option<(u64, u64, i64, i64)> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::symlink_metadata(path).ok()?;
    Some((m.ino(), m.size(), m.mtime(), m.mtime_nsec()))
}

/// Look keeps in a cache above which only the keeps its verdicts name are made.
const MANY_KEEPS: usize = 256;

/// How long a keep of the judge is reused, in milliseconds (one hour, four walks). A keep is the safe answer, so
/// reuse can only keep longer, never remove sooner; a `Remove` is always judged again against a fresh look.
const KEEP_REUSE_MS: i64 = 60 * 60 * 1000;

/// The look of the loop's own judge as the cache records it: an owner list and a process list, the rules as
/// `rules.json` left them at start, and the boot minute of the machine, so the print equals the one the Node loop
/// makes on the same machine and each engine reuses the look keeps of the other.
pub fn walk_look_spec(dir: &std::path::Path) -> LookSpec {
    let user = std::fs::read_to_string(dir.join("rules.json"))
        .ok()
        .and_then(|t| crate::json::parse(&t));
    let (entries, _) = crate::rules::folder_entries(user.as_ref());
    LookSpec {
        print: crate::lookprint::node_equal_print(
            &entries,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as i64),
            crate::sys::boot_ms().map(|b| b / 1000),
        ),
        low: false,
    }
}

/// One walk: the folder-time pass over each root, then the slow pass over the repositories found, against the cached
/// verdicts. Logs one `walk` line.
static TP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub fn trace_peak(l: &str) {
    if std::env::var_os("SJ_TRACE").is_some() {
        let r = crate::report::Reading::take();
        let o = TP.swap(r.peak, std::sync::atomic::Ordering::Relaxed);
        if r.peak > o {
            eprintln!("PEAKUP {l} {} -> {} now={}", o, r.peak, r.footprint);
        }
    }
}
pub fn trace(l: &str) {
    trace_peak(l);
    if std::env::var_os("SJ_TRACE").is_some() {
        let r = crate::report::Reading::take();
        eprintln!("TRACE {l} now={} peak={}", r.footprint, r.peak);
    }
}

#[allow(clippy::too_many_arguments)] // the loop's parts, and the level it last read
fn walk_once<W: Write>(
    log: &mut Log<W>,
    walker: &mut Walker,
    job: &mut WalkJob,
    report: &mut Report,
    kept_at: &mut HashMap<u64, i64>,
    choice: &mut Choice,
    finds: Option<&mut crate::finds::FindCache>,
    level_now: i32,
) -> WalkEnd {
    let cpu0 = crate::cpu_ms();
    let started = std::time::Instant::now();
    let acts0 = crate::report::acts_counted();
    // The walk's rest also runs the choice pass when its clock says so, so a long first walk never holds the facts.
    let mut rest_c = |wait: Duration| {
        (job.rest)(wait);
        choice.tick();
    };
    // One pacer for the whole walk, so the pressure level is read once for each slice.
    let mut pacer = Pacer::new(&mut *job.level, &mut rest_c);
    trace("start");
    // With no event stream each root is walked, its folders' times read, for the counts of the `walk` line. With the
    // stream nothing is counted: it names what changed.
    let counts = job.events.is_none().then(|| {
        let (mut folders, mut opened, mut changed) = (0, 0, 0);
        for root in &job.roots {
            let pass = walker.pass_root(root, &mut pacer, &mut |_| {});
            folders += pass.folders;
            opened += pass.opened;
            changed += pass.changed_count;
        }
        (folders, opened, changed)
    });
    // The Node engine never judges a repository's main checkout: its candidates are the linked worktrees git lists for
    // each repository and the session scratch folders, and the plain copies when the loop was given the names reader. The
    // repositories are packed and read once; only the candidates are kept, sorted, and asked by search.
    // The repositories and the plain copies come from the file of the last look for an hour (`finds.rs`). A plain copy is a
    // folder with no .git whose top-level names match a repository's remote default branch; only a loop given the names
    // reader looks for them.
    let mut finds = finds;
    let (found, plain_of) = match finds.as_deref_mut() {
        Some(finds) => finds.get(&job.roots, job.top_names.as_deref_mut(), now_ms()),
        None => {
            let found = find_found(&job.roots);
            let plain = job
                .top_names
                .as_deref_mut()
                .map_or_else(PlainSet::default, |top| {
                    PlainSet::from_pairs(plain_copies_walked(&job.roots, &found, top))
                });
            (found, plain)
        }
    };
    trace("found");
    let any_found = !found.is_empty();
    // Each candidate keeps the rule that found it, as Node's `item.rule` does: the rules load by file name, so a folder
    // two rules find is asked under the first (plain copies, then session scratch, then worktrees).
    let mut set = CandSet::default();
    for p in crate::find::linked_worktrees((0..found.len()).map(|i| found.get(i))) {
        set.add_fixed(&p, 2);
    }
    // The judge, the candidates and the listing below share one set: the copies are keys, and their paths stay in the
    // list file.
    let plain_of = std::rc::Rc::new(plain_of);
    set.set_plain(plain_of.clone());
    // The judge learns each copy's known repository now that the list is there, so it can ask that repository's git.
    if let Some(j) = job.judge.as_deref_mut() {
        j.note_plain(plain_of.clone());
    }
    drop(found);
    crate::give_back_memory();
    trace("plain+drop");
    // The session scratch folders are kept as hashes and listed again when they are asked.
    if let Some(root) = job.scratch_root.as_deref() {
        crate::find::scratch_each(root, &mut |p| set.add_listed(&p, 1));
    }
    if let Some(t) = job.temp_roots.as_mut() {
        crate::foldwalk::add_candidates(t, &mut set);
    }
    set.finish();
    trace("scratch+finish");
    let owns = job.owns_cache && setting_names_rust(job.cache_file.as_deref());
    // The file as it was when the walk started, so the owner never writes over a file another writer changed.
    let stamp = job.cache_file.as_deref().and_then(file_stamp);
    // The look keeps of the cache answer only under this walk's own look. The Rust loop that owns the file has its
    // look print in `job.look`; otherwise the print is taken (once) from the judge, and only when the cache holds keeps.
    // A cache that holds many look keeps keeps only those its candidates' verdicts name: the other entries stay empty
    // in their place, so the list is not held whole.
    let head = job
        .cache_file
        .as_deref()
        .and_then(crate::cachefile::read_head);
    let named = match (head.as_ref(), job.cache_file.as_deref()) {
        (Some(h), Some(f)) if h.keeps_len() > MANY_KEEPS => {
            Some(crate::cachefile::keeps_named_by(f, &|p| set.contains(p)))
        }
        _ => None,
    };
    let keep_list = head
        .as_ref()
        .map(|c| c.keeps_named(named.as_ref()))
        .unwrap_or_default();
    // The verdicts are read a line at a time below, never held together.
    let mut keeps = head
        .filter(|_| owns)
        .map(|c| LookKeeps::from_head(&c.head))
        .unwrap_or_default();
    let mut known = 0;
    trace("cache-read");
    let now = now_ms();
    let candidate = |p: String| {
        let own = p.clone();
        Candidate {
            path: p,
            print: Box::new(move || crate::find::folder_print(&own))
                as Box<dyn FnOnce() -> Option<String>>,
        }
    };
    // The print of a look the loop recorded keeps under is the one of the look its judge takes (owners and process
    // list read, boot minute), never one made before the look: a keep is reused only under the look that decided it.
    let spec_owned = job.look.as_ref().filter(|_| owns).map(|l| {
        let print = job.judge.as_deref_mut().and_then(|j| j.look_print());
        LookSpec {
            print: print.unwrap_or_else(|| l.print.clone()),
            low: l.low || job.judge.as_deref().is_some_and(|j| j.low_space()),
        }
    });
    let spec = spec_owned.as_ref();
    let print = match spec {
        Some(l) => Some(l.print.clone()),
        None if keep_list.is_empty() => None,
        None => match job.look_rules.as_deref_mut() {
            // The walk's look print from the rules print (the registered rules are not ported).
            Some(f) => Some(crate::lookprint::look_print(
                job.judge.is_some(),
                job.judge.is_some(),
                Some(f().as_str()),
                false,
            )),
            None => job.judge.as_deref_mut().and_then(|j| j.look_print()),
        },
    };
    let rule_of = |p: &str| set.tag_of(p).map(|t| rule_name(t).to_string());
    let look = print.as_deref().map(|p| SlowLook {
        look: p,
        keeps: &keep_list,
        low: spec.is_some_and(|l| l.low),
        rule_of: &rule_of,
    });
    let mut slow = SlowPass::default();
    // The status file is the walk's, written by the engine the setting names (read again where it is written).
    let status_dir = job
        .cache_file
        .as_deref()
        .and_then(std::path::Path::parent)
        .map(std::path::Path::to_path_buf);
    let status = if status_dir
        .as_deref()
        .is_some_and(|d| crate::engineswitch::read_engine(d) == crate::engineswitch::Engine::Rust)
    {
        crate::status::Sink::on()
    } else {
        crate::status::Sink::default()
    };
    trace("pre-judge");
    // The lists above can be old: what owns a folder is decided again from the disk before it is removed.
    let scratch_real = job.scratch_root.as_deref().map(|s| {
        std::fs::canonicalize(s)
            .map_or_else(|_| s.to_string(), |c| c.to_string_lossy().into_owned())
    });
    let mut own_now = crate::ownnow::OwnNow::new(crate::ownnow::Places {
        roots: &job.roots,
        scratch_root: scratch_real.as_deref(),
        boards: job
            .cache_file
            .as_deref()
            .and_then(std::path::Path::parent)
            .map_or_else(Vec::new, |dir| {
                crate::lookconf::read_conf(dir)
                    .boards
                    .into_iter()
                    .flat_map(|b| [Some(b.worktrees), b.work])
                    .flatten()
                    .collect()
            }),
        temp_roots: job.temp_roots.as_ref().map_or_else(Vec::new, |t| {
            (t.user_temp.iter().chain(&t.shared_temp).chain(&t.backstop))
                .map(String::as_str)
                .collect()
        }),
    });
    let mut held_back = 0i64;
    let (mut judged, mut would_remove, mut kept_by_judge, recorded_own, reused);
    // The keeps worth caching when the Node engine owns the file, written into it with the rewrite.
    let mut recorded = job.cache_file.as_deref().map_or_else(
        crate::cachefile::Spool::none,
        crate::cachefile::Spool::beside,
    );
    let mut reasons: BTreeMap<String, i64>;
    let mut owned = Owned {
        held: vec![false; if owns { set.len() } else { 0 }],
        recorded: job.cache_file.as_deref().filter(|_| owns).map_or_else(
            crate::cachefile::Spool::none,
            crate::cachefile::Spool::beside,
        ),
        ..Owned::default()
    };
    if !owns {
        // The cache is read a line at a time. Each line answers the candidates it names and is dropped, and the folders
        // it names are judged as the line is read, so memory grows with neither the kept verdicts nor the asked paths.
        let mut answered = vec![false; set.len()];
        kept_at.retain(|_, at| now - *at < KEEP_REUSE_MS);
        let mut tally = Tally {
            record: job.cache_file.is_some(),
            kept_at: std::mem::take(kept_at),
            status: status.clone(),
            ..Tally::default()
        };
        let file = job.cache_file.clone();
        if let Some(file) = file.as_deref() {
            each_chunk(file, |mut chunk| {
                known += chunk.len();
                let mut named = Vec::new();
                let mut kept = Verdicts::default();
                for (path, hit) in chunk.iter() {
                    if let Some(i) = set.index_of(path) {
                        if !answered[i] {
                            answered[i] = true;
                            named.push(path.clone());
                            kept.put(path, hit.clone());
                        }
                    }
                }
                drop(std::mem::take(&mut chunk));
                if named.is_empty() {
                    return;
                }
                let candidates = named.into_iter().map(candidate);
                let part = slow_pass_noting(
                    candidates,
                    &mut kept,
                    now,
                    &mut pacer,
                    look.as_ref(),
                    &mut |p| {
                        status.held(p, rule_of(p).as_deref(), || {
                            held_owner(&mut job.judge, &mut tally.begun, p)
                        })
                    },
                );
                tally.take(
                    &mut job.judge,
                    &mut pacer,
                    part,
                    &mut slow,
                    recorded.verdicts(),
                    report,
                    now,
                    &rule_of,
                );
                recorded.settle();
            });
        }
        // The candidates no cache line named are listed again and asked, a slice at a time.
        let mut batch: Vec<String> = Vec::new();
        let mut flush = |batch: &mut Vec<String>| {
            if batch.is_empty() {
                return;
            }
            let candidates = std::mem::take(batch).into_iter().map(candidate);
            let part = slow_pass_noting(
                candidates,
                &mut Verdicts::default(),
                now,
                &mut pacer,
                look.as_ref(),
                &mut |p| {
                    status.held(p, rule_of(p).as_deref(), || {
                        held_owner(&mut job.judge, &mut tally.begun, p)
                    })
                },
            );
            tally.take(
                &mut job.judge,
                &mut pacer,
                part,
                &mut slow,
                recorded.verdicts(),
                report,
                now,
                &rule_of,
            );
            recorded.settle();
        };
        let scratch = job.scratch_root.clone();
        set.each_unmarked(
            &mut answered,
            &mut |f| {
                plain_of.each(&mut |p, _| f(p.to_string(), 0));
                if let Some(root) = scratch.as_deref() {
                    crate::find::scratch_each(root, &mut |p| f(p, 1));
                }
                if let Some(t) = job.temp_roots.as_ref() {
                    crate::foldwalk::each_again(t, &set, f);
                }
            },
            &mut |p| {
                batch.push(p);
                if batch.len() >= CHUNK {
                    flush(&mut batch);
                }
            },
        );
        flush(&mut batch);
        judged = tally.judged;
        would_remove = tally.would_remove;
        kept_by_judge = tally.kept;
        reused = tally.reused;
        recorded_own = 0;
        reasons = std::mem::take(&mut tally.reasons);
        *kept_at = std::mem::take(&mut tally.kept_at);
    } else {
        // The Rust engine owns the file: its verdicts are read a line at a time too. What a line says of the candidates
        // is answered, judged and dropped with the line; only a mark for each keep that still holds stays for the write.
        let mut answered = vec![false; set.len()];
        let file = job.cache_file.clone();
        if let Some(file) = file.as_deref() {
            each_chunk(file, |mut chunk| {
                known += chunk.len();
                let mut named = Vec::new();
                let mut kept = Verdicts::default();
                let mut was = Vec::new();
                for (path, hit) in chunk.iter() {
                    if let Some(i) = set.index_of(path) {
                        if !answered[i] {
                            answered[i] = true;
                            named.push(path.clone());
                            kept.put(path, hit.clone());
                            if let Hit::Own(o) = hit {
                                was.push((path.clone(), o.until));
                            }
                        }
                    }
                }
                drop(std::mem::take(&mut chunk));
                if named.is_empty() {
                    return;
                }
                let candidates = named.into_iter().map(candidate);
                let part = slow_pass_noting(
                    candidates,
                    &mut kept,
                    now,
                    &mut pacer,
                    look.as_ref(),
                    &mut |p| {
                        status.held(p, rule_of(p).as_deref(), || {
                            held_owner(&mut job.judge, &mut owned.begun, p)
                        })
                    },
                );
                for (path, until) in was {
                    if let (Some(i), Some(Hit::Own(o))) = (set.index_of(&path), kept.get_mut(&path))
                    {
                        if o.until != until {
                            owned.moved.insert(i, o.until);
                        }
                    }
                }
                for (path, hit) in kept.iter_mut() {
                    if let Some(i) = set.index_of(path) {
                        owned.held[i] = true;
                        owned.used.extend(hit.number_mut().map(|n| *n));
                    }
                }
                owned.judge(
                    &mut job.judge,
                    &mut pacer,
                    part,
                    &mut slow,
                    report,
                    &set,
                    spec,
                    &mut keeps,
                    now,
                    &status,
                );
            });
        }
        // The candidates no cache line named are listed again and asked, a slice at a time.
        let mut batch: Vec<String> = Vec::new();
        let mut flush = |batch: &mut Vec<String>| {
            if batch.is_empty() {
                return;
            }
            let candidates = std::mem::take(batch).into_iter().map(candidate);
            let part = slow_pass_noting(
                candidates,
                &mut Verdicts::default(),
                now,
                &mut pacer,
                look.as_ref(),
                &mut |p| {
                    status.held(p, rule_of(p).as_deref(), || {
                        held_owner(&mut job.judge, &mut owned.begun, p)
                    })
                },
            );
            owned.judge(
                &mut job.judge,
                &mut pacer,
                part,
                &mut slow,
                report,
                &set,
                spec,
                &mut keeps,
                now,
                &status,
            );
        };
        let scratch = job.scratch_root.clone();
        set.each_unmarked(
            &mut answered,
            &mut |f| {
                plain_of.each(&mut |p, _| f(p.to_string(), 0));
                if let Some(root) = scratch.as_deref() {
                    crate::find::scratch_each(root, &mut |p| f(p, 1));
                }
                if let Some(t) = job.temp_roots.as_ref() {
                    crate::foldwalk::each_again(t, &set, f);
                }
            },
            &mut |p| {
                batch.push(p);
                if batch.len() >= CHUNK {
                    flush(&mut batch);
                }
            },
        );
        flush(&mut batch);
        trace("judge-loop-end");
        judged = owned.judged;
        would_remove = owned.would_remove;
        kept_by_judge = owned.kept;
        recorded_own = owned.recorded_own;
        reused = 0;
        reasons = std::mem::take(&mut owned.reasons);
        // The removals go in the relief order, once the walk has judged them all.
        if let Some(j) = job.judge.as_deref_mut().filter(|_| owned.begun) {
            let top = &mut job.top_names;
            let mut may = |path: &str, rule: Option<&str>| {
                let why = own_now.keeps(path, rule, top.as_deref_mut());
                if let Some(why) = why {
                    note_keep(&mut reasons, why, rule);
                    held_back += 1;
                }
                why
            };
            j.act_removes_checked(
                std::mem::take(&mut owned.goes),
                now,
                &mut may,
                &mut |line| log.write_object(&line),
            );
            j.note_unmatched(std::mem::take(&mut owned.unmatched));
        }
    }
    // The rules whose items the walk does not list on its own. A keep is reused as the judge's other keeps are.
    if let Some(j) = job.judge.as_deref_mut().filter(|_| any_found) {
        kept_at.retain(|_, at| now - *at < KEEP_REUSE_MS);
        let mut goes: Vec<Go> = Vec::new();
        for (path, rule) in j.find_extra() {
            if set.contains(&path) {
                continue;
            }
            if kept_at.contains_key(&kept_key(&path, Some(rule))) {
                status.held(&path, Some(rule), || j.owner_of(&path));
                continue;
            }
            pacer.before_folder();
            judged += 1;
            let before = crate::act::judged_print(&path);
            let (answer, question) = j.ask_rule(&path, Some(rule));
            status.seen(&path, Some(rule), j.owner_of(&path), &answer, question);
            match answer {
                Verdict::Remove(why) => {
                    would_remove += 1;
                    goes.push(Go {
                        path,
                        rule: Some(rule.to_string()),
                        why,
                        judged: before,
                        owner: None,
                    });
                }
                Verdict::Keep(why) | Verdict::Pause(why) => {
                    kept_by_judge += 1;
                    note_keep(&mut reasons, &why, Some(rule));
                    hold_keep(kept_at, &path, Some(rule), &why, now);
                }
            }
        }
        let top = &mut job.top_names;
        let mut may = |path: &str, rule: Option<&str>| {
            let why = own_now.keeps(path, rule, top.as_deref_mut());
            if let Some(why) = why {
                note_keep(&mut reasons, why, rule);
                held_back += 1;
            }
            why
        };
        j.act_removes_checked(goes, now, &mut may, &mut |line| log.write_object(&line));
    }
    would_remove -= held_back;
    kept_by_judge += held_back;
    // A list that named a folder wrongly is looked for again.
    if let Some(finds) = finds.filter(|_| held_back > 0) {
        finds.outdate();
    }
    report.candidates += slow.candidates as u64;
    trace("judged");
    report.asked += slow.checked as u64;
    // A walk that found nothing (a root that could not be read) never empties the cache.
    let mut written = false;
    drop(std::mem::take(&mut slow.asked));
    if let Some(j) = job.judge.as_deref_mut() {
        j.end();
        if let Some(line) = j.day_line(now) {
            log.write_object(&line);
        }
    }
    recorded.close();
    let rewrite = match job.cache_file.as_deref() {
        Some(file) if owns && any_found => {
            // The head line is kept as it was; the verdicts are what this walk saw and judged.
            written = setting_names_rust(Some(file))
                && file_stamp(file) == stamp
                && owned
                    .write(file, &set, spec.map(|_| &mut keeps), known)
                    .is_ok_and(|wrote| wrote);
            None
        }
        Some(file) if any_found => rewrite_keeping_with(
            file,
            |p| set.contains(p) || std::fs::symlink_metadata(p).is_ok(),
            &recorded,
        ),
        _ => None,
    };
    trace("cache-written");
    let (kept, dropped) = rewrite.map_or((0, 0), |r| (r.kept, r.dropped));
    // A switch to Node during the walk leaves the file to Node.
    if let Some(dir) = status_dir.as_deref().filter(|d| {
        any_found && crate::engineswitch::read_engine(d) == crate::engineswitch::Engine::Rust
    }) {
        status.write(dir, now_ms(), &crate::clean::tree_bytes);
    }
    trace("status-written");
    let by_reason = render_reasons(&reasons);
    let removed = crate::report::acts_counted().saturating_sub(acts0);
    let mut line = vec![
        ("engine", Value::Str("rust")),
        ("event", Value::Str("walk")),
    ];
    if let Some((folders, opened, changed)) = counts {
        line.extend([
            ("folders", Value::Int(folders as i64)),
            ("opened", Value::Int(opened as i64)),
            ("changed", Value::Int(changed as i64)),
        ]);
    }
    line.extend([
        ("cacheVerdicts", Value::Int(known as i64)),
        ("cacheKept", Value::Int(kept as i64)),
        ("cacheDropped", Value::Int(dropped as i64)),
        ("candidates", Value::Int(slow.candidates as i64)),
        ("cached", Value::Int(slow.cached as i64)),
        ("checked", Value::Int(slow.checked as i64)),
        ("differs", Value::Int(slow.differs as i64)),
        ("judged", Value::Int(judged)),
        ("wouldRemove", Value::Int(would_remove)),
        ("keptByJudge", Value::Int(kept_by_judge)),
        ("keptByReason", Value::Str(&by_reason)),
        ("reused", Value::Int(reused)),
        ("recorded", Value::Int(recorded_own)),
        ("cacheWritten", Value::Bool(written)),
        ("cpuMs", Value::Int((crate::cpu_ms() - cpu0) as i64)),
        ("ms", Value::Int(started.elapsed().as_millis() as i64)),
        (
            "peakBytes",
            Value::Int(crate::report::Reading::take().peak as i64),
        ),
        ("memoryPressure", Value::Str(pressure_name(level_now))),
        ("removed", Value::Int(removed as i64)),
        ("build", Value::Str(VERSION)),
    ]);
    log.write(&line);
    WalkEnd {
        removed: removed as i64,
        reasons: by_reason,
    }
}

/// What a walk tells the loop when it ends.
struct WalkEnd {
    /// The acts the walk did (folders removed).
    removed: i64,
    /// The `keptByReason` text of the walk's line.
    reasons: String,
}

/// The memory pressure level as the `walk` line names it.
fn pressure_name(level: i32) -> &'static str {
    match level {
        1 => "normal",
        2 => "warn",
        4 => "critical",
        _ => "unknown",
    }
}

/// One turn between two walks, fed by the event stream: what it named goes to the list of repositories, the judge and
/// the transcript reader. Logs one `events` line, only when the stream named something.
fn events_once<W: Write>(
    log: &mut Log<W>,
    job: &mut WalkJob,
    finds: Option<&mut crate::finds::FindCache>,
) {
    let Some(source) = job.events.as_mut() else {
        return;
    };
    let dirty = source();
    let cpu0 = crate::cpu_ms();
    if let Some(finds) = finds {
        finds.note(&dirty.folders);
    }
    if let Some(j) = job.judge.as_deref_mut() {
        j.note_events(&dirty);
    }
    if let Some(t) = job.transcripts.as_ref() {
        let mut t = t.borrow_mut();
        if dirty.rescan || dirty.files_lost {
            t.events_lost();
        } else {
            t.note_dirty(&dirty.folders);
            t.note_dirty_files(&dirty.files);
        }
    }
    if dirty.folders.is_empty() && !dirty.rescan {
        return;
    }
    log.write(&[
        ("engine", Value::Str("rust")),
        ("event", Value::Str("events")),
        ("named", Value::Int(dirty.folders.len() as i64)),
        ("rescan", Value::Bool(dirty.rescan)),
        ("cpuMs", Value::Int((crate::cpu_ms() - cpu0) as i64)),
    ]);
}

/// Runs `turns` turns (forever when `None`), each `wait` long, and logs one start line and one stop line.
/// Gives the number of turns run.
pub fn run<W: Write>(log: &mut Log<W>, turns: Option<u64>, wait: Duration) -> u64 {
    run_with(log, turns, wait, None)
}

/// As `run`, with the disk walk when `job` is given.
pub fn run_with<W: Write>(
    log: &mut Log<W>,
    turns: Option<u64>,
    wait: Duration,
    job: Option<WalkJob>,
) -> u64 {
    run_spells(log, turns, wait, job, None)
}

/// The memory spell as a job of the loop: `dir` is the settings folder that holds `spell.json`, and `level` reads the
/// kernel's pressure level (2 warn, 4 critical) once each turn.
pub struct SpellJob<'a> {
    pub dir: PathBuf,
    pub level: &'a mut dyn FnMut() -> Option<i32>,
}

/// As `run_with`, with the memory spell when `spell` is given: a spell open at the stop is kept in `spell.json` and the
/// next start goes on with it, as the Node engine does.
pub fn run_spells<W: Write>(
    log: &mut Log<W>,
    turns: Option<u64>,
    wait: Duration,
    job: Option<WalkJob>,
    spell: Option<SpellJob>,
) -> u64 {
    run_jobs(log, turns, wait, job, None, spell, None, None)
}

/// As `run_jobs`, and the transcript reader when `transcripts` is given.
#[allow(clippy::too_many_arguments)]
pub fn run_all<W: Write>(
    log: &mut Log<W>,
    turns: Option<u64>,
    wait: Duration,
    job: Option<WalkJob>,
    procs: Option<ProcessJob>,
    spell: Option<SpellJob>,
    owners: Vec<OwnerJob>,
    transcripts: Option<TranscriptJob>,
    report_file: Option<&Path>,
    watching: Option<WatchJob>,
) -> u64 {
    run_inner(
        log,
        turns,
        wait,
        job,
        procs,
        spell,
        owners,
        transcripts,
        report_file,
        watching,
    )
}

/// As `run_spells`, and the process list job when `procs` is given, and rewrites `rust-report.json` at `report_file`
/// after each turn when it is given.
#[allow(clippy::too_many_arguments)] // one optional job each: walk, process list, spell, report file, watch
pub fn run_jobs<W: Write>(
    log: &mut Log<W>,
    turns: Option<u64>,
    wait: Duration,
    job: Option<WalkJob>,
    procs: Option<ProcessJob>,
    spell: Option<SpellJob>,
    report_file: Option<&Path>,
    watching: Option<WatchJob>,
) -> u64 {
    run_inner(
        log,
        turns,
        wait,
        job,
        procs,
        spell,
        Vec::new(),
        None,
        report_file,
        watching,
    )
}

/// The saved facts of the Node engine's choices: where they are, their clock and what was judged since the last log
/// line. The pass runs from the loop and from the walk's rest; the verdicts are written down and nothing is done.
struct Choice {
    dir: Option<PathBuf>,
    clock: crate::choice::Clock,
    judged: usize,
    cpu_ms: f64,
    /// The wall clock in milliseconds; a test gives its own.
    now: fn() -> i64,
}

impl Choice {
    fn tick(&mut self) {
        let Some(dir) = self.dir.as_deref() else {
            return;
        };
        if !self.clock.due((self.now)()) {
            return;
        }
        let cpu0 = crate::cpu_ms();
        self.judged += crate::choice::pass(dir);
        crate::give_back_memory();
        self.cpu_ms += crate::cpu_ms() - cpu0;
    }
}

fn choice_turn<W: Write>(log: &mut Log<W>, choice: &mut Choice) {
    choice.tick();
    if choice.judged > 0 {
        log.write(&[
            ("engine", Value::Str("rust")),
            ("event", Value::Str("choices")),
            ("judged", Value::Int(choice.judged as i64)),
            ("cpuMs", Value::Int(choice.cpu_ms as i64)),
        ]);
        choice.judged = 0;
        choice.cpu_ms = 0.0;
    }
}

/// As `run_jobs`, one pass of each owner reader in `owners` at its own cadence, and the transcript reader when
/// `transcripts` is given.
#[allow(clippy::too_many_arguments)]
fn run_inner<W: Write>(
    log: &mut Log<W>,
    turns: Option<u64>,
    wait: Duration,
    mut job: Option<WalkJob>,
    mut procs: Option<ProcessJob>,
    mut spell: Option<SpellJob>,
    mut owners: Vec<OwnerJob>,
    mut transcripts: Option<TranscriptJob>,
    report_file: Option<&Path>,
    mut watching: Option<WatchJob>,
) -> u64 {
    // The loop removes for real only while `settings.json` names rust and a settings folder is known; the cleaner acts on
    // the same reading, so the start line says what the engine does.
    let preview = report_file
        .and_then(Path::parent)
        .is_none_or(|d| crate::engineswitch::read_engine(d) != crate::engineswitch::Engine::Rust);
    log.write(&[
        ("engine", Value::Str("rust")),
        ("event", Value::Str("start")),
        ("version", Value::Str(VERSION)),
        ("preview", Value::Bool(preview)),
    ]);
    // The notices that say the engine stopped cleaning. A run with a turn count (a test, a measure) gives none.
    let mut alarms = report_file
        .and_then(Path::parent)
        .filter(|_| turns.is_none() && !crate::notify::under_test())
        .map(|d| crate::alarms::Alarms::open(d, now_ms()));
    let mut done = 0;
    // The API socket (`api.rs`): the loop serves it in the wait of each turn, and a walk serves it in each rest.
    if let Some(dir) = report_file.and_then(Path::parent) {
        crate::api::attach(dir);
    }
    // Whether a full pass has ended since this start (the first one is marked in `results.jsonl`).
    let mut passed = false;
    // Only a loop with no stream walks the folders, so only it keeps the counts of the big roots.
    let mut walker = match job
        .as_ref()
        .filter(|j| j.events.is_none())
        .and_then(|j| j.cache_file.as_deref())
        .and_then(Path::parent)
    {
        Some(dir) => Walker::with_state(dir.join(crate::bigroots::BIG_FILE)),
        None => Walker::new(),
    };
    // The event id the last walk is good for, kept beside the cache; only a loop fed by the stream uses it.
    let replay_file = job
        .as_ref()
        .filter(|j| j.events.is_some())
        .and_then(|j| j.cache_file.as_deref())
        .and_then(Path::parent)
        .map(|d| d.join(crate::replay::STATE_FILE));
    let mut spells = MemorySpells::new(&std::env::var("HOME").unwrap_or_default());
    if let Some(text) = spell.as_ref().and_then(|s| spellfile::take(&s.dir)) {
        spells.carry_in(&text);
    }
    let mut last_level = 1;
    let mut report = Report::default();
    let mut kept_at: HashMap<u64, i64> = HashMap::new();
    // The repositories and plain copies are kept in the settings folder between walks (`finds.rs`).
    let mut finds = job
        .as_ref()
        .and_then(|j| j.cache_file.as_deref()?.parent())
        .map(|dir| crate::finds::FindCache::new(dir.join(crate::finds::FOUND_FILE)));
    let (mut watch, mut cpu_spells) = (Watch::new(Marks::default()), CpuSpells::default());
    let mut choice = Choice {
        dir: report_file.and_then(Path::parent).map(Path::to_path_buf),
        clock: crate::choice::Clock::default(),
        judged: 0,
        cpu_ms: 0.0,
        now: now_ms,
    };
    // Whether the Mac was hot since the last `planted-kept` line.
    let mut hot_since = false;
    let mut self_clock = crate::selfline::SelfClock::default();
    // How many process passes the present hot spell has had: the first ends the dead work, the second quits the listed apps.
    let mut hot_passes = 0u32;
    while turns.is_none_or(|n| done < n) {
        // The saved choice facts are judged on their own clock, before the walk, so a long first walk does not hold them.
        choice_turn(log, &mut choice);
        trace_peak("choice-top");
        if let Some(w) = watching.as_mut() {
            let t = w.source.now_ms();
            let reading = Reading {
                pressure: w.source.pressure(),
                cpu_pct: w.source.cpu_pct(),
            };
            if let Some(g) = w.guards.as_mut() {
                for line in g.tick(t, reading.cpu_pct, reading.pressure) {
                    log.write_object(&line);
                }
            }
            let tick = watch.tick(t, &reading);
            hot_since |= watch.mem_hot() || watch.cpu_hot();
            crate::api::note_hot(watch.mem_hot() || watch.cpu_hot());
            for line in &tick.lines {
                if line.contains("\"verdict\":\"hot\"") {
                    crate::virama::note(crate::virama::Action::HotReport);
                }
                log.write_object(line);
            }
            if let Some(reason) = tick.fast {
                log.write_object(&fast_pass(&mut *w.source, reason));
            }
            if let Some(line) = cpu_spells.tick(t, watch.cpu_hot(), watch.cpu_over_since()) {
                log.write_object(&line);
            }
        }
        if let Some(a) = alarms.as_mut() {
            for n in a.turn(now_ms(), &crate::sys::disk_is_low) {
                crate::notify::show(&n.title, &n.body);
            }
        }
        if self_clock.wants(now_ms()) {
            let r = crate::report::Reading::take();
            if let Some(line) = self_clock.due(now_ms(), r.footprint, r.peak, r.cpu_ms) {
                log.write_object(&line);
            }
        }
        // The hourly `planted-kept` check (`plantedkept.rs`): due at most once an hour, kept across restarts.
        if let Some(dir) = report_file.and_then(Path::parent) {
            let hot = hot_since;
            if crate::plantedkept::check(
                dir,
                now_ms(),
                std::process::id() as i32,
                hot,
                &|p| crate::sys::pid_path(p).is_some() || Path::new(&format!("/proc/{p}")).exists(),
                &|_| {},
            )
            .is_some()
            {
                hot_since = false;
            }
        }
        // The daily `live-rules` check (`liverules.rs`): a finished and a live item for each rule, kept across restarts.
        if let Some(dir) = report_file.and_then(Path::parent) {
            let names: Vec<&str> = crate::rulejudge::rules()
                .iter()
                .map(|r| r.name.as_str())
                .collect();
            let _ = crate::liverules::check(
                dir,
                now_ms(),
                &names,
                &crate::rulejudge::not_ported(),
                &crate::liverules::drivers(),
            );
        }
        // The second look at each removal and stop (`removalcheck.rs`), only while this engine is the one that cleans.
        if let Some(c) = procs
            .as_ref()
            .and_then(|p| p.look.as_ref())
            .and_then(|l| l.cleaner.as_ref())
            .filter(|_| !preview)
        {
            c.borrow_mut().second_look(now_ms(), &mut || {
                let uid = crate::current_uid();
                let mut list = crate::readings::processes_where(&|_| true);
                crate::readings::command_lines_where(&mut list, &|p| p.uid == uid);
                list
            });
        }
        if let Some(j) = job.as_mut() {
            last_level = pressure_event(log, last_level, (j.level)());
            // A pass the app asked for (`POST /v1/run`) is one normal pass now, as the turn that comes every `every_turns`.
            let asked = crate::api::take_run();
            if asked || done % j.every_turns.max(1) == 0 {
                let cpu0 = crate::cpu_ms();
                // Taken before the walk: what changes while it runs is replayed again after a restart.
                let mark = replay_file
                    .as_ref()
                    .and_then(|_| crate::replay::mark(&j.roots));
                // The first walk after a start takes what changed while the engine was off from the event history.
                if let Some(file) = replay_file.as_deref().filter(|_| !passed) {
                    let s = crate::replay::start(file, &j.roots);
                    // A start that lost the history keeps this walk's mark now, in case a restart cuts the walk off.
                    let _ = crate::replay::keep_at_start(file, &s, mark.as_ref());
                    log.write(&[
                        ("engine", Value::Str("rust")),
                        ("event", Value::Str("replay")),
                        ("walk", Value::Str(s.walk)),
                        ("why", Value::Str(s.why)),
                        ("changed", Value::Int(s.dirty.folders.len() as i64)),
                        ("lostRoots", Value::Int(s.dirty.lost.len() as i64)),
                        ("ms", Value::Int(s.ms as i64)),
                    ]);
                    if let Some(finds) = finds.as_mut() {
                        if s.dirty.rescan || !s.dirty.lost.is_empty() {
                            finds.outdate();
                        } else if s.walk == "replay" {
                            finds.note_replayed(&s.dirty.folders);
                        } else {
                            finds.note(&s.dirty.folders);
                        }
                    }
                    if let Some(judge) = j.judge.as_deref_mut() {
                        judge.note_events(&s.dirty);
                    }
                }
                crate::api::note_pass(true);
                // The `mb` of this pass's line is its own highest footprint, not the highest since the start.
                let mut pass_peak = crate::fullpass::PassPeak(crate::fullpass::Own);
                pass_peak.begin();
                let mark_dir = report_file.and_then(Path::parent);
                if let Some(d) = mark_dir {
                    crate::walkmark::begin(d, now_ms());
                }
                let ended = walk_once(
                    log,
                    &mut walker,
                    j,
                    &mut report,
                    &mut kept_at,
                    &mut choice,
                    finds.as_mut(),
                    last_level,
                );
                crate::api::note_pass(false);
                if let Some(d) = mark_dir {
                    crate::walkmark::end(d);
                }
                if let Some(a) = alarms.as_mut() {
                    let low = crate::sys::disk_is_low();
                    for n in a.walk_ended(now_ms(), ended.removed, &ended.reasons, low) {
                        crate::notify::show(&n.title, &n.body);
                    }
                }
                if let (Some(file), Some(mark)) = (replay_file.as_deref(), mark) {
                    let _ = crate::replay::save(file, &mark);
                }
                crate::give_back_memory();
                trace_peak("walk_once-end");
                // One line in `results.jsonl` for each full pass, beside the report file.
                if let Some(dir) = report_file.and_then(Path::parent) {
                    crate::fullpass::append(
                        dir,
                        now_ms(),
                        &crate::fullpass::Pass {
                            peak_bytes: pass_peak.end(),
                            cpu_ms: crate::cpu_ms() - cpu0,
                            first: !passed,
                            fault: false,
                        },
                    );
                }
                passed = true;
            } else {
                events_once(log, j, finds.as_mut());
                crate::give_back_memory();
                trace_peak("events_once");
            }
            transcript_turn(log, j, done);
            trace_peak("transcript_turn");
        }
        if let Some(t) = transcripts.as_mut() {
            transcripts_once(log, t, done == 0);
            trace_peak("transcripts_once");
        }
        if let Some(t) = job.as_ref().and_then(|j| j.transcripts.clone()) {
            if done % crate::consts::TRANSCRIPT_LOOK_EVERY_S == 0 {
                let cpu0 = crate::cpu_ms();
                let opened = t.borrow_mut().look();
                trace_peak("transcripts-look");
                log.write(&[
                    ("engine", Value::Str("rust")),
                    ("event", Value::Str("transcripts")),
                    ("opened", Value::Int(opened as i64)),
                    ("cpuMs", Value::Int((crate::cpu_ms() - cpu0) as i64)),
                ]);
            }
        }
        if let Some(p) = procs.as_mut() {
            if done % p.every_turns.max(1) == 0 {
                let cpu0 = crate::cpu_ms();
                let list = (p.read)();
                let seen: Vec<Seen> = list.iter().map(Seen::from).collect();
                spells.saw_processes(&seen);
                trace_peak("processes");
                log.write(&[
                    ("engine", Value::Str("rust")),
                    ("event", Value::Str("processes")),
                    ("candidates", Value::Int(list.len() as i64)),
                    ("cpuMs", Value::Int((crate::cpu_ms() - cpu0) as i64)),
                ]);
                if let (Some(l), false) = (p.look.as_mut(), list.is_empty()) {
                    let cpu0 = crate::cpu_ms();
                    let all = (l.all)();
                    trace_peak("look-all");
                    let total = all.len();
                    // The Virama steps the judge does not take: the listed apps quit in the second pass of a hot
                    // spell, and the run caps are checked every pass. Both read the list before the judge takes it.
                    let hot_now = watch.mem_hot() || watch.cpu_hot();
                    hot_passes = if hot_now { hot_passes + 1 } else { 0 };
                    let acting = l.cleaner.clone().filter(|_| !preview);
                    let vconf = l.source.virama_conf().clone();
                    let to_quit = if acting.is_some() && hot_passes == 2 {
                        let home = std::env::var("HOME").unwrap_or_default();
                        crate::virama::open_listed(&vconf.quit_apps, &all, &home)
                    } else {
                        Vec::new()
                    };
                    let capped = if acting.is_some() && !vconf.kind_caps.is_empty() {
                        Some((l.source.cap_runs(&all), all.clone()))
                    } else {
                        None
                    };
                    l.source.set_heat(watch.mem_hot(), watch.cpu_hot());
                    l.source.set_critical_since(watch.critical_since());
                    let now = now_ms();
                    let judged = match l.cleaner.clone() {
                        None if l.owners.is_none() => l.source.judge_processes(&list, all),
                        cleaner => {
                            let mut set = l
                                .owners
                                .as_ref()
                                .map(|paths| crate::owners::set::OwnerSet::load(paths, &all));
                            let mut owner = |p: &crate::types::Process| match set.as_mut() {
                                Some(s) => s.of_process_all(p),
                                None => crate::types::OwnerAnswer::Unknown,
                            };
                            let mut lines = Vec::new();
                            if let Some(c) = cleaner.as_ref() {
                                c.borrow_mut().begin_unmatched_processes();
                            }
                            let mut act = |p: &crate::types::Process, v: &crate::types::Verdict| {
                                if let Some(c) = cleaner.as_ref() {
                                    let mut c = c.borrow_mut();
                                    let why = match v {
                                        crate::types::Verdict::Remove(w)
                                        | crate::types::Verdict::Pause(w)
                                        | crate::types::Verdict::Keep(w) => w,
                                    };
                                    let rule = crate::clean::rule_of_why(why);
                                    if crate::clean::is_no_rule(rule, why) {
                                        c.note_unmatched_process(p);
                                    }
                                    lines.extend(c.act_process(p, v, rule, now));
                                }
                            };
                            let judged = l
                                .source
                                .judge_processes_with(&list, all, &mut owner, &mut act);
                            for line in &lines {
                                log.write_object(line);
                            }
                            if let Some(line) = cleaner.and_then(|c| c.borrow_mut().day_line(now)) {
                                log.write_object(&line);
                            }
                            judged
                        }
                    };
                    if let Some(c) = acting.as_ref() {
                        let mut c = c.borrow_mut();
                        let cause = if watch.mem_hot() { "memory" } else { "cpu" };
                        if let Some(line) = c.quit_listed_apps(&to_quit, cause) {
                            log.write_object(&line);
                        }
                        if let Some((runs, live)) = capped.as_ref() {
                            for line in c.cap_check(runs, live, hot_now) {
                                log.write_object(&line);
                            }
                        }
                    }
                    trace_peak("look-judged");
                    crate::give_back_memory();
                    log.write(&[
                        ("engine", Value::Str("rust")),
                        ("event", Value::Str("look")),
                        ("asked", Value::Int(judged.asked as i64)),
                        ("kept", Value::Int(judged.kept as i64)),
                        ("processes", Value::Int(total as i64)),
                        ("filesRead", Value::Int(l.source.files_read as i64)),
                        ("cpuMs", Value::Int((crate::cpu_ms() - cpu0) as i64)),
                    ]);
                }
            }
        }
        for o in owners.iter_mut() {
            if done % o.every_turns.max(1) == 0 {
                let cpu0 = crate::cpu_ms();
                let asked = (o.pass)();
                trace_peak(o.name);
                log.write(&[
                    ("engine", Value::Str("rust")),
                    ("event", Value::Str("owners")),
                    ("reader", Value::Str(o.name)),
                    ("asked", Value::Int(asked as i64)),
                    ("cpuMs", Value::Int((crate::cpu_ms() - cpu0) as i64)),
                ]);
            }
        }
        if let Some(s) = spell.as_mut() {
            let pressure = (s.level)().and_then(Pressure::from_level);
            trace_peak("spells");
            if let Some(line) = spells.update(now_ms(), pressure) {
                crate::virama::note(crate::virama::Action::MemorySpellReport);
                log.write_object(&line);
            }
        }
        choice_turn(log, &mut choice);
        crate::api::serve(wait);
        done += 1;
        report.turns = done;
        if let Some(file) = report_file {
            crate::report::write_if_due(&report, file, now_ms());
        }
    }
    if let Some(s) = spell.as_ref() {
        let now = now_ms();
        // A spell still carried (no reading came) is kept as it was; an open one was hot up to the stop.
        if let Some(text) = spells.carry_json(now) {
            let _ = spellfile::save(&s.dir, &text);
        }
    }
    crate::api::detach();
    log.write(&[
        ("engine", Value::Str("rust")),
        ("event", Value::Str("stop")),
        ("turns", Value::Int(done as i64)),
    ]);
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_process_job_logs_the_candidates_every_its_turns() {
        let mut log = Log::new(Vec::new());
        let mut read = || vec![crate::types::Process::default(); 2];
        let procs = ProcessJob {
            every_turns: 2,
            read: &mut read,
            look: None,
        };
        run_jobs(
            &mut log,
            Some(4),
            Duration::ZERO,
            None,
            Some(procs),
            None,
            None,
            None,
        );
        let text = String::from_utf8(log.into_inner()).unwrap();
        assert_eq!(text.matches("\"event\":\"processes\"").count(), 2);
        assert!(text.contains("\"candidates\":2"));
    }

    #[test]
    fn the_look_job_puts_the_candidates_to_the_judge_and_reads_no_file() {
        let mut log = Log::new(Vec::new());
        let mut read = || vec![crate::types::Process::default(); 2];
        let mut all = || vec![crate::types::Process::default(); 5];
        let procs = ProcessJob {
            every_turns: 1,
            read: &mut read,
            look: Some(LookJob {
                source: crate::lookloop::LookSource::new(None, 501),
                all: &mut all,
                owners: None,
                cleaner: None,
            }),
        };
        run_jobs(
            &mut log,
            Some(2),
            Duration::ZERO,
            None,
            Some(procs),
            None,
            None,
            None,
        );
        let text = String::from_utf8(log.into_inner()).unwrap();
        let looks: Vec<&str> = text.lines().filter(|l| l.contains("\"look\"")).collect();
        assert_eq!(looks.len(), 2, "{text}");
        assert!(looks[0].contains("\"asked\":2") && looks[0].contains("\"kept\":2"));
        assert!(looks[0].contains("\"processes\":5") && looks[0].contains("\"filesRead\":0"));
    }

    #[test]
    fn run_all_runs_the_owner_readers_it_is_given() {
        let mut log = Log::new(Vec::new());
        let mut pass = || 4usize;
        let owners = vec![OwnerJob {
            name: "process",
            every_turns: 1,
            pass: &mut pass,
        }];
        run_all(
            &mut log,
            Some(2),
            Duration::ZERO,
            None,
            None,
            None,
            owners,
            None,
            None,
            None,
        );
        let text = String::from_utf8(log.into_inner()).unwrap();
        assert_eq!(text.matches("\"reader\":\"process\"").count(), 2, "{text}");
    }

    #[test]
    fn each_owner_reader_runs_at_its_own_pass() {
        let mut log = Log::new(Vec::new());
        let (mut fast, mut slow) = (|| 3usize, || 1usize);
        let owners = vec![
            OwnerJob {
                name: "desktop",
                every_turns: 2,
                pass: &mut fast,
            },
            OwnerJob {
                name: "headless",
                every_turns: 5,
                pass: &mut slow,
            },
        ];
        run_inner(
            &mut log,
            Some(5),
            Duration::ZERO,
            None,
            None,
            None,
            owners,
            None,
            None,
            None,
        );
        let text = String::from_utf8(log.into_inner()).unwrap();
        assert_eq!(text.matches("\"reader\":\"desktop\"").count(), 3);
        assert_eq!(text.matches("\"reader\":\"headless\"").count(), 1);
        assert!(text.contains("\"asked\":3"));
    }

    #[test]
    fn the_transcript_job_reads_on_the_first_turn_and_when_the_stream_names_something() {
        let mut turn = 0;
        let mut events = move || {
            turn += 1;
            if turn == 3 {
                Dirty {
                    folders: vec!["/h/a".into()],
                    rescan: false,
                    ..Dirty::default()
                }
            } else {
                Dirty::default()
            }
        };
        let mut calls = 0;
        let mut refresh = || {
            calls += 1;
            7
        };
        let job = TranscriptJob {
            events: &mut events,
            refresh: &mut refresh,
        };
        let mut log = Log::new(Vec::new());
        run_all(
            &mut log,
            Some(5),
            Duration::ZERO,
            None,
            None,
            None,
            Vec::new(),
            Some(job),
            None,
            None,
        );
        let text = String::from_utf8(log.into_inner()).unwrap();
        let lines: Vec<&str> = text
            .lines()
            .filter(|l| l.contains("\"transcripts\""))
            .collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert!(lines[0].contains("\"named\":0") && lines[1].contains("\"named\":1"));
        assert!(lines[1].contains("\"opened\":7"));
        assert_eq!(calls, 2);
    }

    #[test]
    fn the_process_turn_loads_no_session_reader() {
        // Loading the readers at each process turn held about 2.9 MB at the engine's highest, for a count that only
        // went to the log, so the turn logs the candidates and nothing about readers.
        let mut log = Log::new(Vec::new());
        let mut read = || vec![crate::types::Process::default()];
        let procs = ProcessJob {
            every_turns: 1,
            read: &mut read,
            look: None,
        };
        run_jobs(
            &mut log,
            Some(1),
            Duration::ZERO,
            None,
            Some(procs),
            None,
            None,
            None,
        );
        let text = String::from_utf8(log.into_inner()).unwrap();
        assert!(text.contains("\"event\":\"processes\""), "{text}");
        for gone in ["readers", "\"mine\"", "\"over\"", "notMine", "unknown"] {
            assert!(!text.contains(gone), "{gone}: {text}");
        }
    }

    #[test]
    fn the_empty_loop_logs_start_and_stop_and_counts_its_turns() {
        let mut log = Log::new(Vec::new());
        assert_eq!(run(&mut log, Some(3), Duration::ZERO), 3);
        let text = String::from_utf8(log.into_inner()).unwrap();
        assert_eq!(text.lines().count(), 2);
        assert!(text.contains("\"turns\":3"));
    }

    #[test]
    fn a_turn_with_the_report_costs_under_one_ms_of_cpu_and_starts_no_program() {
        // One turn a second at 1 ms of CPU is 0.1 percent of a core, a tenth of the 1 percent bar.
        // The source scan allows no folder removal, so the file sits in the temp folder under a fixed name.
        let file = std::env::temp_dir().join(format!("sj-turn-cpu-{}.json", std::process::id()));
        let mut log = Log::new(Vec::new());
        let turns = 300;
        let before = crate::thread_cpu_ms();
        run_jobs(
            &mut log,
            Some(turns),
            Duration::ZERO,
            None,
            None,
            None,
            Some(&file),
            None,
        );
        let spent = crate::thread_cpu_ms() - before;
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(spent < turns as f64, "{spent} ms of CPU for {turns} turns");
        // The count is process-wide and other tests in this process start git, so only its presence is checked here.
        assert!(text.contains("\"programsStarted\":"), "{text}");
        // The gate keeps the file at the first turn: 300 turns inside ten seconds write it once.
        assert!(text.contains("\"turns\":1,"), "{text}");
    }

    #[test]
    fn the_choice_pass_runs_before_the_first_walk_ends() {
        let dir = std::env::temp_dir().join(format!("sj-run-choice-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("root/a")).unwrap();
        std::fs::write(
            dir.join(crate::choice::FACTS),
            "{\"id\":\"1\",\"kind\":\"folder\",\"name\":\"build-1\",\"read\":true,\"owner\":\"over\",\"stop\":0}\n",
        )
        .unwrap();
        let out = dir.join(crate::choice::OUT);
        let (seen, calls) = (std::cell::Cell::new(false), std::cell::Cell::new(0));
        let mut level = || {
            calls.set(calls.get() + 1);
            seen.set(seen.get() || out.exists());
            None
        };
        let mut rest = |_: Duration| ();
        let job = WalkJob {
            roots: vec![dir.join("root").to_string_lossy().into_owned()],
            scratch_root: None,
            temp_roots: None,
            top_names: None,
            // Turn counts never line up with the choice clock: one walk, at turn 0, the only turn.
            every_turns: 7,
            cache_file: None,
            owns_cache: false,
            look: None,
            rest: &mut rest,
            level: &mut level,
            events: None,
            judge: None,
            transcripts: None,
            ask: None,
            look_rules: None,
        };
        let mut log = Log::new(Vec::new());
        let report = dir.join("rust-report.json");
        run_jobs(
            &mut log,
            Some(1),
            Duration::ZERO,
            Some(job),
            None,
            None,
            Some(&report),
            None,
        );
        assert!(calls.get() > 0, "the walk never asked");
        assert!(
            seen.get(),
            "choice-rust.jsonl did not exist while the walk ran"
        );
        let text = String::from_utf8(log.into_inner()).unwrap();
        assert!(text.contains("\"event\":\"choices\""), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn each_full_walk_adds_one_full_pass_line_and_only_the_first_is_marked() {
        let dir = std::env::temp_dir().join(format!("sj-run-fullpass-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("root/a")).unwrap();
        let (mut rest, mut level) = (|_: Duration| (), || None);
        let job = WalkJob {
            roots: vec![dir.join("root").to_string_lossy().into_owned()],
            scratch_root: None,
            temp_roots: None,
            top_names: None,
            every_turns: 1,
            cache_file: None,
            owns_cache: false,
            look: None,
            rest: &mut rest,
            level: &mut level,
            events: None,
            judge: None,
            transcripts: None,
            ask: None,
            look_rules: None,
        };
        let mut log = Log::new(Vec::new());
        let report = dir.join("rust-report.json");
        run_jobs(
            &mut log,
            Some(2),
            Duration::ZERO,
            Some(job),
            None,
            None,
            Some(&report),
            None,
        );
        let text = std::fs::read_to_string(dir.join(crate::fullpass::FILE)).unwrap();
        let lines: Vec<&str> = text
            .lines()
            .filter(|l| l.contains("\"check\":\"full-pass\""))
            .collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert!(lines[0].contains("\"check\":\"full-pass\",\"engine\":\"rust\""));
        assert!(lines[0].contains("\"first\":true") && lines[1].contains("\"first\":false"));
        // The walk line holds the time, the peak memory, the pressure level, the removals and the build.
        let out = String::from_utf8(log.into_inner()).unwrap();
        let walk = out
            .lines()
            .find(|l| l.contains("\"event\":\"walk\""))
            .unwrap();
        for key in [
            "\"ms\":",
            "\"peakBytes\":",
            "\"memoryPressure\":\"normal\"",
            "\"removed\":0",
            "\"build\":",
        ] {
            assert!(walk.contains(key), "{key} missing in {walk}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_start_line_says_preview_false_while_the_setting_names_rust() {
        let dir = std::env::temp_dir().join(format!("sj-run-mode-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let report = dir.join("rust-report.json");
        let start = |setting: Option<&str>| {
            let file = dir.join(crate::settings::SETTINGS_FILE);
            match setting {
                Some(t) => std::fs::write(&file, t).unwrap(),
                None => {
                    let _ = std::fs::remove_file(&file);
                }
            }
            let mut log = Log::new(Vec::new());
            run_jobs(
                &mut log,
                Some(1),
                Duration::ZERO,
                None,
                None,
                None,
                Some(&report),
                None,
            );
            String::from_utf8(log.into_inner()).unwrap()
        };
        assert!(start(Some("{\"engine\":\"rust\"}")).contains("\"preview\":false"));
        assert!(start(None).contains("\"preview\":false"));
        assert!(start(Some("{\"engine\":\"node\"}")).contains("\"preview\":true"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_long_walk_that_crosses_the_clock_twice_judges_the_facts_added_during_it() {
        use std::cell::Cell;
        thread_local!(static T: Cell<i64> = const { Cell::new(0) });
        let dir = std::env::temp_dir().join(format!("sj-run-choice2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("root/a")).unwrap();
        std::fs::write(dir.join(crate::choice::FACTS), "").unwrap();
        let facts = dir.join(crate::choice::FACTS);
        let added = Cell::new(0);
        let mut level = || Some(4);
        // Each question outlasts a slice, so the walk rests before the second and the third.
        struct Slow;
        impl Judge for Slow {
            fn begin(&mut self) {}
            fn ask(&mut self, _: &str) -> Verdict {
                std::thread::sleep(Duration::from_millis(60));
                Verdict::keep("made up")
            }
        }
        let mut slow = Slow;
        for n in ["a", "b", "c"] {
            std::fs::create_dir_all(dir.join("scratch/s").join(n)).unwrap();
        }
        let mut rest = |_: Duration| {
            // One minute and a bit passes, and Node saves one more fact.
            T.with(|t| t.set(t.get() + 61_000));
            added.set(added.get() + 1);
            let line = format!(
                "{{\"id\":\"{:04}\",\"kind\":\"folder\",\"name\":\"b\",\"read\":true,\"owner\":\"over\",\"stop\":0}}\n",
                added.get()
            );
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(&facts)
                .unwrap();
            std::io::Write::write_all(&mut f, line.as_bytes()).unwrap();
        };
        let mut job = WalkJob {
            roots: vec![dir.join("root").to_string_lossy().into_owned()],
            scratch_root: Some(dir.join("scratch").to_string_lossy().into_owned()),
            temp_roots: None,
            top_names: None,
            every_turns: 1,
            cache_file: None,
            owns_cache: false,
            look: None,
            rest: &mut rest,
            level: &mut level,
            events: None,
            judge: Some(&mut slow),
            transcripts: None,
            ask: None,
            look_rules: None,
        };
        let mut choice = Choice {
            dir: Some(dir.clone()),
            clock: crate::choice::Clock::default(),
            judged: 0,
            cpu_ms: 0.0,
            now: || T.with(Cell::get),
        };
        let mut log = Log::new(Vec::new());
        let mut walker = Walker::new();
        let mut report = Report::default();
        walk_once(
            &mut log,
            &mut walker,
            &mut job,
            &mut report,
            &mut HashMap::new(),
            &mut choice,
            None,
            1,
        );
        assert!(added.get() >= 2, "the walk rested {} times", added.get());
        let out = std::fs::read_to_string(dir.join(crate::choice::OUT)).unwrap();
        assert_eq!(out.lines().count(), added.get(), "{out}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn turns_between_walks_log_what_the_event_stream_named() {
        let root = std::env::temp_dir().join(format!("sj-run-ev-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("a")).unwrap();
        let r = root.to_str().unwrap().to_string();
        let (mut rest, mut level) = (|_: Duration| (), || None);
        let mut turn = 0;
        let (a, rr) = (root.join("a"), r.clone());
        let mut events = move || {
            turn += 1;
            match turn {
                // Turn 2: a folder appears and the stream names its parent. Turn 3: lost events.
                1 => {
                    std::fs::create_dir(a.join("n")).unwrap();
                    Dirty {
                        folders: vec![format!("{rr}/a")],
                        rescan: false,
                        ..Dirty::default()
                    }
                }
                2 => Dirty {
                    folders: vec![],
                    rescan: true,
                    ..Dirty::default()
                },
                _ => Dirty::default(),
            }
        };
        let job = WalkJob {
            roots: vec![r],
            scratch_root: None,
            temp_roots: None,
            top_names: None,
            every_turns: 100,
            cache_file: None,
            owns_cache: false,
            look: None,
            rest: &mut rest,
            level: &mut level,
            events: Some(&mut events),
            judge: None,
            transcripts: None,
            ask: None,
            look_rules: None,
        };
        let mut log = Log::new(Vec::new());
        run_with(&mut log, Some(4), Duration::ZERO, Some(job));
        let text = String::from_utf8(log.into_inner()).unwrap();
        let lines: Vec<&str> = text.lines().filter(|l| l.contains("\"events\"")).collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert!(lines[0].contains("\"named\":1") && lines[0].contains("\"rescan\":false"));
        // Nothing is counted while the stream feeds the loop: no walk or events line has a folder count.
        assert!(
            !text.contains("\"folders\"") && !text.contains("\"opened\""),
            "{text}"
        );
        assert!(lines[1].contains("\"rescan\":true"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_walk_asks_about_the_scratch_folders_and_the_plain_copies_too() {
        let root = std::env::temp_dir().join(format!("sj-run-cands-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in [
            "code/copy",
            "code/repo/.git",
            "scratch/-w/s1",
            "scratch/s/7",
        ] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        std::fs::write(root.join("code/copy/a.txt"), "").unwrap();
        let code = root.join("code").to_string_lossy().into_owned();
        let (mut rest, mut level) = (|_: Duration| (), || None);
        let mut top = |_: &str| Some(vec!["a.txt".to_string()]);
        let job = WalkJob {
            roots: vec![code],
            scratch_root: Some(root.join("scratch").to_string_lossy().into_owned()),
            temp_roots: None,
            top_names: Some(&mut top),
            every_turns: 100,
            cache_file: None,
            rest: &mut rest,
            level: &mut level,
            events: None,
            look: None,
            owns_cache: false,
            judge: None,
            transcripts: None,
            ask: None,
            look_rules: None,
        };
        let mut log = Log::new(Vec::new());
        run_with(&mut log, Some(1), Duration::ZERO, Some(job));
        let text = String::from_utf8(log.into_inner()).unwrap();
        // One plain copy and two scratch folders; the repository's own checkout is never a candidate.
        assert!(text.contains("\"candidates\":3"), "{text}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_loop_turn_asks_the_transcript_reader_and_trusts_the_folders_the_stream_did_not_name() {
        use crate::owners::transcripts::Transcripts;
        let root = std::env::temp_dir().join(format!("sj-run-ask-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["a", "b"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
            std::fs::write(root.join(d).join("s1.jsonl"), "{}\n").unwrap();
        }
        let r = root.to_str().unwrap().to_string();
        let mut t = Transcripts::new(&r, None);
        t.attach_events();
        let _ = t.short_scratches_of("s1", &[]);
        t.end_look();
        let t = std::rc::Rc::new(std::cell::RefCell::new(t));
        let (mut rest, mut level) = (|_: Duration| (), || None);
        let rr = r.clone();
        let mut turn = 0;
        let mut events = move || {
            turn += 1;
            if turn == 1 {
                std::thread::sleep(Duration::from_millis(30));
                std::fs::write(std::path::Path::new(&rr).join("a/s2.jsonl"), "{}\n").unwrap();
            }
            Dirty {
                folders: vec![format!("{rr}/a")],
                lost: Vec::new(),
                rescan: false,
                files: vec![],
                files_lost: false,
                records: vec![],
                ..Dirty::default()
            }
        };
        let mut ask = |t: &mut Transcripts| t.short_scratches_of("s1", &[]).1.len() + 5;
        let job = WalkJob {
            roots: vec![r],
            top_names: None,
            every_turns: 100,
            cache_file: None,
            owns_cache: false,
            look: None,
            rest: &mut rest,
            level: &mut level,
            events: Some(&mut events),
            judge: None,
            transcripts: Some(t.clone()),
            ask: Some(TranscriptAsk {
                every_turns: 1,
                ask: &mut ask,
            }),
            look_rules: None,
            scratch_root: None,
            temp_roots: None,
        };
        let mut log = Log::new(Vec::new());
        run_with(&mut log, Some(3), Duration::ZERO, Some(job));
        let text = String::from_utf8(log.into_inner()).unwrap();
        let lines: Vec<&str> = text
            .lines()
            .filter(|l| l.contains("\"event\":\"transcripts\"") && l.contains("\"answers\""))
            .collect();
        assert_eq!(lines.len(), 3, "{text}");
        // Turn 0: no folder changed, so both folders are trusted with no look.
        assert!(
            lines[0].contains("\"answers\":5") && lines[0].contains("\"trusted\":2"),
            "{}",
            lines[0]
        );
        // Turn 1: the stream named `a`, which got a file: it is opened, `b` is trusted.
        assert!(
            lines[1].contains("\"opened\":1") && lines[1].contains("\"trusted\":1"),
            "{}",
            lines[1]
        );
        // Turn 2: `a` is named again but did not change: nothing is opened.
        assert!(lines[2].contains("\"opened\":0"), "{}", lines[2]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_repeat_look_that_says_what_the_last_line_said_writes_no_line() {
        use crate::owners::transcripts::Transcripts;
        let root = std::env::temp_dir().join(format!("sj-run-quiet-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let t = Transcripts::new(root.to_str().unwrap(), None);
        let t = std::rc::Rc::new(std::cell::RefCell::new(t));
        let (mut rest, mut level) = (|_: Duration| (), || None);
        let mut answers = 5;
        let mut ask = |_: &mut Transcripts| {
            answers += usize::from(answers == 5);
            answers
        };
        let job = WalkJob {
            roots: vec![],
            top_names: None,
            every_turns: u64::MAX,
            cache_file: None,
            owns_cache: false,
            look: None,
            level: &mut level,
            rest: &mut rest,
            events: None,
            judge: None,
            transcripts: Some(t),
            ask: Some(TranscriptAsk {
                every_turns: 1,
                ask: &mut ask,
            }),
            look_rules: None,
            scratch_root: None,
            temp_roots: None,
        };
        let mut log = Log::new(Vec::new());
        run_with(&mut log, Some(5), Duration::ZERO, Some(job));
        let text = String::from_utf8(log.into_inner()).unwrap();
        let lines: Vec<&str> = text
            .lines()
            .filter(|l| l.contains("\"event\":\"transcripts\"") && l.contains("\"answers\""))
            .collect();
        // Turn 0 says 6 answers; the four repeats say the same and write nothing.
        assert_eq!(lines.len(), 1, "{text}");
        assert!(lines[0].contains("\"answers\":6"), "{}", lines[0]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_repeat_turn_with_no_change_does_not_ask_the_reader_again() {
        use crate::owners::transcripts::Transcripts;
        let root = std::env::temp_dir().join(format!("sj-run-noask-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mut t = Transcripts::for_loop(root.to_str().unwrap(), None);
        t.attach_file_events();
        t.keep_answers();
        let t = std::rc::Rc::new(std::cell::RefCell::new(t));
        let (mut rest, mut level) = (|_: Duration| (), || None);
        let mut asked = 0;
        let mut ask = |t: &mut Transcripts| {
            asked += 1;
            t.short_scratches_shared("s1", &[]).1.len()
        };
        let job = WalkJob {
            roots: vec![],
            top_names: None,
            every_turns: u64::MAX,
            cache_file: None,
            owns_cache: false,
            look: None,
            level: &mut level,
            rest: &mut rest,
            events: None,
            judge: None,
            transcripts: Some(t),
            ask: Some(TranscriptAsk {
                every_turns: 1,
                ask: &mut ask,
            }),
            look_rules: None,
            scratch_root: None,
            temp_roots: None,
        };
        let mut log = Log::new(Vec::new());
        run_with(&mut log, Some(6), Duration::ZERO, Some(job));
        assert_eq!(asked, 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_event_stream_also_feeds_the_transcript_reader() {
        use crate::owners::transcripts::Transcripts;
        let root = std::env::temp_dir().join(format!("sj-run-tr-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("a")).unwrap();
        std::fs::write(root.join("a/s1.jsonl"), "{}\n").unwrap();
        let r = root.to_str().unwrap().to_string();
        let mut t = Transcripts::new(&r, None);
        t.attach_events();
        let t = std::rc::Rc::new(std::cell::RefCell::new(t));
        assert!(t.borrow_mut().short_scratches_of("s1", &[]).1.is_empty());
        let first = t.borrow().folders_read;
        let (mut rest, mut level) = (|_: Duration| (), || None);
        let mut turn = 0;
        let rr = r.clone();
        let mut events = move || {
            turn += 1;
            match turn {
                1 => {
                    std::thread::sleep(Duration::from_millis(30));
                    std::fs::write(std::path::Path::new(&rr).join("a/s2.jsonl"), "{}\n").unwrap();
                    Dirty {
                        folders: vec![format!("{rr}/a")],
                        rescan: false,
                        ..Dirty::default()
                    }
                }
                _ => Dirty::default(),
            }
        };
        let job = WalkJob {
            roots: vec![r],
            scratch_root: None,
            temp_roots: None,
            top_names: None,
            every_turns: 100,
            cache_file: None,
            owns_cache: false,
            look: None,
            rest: &mut rest,
            level: &mut level,
            events: Some(&mut events),
            judge: None,
            transcripts: Some(t.clone()),
            ask: None,
            look_rules: None,
        };
        let mut log = Log::new(Vec::new());
        run_with(&mut log, Some(3), Duration::ZERO, Some(job));
        t.borrow_mut().end_look();
        let _ = t.borrow_mut().short_scratches_of("s2", &[]);
        assert_eq!(
            t.borrow().folders_read,
            first + 1,
            "only the folder the stream named is read"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_loop_takes_a_transcript_look_and_logs_the_folders_it_opened() {
        use crate::owners::transcripts::Transcripts;
        let root = std::env::temp_dir().join(format!("sj-run-look-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("a")).unwrap();
        std::fs::write(root.join("a/s1.jsonl"), "{}\n").unwrap();
        let r = root.to_str().unwrap().to_string();
        let t = std::rc::Rc::new(std::cell::RefCell::new(Transcripts::new(&r, None)));
        t.borrow_mut().attach_events();
        let (mut rest, mut level) = (|_: Duration| (), || None);
        let mut events = Dirty::default;
        let job = WalkJob {
            roots: vec![r],
            top_names: None,
            every_turns: 100,
            cache_file: None,
            owns_cache: false,
            look: None,
            rest: &mut rest,
            level: &mut level,
            events: Some(&mut events),
            judge: None,
            transcripts: Some(t.clone()),
            ask: None,
            look_rules: None,
            scratch_root: None,
            temp_roots: None,
        };
        let mut log = Log::new(Vec::new());
        run_with(&mut log, Some(1), Duration::ZERO, Some(job));
        let text = String::from_utf8(log.into_inner()).unwrap();
        assert!(text.contains("\"event\":\"transcripts\""), "{text}");
        assert!(t.borrow().folders_read > 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_made_up_pressure_event_logs_one_line_with_time_and_level() {
        let mut log = Log::new(Vec::new());
        let mut last = 1;
        for level in [Some(1), Some(2), Some(2), None, Some(4), Some(1)] {
            last = pressure_event(&mut log, last, level);
        }
        let text = String::from_utf8(log.into_inner()).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].starts_with("{\"at\":\"20"));
        assert!(lines[0].contains("\"event\":\"pressure\",\"level\":\"warn\""));
        assert!(lines[1].contains("\"level\":\"critical\""));
        assert!(lines[2].contains("\"level\":\"normal\""));
    }

    struct NoAsk;
    impl Judge for NoAsk {
        fn begin(&mut self) {}
        fn ask(&mut self, _: &str) -> Verdict {
            Verdict::keep("asked")
        }
    }

    /// One walk over a root with one repository whose cache entry is a look keep made under `kept_under`; the rules
    /// print of the walk is `[[],0]`. Gives the `walk` line.
    fn walk_with_look_keep(tag: &str, kept_under: &str) -> String {
        let root = std::env::temp_dir().join(format!("sj-run-lk-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("r1/.git/worktrees/w1")).unwrap();
        std::fs::create_dir_all(root.join("w1")).unwrap();
        let r = root.to_str().unwrap().to_string();
        std::fs::write(root.join("settings.json"), "{\"engine\":\"rust\"}").unwrap();
        std::fs::write(
            root.join("r1/.git/worktrees/w1/gitdir"),
            format!("{r}/w1/.git\n"),
        )
        .unwrap();
        let cache = root.join("cache.json");
        std::fs::write(
            &cache,
            format!(
                "{{\"format\":4,\"keeps\":[{{\"look\":\"{kept_under}\",\"rule\":\"worktrees\",\"verdict\":\"keep\"}}]}}\n{{{}:{{\"w1\":0}}}}",
                crate::json::Json::Str(r.clone()).render()
            ),
        )
        .unwrap();
        let (mut rest, mut level) = (|_: Duration| (), || None);
        let mut rules = || "[[],0]".to_string();
        let mut judge = NoAsk;
        let job = WalkJob {
            roots: vec![r],
            scratch_root: None,
            temp_roots: None,
            top_names: None,
            every_turns: 100,
            cache_file: Some(cache),
            rest: &mut rest,
            level: &mut level,
            events: None,
            look: None,
            owns_cache: false,
            judge: Some(&mut judge),
            transcripts: None,
            ask: None,
            look_rules: Some(&mut rules),
        };
        let mut log = Log::new(Vec::new());
        run_with(&mut log, Some(1), Duration::ZERO, Some(job));
        let text = String::from_utf8(log.into_inner()).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        text.lines()
            .find(|l| l.contains("\"event\":\"walk\""))
            .unwrap_or_default()
            .to_string()
    }

    /// One walk over a root with one repository (no worktree) and a scratch folder `s/7`, whose cache entry is a look
    /// keep recorded under `rule`; the rules print of the walk is `[[],0]`. Gives the `walk` line.
    fn walk_with_scratch_keep(tag: &str, rule: &str) -> String {
        let root = std::env::temp_dir().join(format!("sj-run-sk-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("code/r1/.git")).unwrap();
        std::fs::create_dir_all(root.join("scratch/s/7")).unwrap();
        let code = root.join("code").to_string_lossy().into_owned();
        let scratch = root.join("scratch");
        let real = std::fs::canonicalize(&scratch).unwrap();
        let cache = root.join("cache.json");
        let own = crate::lookprint::look_print(true, true, Some("[[],0]"), false);
        std::fs::write(
            &cache,
            format!(
                "{{\"format\":4,\"keeps\":[{{\"look\":\"{own}\",\"rule\":\"{rule}\",\"verdict\":\"keep\"}}]}}\n{{{}:{{\"s/7\":0}}}}",
                crate::json::Json::Str(real.to_string_lossy().into_owned()).render()
            ),
        )
        .unwrap();
        let (mut rest, mut level) = (|_: Duration| (), || None);
        let mut rules = || "[[],0]".to_string();
        let mut judge = NoAsk;
        let job = WalkJob {
            roots: vec![code],
            scratch_root: Some(scratch.to_string_lossy().into_owned()),
            temp_roots: None,
            top_names: None,
            every_turns: 100,
            cache_file: Some(cache),
            rest: &mut rest,
            level: &mut level,
            events: None,
            look: None,
            owns_cache: false,
            judge: Some(&mut judge),
            transcripts: None,
            ask: None,
            look_rules: Some(&mut rules),
        };
        let mut log = Log::new(Vec::new());
        run_with(&mut log, Some(1), Duration::ZERO, Some(job));
        let text = String::from_utf8(log.into_inner()).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        text.lines()
            .find(|l| l.contains("\"event\":\"walk\""))
            .unwrap_or_default()
            .to_string()
    }

    /// A judge that names the owner of every folder.
    struct Names;
    impl Judge for Names {
        fn begin(&mut self) {}
        fn ask(&mut self, _: &str) -> Verdict {
            Verdict::keep("asked")
        }
        fn owner_of(&mut self, _: &str) -> Option<(String, String)> {
            Some(("agent-x".to_string(), "sess-1".to_string()))
        }
    }

    #[test]
    fn a_folder_the_cache_answered_is_written_to_the_status_with_its_agent_and_session() {
        let root = std::env::temp_dir().join(format!("sj-run-hs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("code/r1/.git")).unwrap();
        std::fs::create_dir_all(root.join("scratch/s/7")).unwrap();
        std::fs::write(root.join("settings.json"), "{\"engine\":\"rust\"}").unwrap();
        let code = root.join("code").to_string_lossy().into_owned();
        let scratch = root.join("scratch");
        let real = std::fs::canonicalize(&scratch).unwrap();
        let cache = root.join("cache.json");
        let own = crate::lookprint::look_print(true, true, Some("[[],0]"), false);
        std::fs::write(
            &cache,
            format!(
                "{{\"format\":4,\"keeps\":[{{\"look\":\"{own}\",\"rule\":\"session-scratch\",\"verdict\":\"keep\"}}]}}\n{{{}:{{\"s/7\":0}}}}",
                crate::json::Json::Str(real.to_string_lossy().into_owned()).render()
            ),
        )
        .unwrap();
        let (mut rest, mut level) = (|_: Duration| (), || None);
        let mut rules = || "[[],0]".to_string();
        let mut judge = Names;
        let job = WalkJob {
            roots: vec![code],
            scratch_root: Some(scratch.to_string_lossy().into_owned()),
            temp_roots: None,
            top_names: None,
            every_turns: 100,
            cache_file: Some(cache),
            rest: &mut rest,
            level: &mut level,
            events: None,
            look: None,
            owns_cache: false,
            judge: Some(&mut judge),
            transcripts: None,
            ask: None,
            look_rules: Some(&mut rules),
        };
        let mut log = Log::new(Vec::new());
        run_with(&mut log, Some(1), Duration::ZERO, Some(job));
        let walk = String::from_utf8(log.into_inner()).unwrap();
        let status = std::fs::read_to_string(root.join("status.json")).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&root);
        assert!(walk.contains("\"cached\":1"), "{walk}");
        assert!(
            status.contains("\"agent\":\"agent-x\"") && status.contains("\"session\":\"sess-1\""),
            "{status}"
        );
    }

    #[test]
    fn a_look_keep_answers_only_under_the_rule_that_found_the_folder() {
        let same = walk_with_scratch_keep("same", "session-scratch");
        assert!(
            same.contains("\"cached\":1") && same.contains("\"checked\":0"),
            "{same}"
        );
        let other = walk_with_scratch_keep("other", "worktrees");
        assert!(
            other.contains("\"cached\":0") && other.contains("\"checked\":1"),
            "{other}"
        );
    }

    struct LowSpaceKeep(std::rc::Rc<std::cell::Cell<usize>>);
    impl Judge for LowSpaceKeep {
        fn begin(&mut self) {}
        fn ask(&mut self, _: &str) -> Verdict {
            Verdict::keep("asked")
        }
        fn ask_rule(&mut self, path: &str, _: Option<&str>) -> (Verdict, u8) {
            if path.ends_with("/extra") {
                self.0.set(self.0.get() + 1);
                return (Verdict::keep("no owner and space is not low"), 0);
            }
            (self.ask(path), 0)
        }
        fn find_extra(&mut self) -> Vec<(String, &'static str)> {
            vec![("/nonexistent/extra".to_string(), "dev-caches")]
        }
    }

    /// The disk may fall under the low mark between two walks, so that keep is not held for an hour.
    #[test]
    fn a_keep_for_space_is_asked_again_on_the_next_walk() {
        let root = std::env::temp_dir().join(format!("sj-run-space-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("r1/.git")).unwrap();
        let asked = std::rc::Rc::new(std::cell::Cell::new(0));
        let mut judge = LowSpaceKeep(asked.clone());
        let (mut rest, mut level) = (|_: Duration| (), || None);
        let job = WalkJob {
            roots: vec![root.to_str().unwrap().to_string()],
            every_turns: 1,
            cache_file: None,
            rest: &mut rest,
            level: &mut level,
            events: None,
            look: None,
            owns_cache: false,
            judge: Some(&mut judge),
            transcripts: None,
            look_rules: None,
            ask: None,
            scratch_root: None,
            temp_roots: None,
            top_names: None,
        };
        let mut log = Log::new(Vec::new());
        run_with(&mut log, Some(3), Duration::ZERO, Some(job));
        let _ = std::fs::remove_dir_all(&root);
        assert!(asked.get() > 1, "asked {} times", asked.get());
    }

    struct PrintJudge(String);
    impl Judge for PrintJudge {
        fn begin(&mut self) {}
        fn ask(&mut self, _: &str) -> Verdict {
            Verdict::keep("asked")
        }
        fn look_print(&mut self) -> Option<String> {
            Some(self.0.clone())
        }
    }

    #[test]
    fn a_held_keep_answers_only_its_rule_and_a_keep_about_space_is_not_held() {
        let mut held = HashMap::new();
        hold_keep(&mut held, "/a", Some("dev-caches"), "space is not low", 1);
        assert!(held.is_empty());
        hold_keep(&mut held, "/a", Some("test-folders"), "in use", 1);
        assert!(held.contains_key(&kept_key("/a", Some("test-folders"))));
        assert!(!held.contains_key(&kept_key("/a", Some("temp-entries"))));
    }

    #[test]
    fn a_reason_past_the_cap_still_names_its_rule() {
        let mut reasons = BTreeMap::new();
        for n in 0..24 {
            note_keep(&mut reasons, &format!("cause {n}"), Some("a"));
        }
        note_keep(&mut reasons, "one more", Some("worktrees"));
        note_keep(&mut reasons, "another", Some("plain-copies"));
        assert_eq!(reasons.get("other [worktrees]"), Some(&1));
        assert_eq!(reasons.get("other [plain-copies]"), Some(&1));
    }

    #[test]
    fn the_loop_that_owns_the_file_uses_the_print_of_the_look_the_judge_took() {
        let root = std::env::temp_dir().join(format!("sj-run-judgeprint-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("r1/.git/worktrees/w1")).unwrap();
        std::fs::create_dir_all(root.join("w1")).unwrap();
        let r = root.to_str().unwrap().to_string();
        std::fs::write(
            root.join("r1/.git/worktrees/w1/gitdir"),
            format!("{r}/w1/.git\n"),
        )
        .unwrap();
        let cache = root.join("cache.json");
        std::fs::write(
            &cache,
            format!(
                "{{\"format\":4,\"keeps\":[{{\"look\":\"judge-print\",\"rule\":\"worktrees\",\"verdict\":\"keep\"}}]}}\n{{{}:{{\"w1\":0}}}}",
                crate::json::Json::Str(r.clone()).render()
            ),
        )
        .unwrap();
        let (mut rest, mut level) = (|_: Duration| (), || None);
        let mut judge = PrintJudge("judge-print".into());
        let job = WalkJob {
            roots: vec![r],
            every_turns: 100,
            cache_file: Some(cache),
            rest: &mut rest,
            level: &mut level,
            events: None,
            look: Some(LookSpec {
                print: "spec-made-without-a-look".into(),
                low: false,
            }),
            owns_cache: true,
            judge: Some(&mut judge),
            transcripts: None,
            look_rules: None,
            ask: None,
            scratch_root: None,
            temp_roots: None,
            top_names: None,
        };
        let mut log = Log::new(Vec::new());
        run_with(&mut log, Some(1), Duration::ZERO, Some(job));
        let text = String::from_utf8(log.into_inner()).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        let walk = text
            .lines()
            .find(|l| l.contains("\"event\":\"walk\""))
            .unwrap_or_default();
        assert!(
            walk.contains("\"cached\":1") && walk.contains("\"checked\":0"),
            "{walk}"
        );
    }

    /// Two walks of one run over an unchanged tree of scratch folders and a repository with a worktree. Gives the
    /// `walk` lines.
    fn two_walks_over_an_unchanged_tree(tag: &str, own_cache: bool) -> Vec<String> {
        let root = std::env::temp_dir().join(format!("sj-run-two-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let code = root.join("code").to_string_lossy().into_owned();
        for w in 1..=5 {
            std::fs::create_dir_all(root.join(format!("code/r1/.git/worktrees/w{w}"))).unwrap();
            std::fs::create_dir_all(root.join(format!("code/w{w}"))).unwrap();
            std::fs::write(
                root.join(format!("code/r1/.git/worktrees/w{w}/gitdir")),
                format!("{code}/w{w}/.git\n"),
            )
            .unwrap();
        }
        let scratch = root.join("scratch");
        let mut line = String::new();
        for s in 0..6 {
            std::fs::create_dir_all(scratch.join(format!("g/{s}"))).unwrap();
            line.push_str(&format!("\"{s}\":0,"));
        }
        line.pop();
        let real = std::fs::canonicalize(&scratch).unwrap();
        let cache = root.join("cache.json");
        std::fs::write(
            &cache,
            format!(
                "{{\"format\":4,\"keeps\":[]}}\n{{{}:{{{line}}}}}",
                crate::json::Json::Str(real.join("g").to_string_lossy().into_owned()).render()
            ),
        )
        .unwrap();
        let (mut rest, mut level) = (|_: Duration| (), || None);
        let mut rules = || "[[],0]".to_string();
        let mut judge = NoAsk;
        let job = WalkJob {
            roots: vec![code],
            scratch_root: Some(scratch.to_string_lossy().into_owned()),
            temp_roots: None,
            top_names: None,
            every_turns: 1,
            cache_file: Some(cache),
            rest: &mut rest,
            level: &mut level,
            events: None,
            look: own_cache.then(|| LookSpec {
                print: "p".into(),
                low: false,
            }),
            owns_cache: own_cache,
            judge: Some(&mut judge),
            transcripts: None,
            ask: None,
            look_rules: Some(&mut rules),
        };
        let mut log = Log::new(Vec::new());
        run_with(&mut log, Some(2), Duration::ZERO, Some(job));
        let text = String::from_utf8(log.into_inner()).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        text.lines()
            .filter(|l| l.contains("\"event\":\"walk\""))
            .map(str::to_string)
            .collect()
    }

    fn number(line: &str, key: &str) -> i64 {
        let at = line.find(&format!("\"{key}\":")).unwrap() + key.len() + 3;
        let rest = &line[at..];
        rest[..rest.find([',', '}']).unwrap()].parse().unwrap()
    }

    /// A second full pass over an unchanged tree reuses the kept verdict of every candidate and judges none again,
    /// whether or not this engine owns the file.
    #[test]
    fn a_second_pass_over_an_unchanged_tree_reuses_every_kept_verdict() {
        for own in [false, true] {
            let walks = two_walks_over_an_unchanged_tree(if own { "own" } else { "node" }, own);
            assert_eq!(walks.len(), 2, "{walks:?}");
            let (first, second) = (&walks[0], &walks[1]);
            let n = number(second, "candidates");
            assert!(n >= 5, "{second}");
            assert_eq!(
                number(first, "judged"),
                number(first, "candidates"),
                "{first}"
            );
            assert_eq!(number(second, "cached"), n, "own={own} {second}");
            assert_eq!(number(second, "checked"), 0, "own={own} {second}");
            assert_eq!(number(second, "differs"), 0, "own={own} {second}");
            assert_eq!(number(second, "judged"), 0, "own={own} {second}");
        }
    }

    #[test]
    fn the_walk_passes_its_rules_look_to_the_slow_pass() {
        let own = crate::lookprint::look_print(true, true, Some("[[],0]"), false);
        let same = walk_with_look_keep("same", &own);
        assert!(
            same.contains("\"cached\":1") && same.contains("\"checked\":0"),
            "{same}"
        );
        let other = walk_with_look_keep("other", "not-this-look");
        assert!(
            other.contains("\"cached\":0") && other.contains("\"checked\":1"),
            "{other}"
        );
    }
}
