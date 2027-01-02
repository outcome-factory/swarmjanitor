//! The `fresh-install` check writes one reading to `results.jsonl`: `ok` false for a failed or asking install and for
//! an item left standing, true for one cleared, and a scheduled run reads once a day.

use std::fs;
use std::path::{Path, PathBuf};
use swarmjanitor::chk_fresh::{last_at, run_with, Install, Steps, EVERY_MS};

const NOW: i64 = 1_798_115_400_000;

struct Fake {
    install: Option<Install>,
    plant: Result<(), String>,
    cleared: Option<i64>,
    cleaned: bool,
}

impl Fake {
    fn new(install: Install, cleared: Option<i64>) -> Self {
        Fake {
            install: Some(install),
            plant: Ok(()),
            cleared,
            cleaned: false,
        }
    }
}

impl Steps for Fake {
    fn install(&mut self) -> Install {
        self.install.take().unwrap()
    }
    fn plant(&mut self) -> Result<(), String> {
        self.plant.clone()
    }
    fn cleared(&mut self, _: i64) -> Option<i64> {
        self.cleared
    }
    fn cleanup(&mut self) {
        self.cleaned = true;
    }
}

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("sj-chk-fresh-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn lines(d: &Path) -> Vec<String> {
    fs::read_to_string(d.join("results.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

fn go(name: &str, mut f: Fake) -> (Vec<String>, Fake) {
    let d = dir(name);
    let out = run_with(&d, NOW, &[], &mut f);
    assert_eq!(
        lines(&d),
        out.iter()
            .map(|l| l.trim_end().to_string())
            .collect::<Vec<_>>()
    );
    (out, f)
}

#[test]
fn a_cleared_item_records_ok_true() {
    let (out, f) = go("ok", Fake::new(Install::Done, Some(42)));
    assert_eq!(out.len(), 1);
    assert!(out[0].contains("\"check\":\"fresh-install\"") && out[0].contains("\"ok\":true"));
    assert!(f.cleaned);
}

#[test]
fn a_failed_install_records_ok_false() {
    let (out, f) = go(
        "failed",
        Fake::new(Install::Failed("clone".into()), Some(1)),
    );
    assert!(out[0].contains("\"ok\":false") && out[0].contains("install failed"));
    assert!(f.cleaned);
}

#[test]
fn an_install_that_asks_records_ok_false() {
    let (out, _) = go("asks", Fake::new(Install::Asked, Some(1)));
    assert!(out[0].contains("\"ok\":false") && out[0].contains("asked a question"));
}

#[test]
fn an_item_left_standing_records_ok_false() {
    let (out, _) = go("standing", Fake::new(Install::Done, None));
    assert!(out[0].contains("\"ok\":false") && out[0].contains("not cleared"));
}

#[test]
fn a_scheduled_run_reads_once_a_day() {
    let d = dir("daily");
    let sched = vec!["--scheduled".to_string()];
    assert_eq!(
        run_with(&d, NOW, &sched, &mut Fake::new(Install::Done, Some(1))).len(),
        1
    );
    assert_eq!(
        run_with(
            &d,
            NOW + EVERY_MS - 1,
            &sched,
            &mut Fake::new(Install::Done, Some(1))
        )
        .len(),
        0
    );
    assert_eq!(
        run_with(
            &d,
            NOW + EVERY_MS,
            &sched,
            &mut Fake::new(Install::Done, Some(1))
        )
        .len(),
        1
    );
    assert_eq!(
        last_at(&fs::read_to_string(d.join("results.jsonl")).unwrap()),
        Some(NOW + EVERY_MS)
    );
}
