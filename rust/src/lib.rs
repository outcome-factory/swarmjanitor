//! The Rust engine of Swarm Janitor.
//!
//! The `engine` setting picks the engine that cleans, "node" or "rust" (`engineswitch.rs`). The acts of `act.rs` run
//! only while the setting names "rust" at the moment of the act; with "node" this crate reads and logs, writes `spell.json`
//! (`spellfile.rs`) and never ends a process, removes a folder, or writes the hot or cool verdict or the status file.
//! `tests/no_harm.rs` fails the build if a code path outside `act.rs` and `engineswitch.rs` could. Read `docs/rust.md` before editing.
//!
//! Layout: `types` and `consts` are shared by every part; `readings`, `owners`, `judge` and `walk` are the four parts
//! that are ported one by one (each has public functions and no body yet); `settings`, `lock`, `log` and `run` are the
//! shell; `sys` holds every `unsafe` call, one small function each.

#![deny(unsafe_code)]

pub mod act;
pub mod after;
pub mod alarms;
pub mod api;
pub mod apilog;
pub mod before;
pub mod bigroots;
pub mod bulk;
pub mod cache;
pub mod cachefile;
pub mod canary;
pub mod candset;
pub mod chk_dayruns;
pub mod chk_finds;
pub mod chk_fresh;
pub mod chk_outside;
pub mod chk_scores;
pub mod chk_totals;
pub mod chk_virama;
pub mod choice;
pub mod clean;
pub mod cli;
pub mod clifiles;
pub mod clones;
pub mod consts;
pub mod copyrules;
pub mod deadruns;
pub mod deepfolders;
pub mod dockerimages;
pub mod due;
pub mod engineswitch;
pub mod errtickets;
pub mod events;
pub mod extrarules;
pub mod find;
pub mod finds;
pub mod foldrules;
pub mod foldwalk;
pub mod fseventsd;
pub mod fullpass;
pub mod gitcli;
pub mod gitobj;
pub mod gitq;
pub mod guards;
pub mod heat;
pub mod index;
pub mod json;
pub mod judge;
pub mod kernel;
pub mod launchd;
pub mod linetable;
pub mod listeners;
pub mod liveness;
pub mod liverules;
pub mod lock;
pub mod log;
pub mod look;
pub mod lookconf;
pub mod lookloop;
pub mod lookprint;
pub mod lookread;
pub mod makers;
pub mod minire;
pub mod names;
pub mod notify;
pub mod openfiles;
pub mod owners;
pub mod ownlook;
pub mod ownnow;
pub mod packed;
pub mod plaincopy;
pub mod plainset;
pub mod plantedkept;
pub mod proc;
pub mod procread;
pub mod protect;
pub mod protected;
pub mod readings;
pub mod registry;
pub mod relief;
pub mod removalcheck;
pub mod replace;
pub mod replay;
pub mod repofolders;
pub mod report;
pub mod rulejudge;
pub mod ruleread;
pub mod rules;
pub mod run;
pub mod selfline;
pub mod services;
pub mod settings;
pub mod shapes;
pub mod slow;
pub mod spellfile;
pub mod spells;
pub mod spotlight;
pub mod standin;
pub mod status;
#[allow(unsafe_code)]
pub mod sys;
pub mod temprules;
pub mod topnames;
pub mod types;
pub mod virama;
pub mod walk;
pub mod walkmark;

pub use sys::{
    cpu_ms, current_uid, footprint_bytes, give_back_memory, parent_pid, peak_rss_bytes,
    pressure_level, start_events, start_events_with_files, start_history_events, take_dirty,
    take_history_dirty, thread_cpu_ms,
};
