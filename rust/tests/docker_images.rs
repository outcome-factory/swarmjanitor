//! The shared Docker image cases (`test/docker-cases/images.json`): the Rust judge gives the verdict the Node engine gives.

use std::fs;

use swarmjanitor::dockerimages::{keep_reason, Image, UNUSED_MS};
use swarmjanitor::json::{self, Json};

#[test]
fn every_shared_case_gives_its_verdict() {
    let text = fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../test/docker-cases/images.json"
    ))
    .expect("cases");
    let cases = json::parse(&text).expect("valid json");
    assert!(cases.arr().len() >= 10);
    for c in cases.arr() {
        let name = c.get("name").and_then(Json::as_str).unwrap_or("?");
        let i = c.get("image").expect("image");
        let flag = |k: &str| i.get(k).and_then(Json::as_bool).unwrap_or(false);
        let image = Image {
            used: flag("used"),
            digests: i.get("digests").map_or(0, |d| d.arr().len()),
            layers_known: flag("layersKnown"),
            has_child: flag("hasChild"),
            unused_since_ms: i
                .get("unusedSince")
                .and_then(Json::as_f64)
                .map(|n| n as i64),
            registry: i.get("registry").and_then(Json::as_str).unwrap_or(""),
        };
        let now = c.get("now").and_then(Json::as_f64).expect("now") as i64;
        let low = c.get("lowSpace").and_then(Json::as_bool).unwrap_or(false);
        let idle = c
            .get("unusedMs")
            .and_then(Json::as_f64)
            .map_or(UNUSED_MS, |n| n as i64);
        let got = keep_reason(&image, now, low, idle);
        let want = c.get("expect").expect("expect");
        let want_keep = want.get("keep").and_then(Json::as_str);
        assert_eq!(got, want_keep, "{name}");
        assert_eq!(
            got.is_none(),
            want.get("remove").and_then(Json::as_bool).unwrap_or(false),
            "{name}"
        );
    }
}
