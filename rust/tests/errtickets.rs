//! The error-ticket pass in Rust: the cases of the old Node job (test/error-tickets.test.mjs), with fake PostHog and
//! Linear answers, plus the closed parent outcome.
use std::cell::RefCell;
use swarmjanitor::errtickets::{
    marker, pass, plist, Keys, PassResult, Reply, Transport, LINEAR_URL, MAX_FILED_PER_PASS,
};
use swarmjanitor::json::{parse, Json};

const NOW: i64 = 1_768_046_400_000; // 2026-01-10T12:00:00Z

fn ago(min: i64) -> String {
    swarmjanitor::log::iso(NOW - min * 60_000)
}

struct Fake {
    rows: Vec<(String, String, String)>,
    titles: RefCell<Vec<(String, Option<String>)>>,
    created: RefCell<Vec<Json>>,
    calls: RefCell<Vec<(String, String, String)>>,
    fail_create: bool,
    parent_state: &'static str,
    /// A number of dropped connections to PostHog and 5xx answers to Linear's ticket read, before it answers.
    flaky: RefCell<u32>,
    create_status: u16,
}

impl Fake {
    fn new(rows: &[(&str, i64, i64)]) -> Fake {
        Fake {
            rows: rows
                .iter()
                .map(|(c, f, l)| (c.to_string(), ago(*f), ago(*l)))
                .collect(),
            titles: RefCell::new(vec![]),
            created: RefCell::new(vec![]),
            calls: RefCell::new(vec![]),
            fail_create: false,
            parent_state: "unstarted",
            flaky: RefCell::new(0),
            create_status: 200,
        }
    }
    fn titled(self, cls: &str, completed: Option<i64>) -> Fake {
        self.titles.borrow_mut().push((
            format!("Fix the Swarm Janitor error {}", marker(cls)),
            completed.map(ago),
        ));
        self
    }
}

fn ok(body: String) -> Result<Reply, String> {
    Ok(Reply { status: 200, body })
}

impl Transport for Fake {
    fn post(&self, url: &str, auth: &str, body: &str, _t: u32) -> Result<Reply, String> {
        self.calls
            .borrow_mut()
            .push((url.to_string(), auth.to_string(), body.to_string()));
        if url != LINEAR_URL {
            if *self.flaky.borrow() > 0 {
                *self.flaky.borrow_mut() -= 1;
                return Err("dropped".into());
            }
            let rows: Vec<String> = self
                .rows
                .iter()
                .map(|(c, f, l)| format!("[{},\"{f}\",\"{l}\"]", Json::Str(c.clone()).render()))
                .collect();
            return ok(format!("{{\"results\":[{}]}}", rows.join(",")));
        }
        let q = parse(body).unwrap();
        let query = q.get("query").unwrap().as_str().unwrap().to_string();
        if query.contains("issueCreate") {
            if self.create_status != 200 {
                return Ok(Reply {
                    status: self.create_status,
                    body: "{}".into(),
                });
            }
            if self.fail_create {
                return ok("{\"errors\":[{\"message\":\"no\"}]}".into());
            }
            let i = q.get("variables").unwrap().get("i").unwrap().clone();
            self.titles
                .borrow_mut()
                .push((i.get("title").unwrap().as_str().unwrap().to_string(), None));
            self.created.borrow_mut().push(i);
            return ok(format!(
                "{{\"data\":{{\"issueCreate\":{{\"success\":true,\"issue\":{{\"identifier\":\"T-{}\"}}}}}}}}",
                self.created.borrow().len()
            ));
        }
        if query.contains("issue(id") {
            return ok(format!(
                "{{\"data\":{{\"issue\":{{\"id\":\"parent-id\",\"state\":{{\"type\":\"{}\"}},\"team\":{{\"id\":\"team-id\",\"states\":{{\"nodes\":[{{\"id\":\"later\",\"position\":2}},{{\"id\":\"todo\",\"position\":1}}]}}}},\"labels\":{{\"nodes\":[{{\"id\":\"repo-label\"}},{{\"id\":\"stream-label\"}}]}}}}}}}}",
                self.parent_state
            ));
        }
        if *self.flaky.borrow() > 0 {
            *self.flaky.borrow_mut() -= 1;
            return Ok(Reply {
                status: 502,
                body: "{}".into(),
            });
        }
        let nodes: Vec<String> = self
            .titles
            .borrow()
            .iter()
            .map(|(t, c)| match c {
                Some(c) => format!(
                    "{{\"title\":{},\"completedAt\":\"{c}\"}}",
                    Json::Str(t.clone()).render()
                ),
                None => format!(
                    "{{\"title\":{},\"completedAt\":null}}",
                    Json::Str(t.clone()).render()
                ),
            })
            .collect();
        ok(format!(
            "{{\"data\":{{\"issues\":{{\"nodes\":[{}],\"pageInfo\":{{\"hasNextPage\":false,\"endCursor\":null}}}}}}}}",
            nodes.join(",")
        ))
    }
}

fn run(f: &Fake, dry: bool) -> PassResult {
    pass(
        f,
        &|_| {},
        &Keys {
            posthog: "ph-test",
            linear: "ln-test",
        },
        "P-1",
        NOW,
        dry,
    )
    .unwrap()
}

fn res(classes: usize, ticketed: usize, filed: &[&str], over: usize) -> PassResult {
    PassResult {
        classes,
        ticketed,
        filed: filed.iter().map(|s| s.to_string()).collect(),
        unticketed_over_hour: over,
        ..Default::default()
    }
}

#[test]
fn each_new_class_opens_one_ticket_under_the_parent_with_its_team_labels_and_state() {
    let f = Fake::new(&[("probe:ENOENT", 120, 120), ("slow-loop:TypeError", 5, 5)]);
    assert_eq!(run(&f, false), res(2, 0, &["T-1", "T-2"], 0));
    let titles: Vec<String> = f
        .created
        .borrow()
        .iter()
        .map(|i| i.get("title").unwrap().as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        titles,
        vec![
            format!("Fix the Swarm Janitor error {}", marker("probe:ENOENT")),
            format!(
                "Fix the Swarm Janitor error {}",
                marker("slow-loop:TypeError")
            )
        ]
    );
    for i in f.created.borrow().iter() {
        assert_eq!(i.get("parentId").unwrap().as_str(), Some("parent-id"));
        assert_eq!(i.get("teamId").unwrap().as_str(), Some("team-id"));
        assert_eq!(i.get("stateId").unwrap().as_str(), Some("todo"));
        let labels: Vec<&str> = i
            .get("labelIds")
            .unwrap()
            .arr()
            .iter()
            .filter_map(Json::as_str)
            .collect();
        assert_eq!(labels, ["repo-label", "stream-label"]);
    }
}

#[test]
fn a_class_already_ticketed_in_any_state_is_not_filed_again() {
    let f = Fake::new(&[("probe:ENOENT", 120, 120), ("verdict:Error", 90, 90)])
        .titled("probe:ENOENT", None);
    let first = run(&f, false);
    assert_eq!(first.filed, ["T-1"]);
    assert_eq!(first.ticketed, 1);
    assert_eq!(run(&f, false), res(2, 2, &[], 0));
    assert_eq!(f.created.borrow().len(), 1);
}

#[test]
fn only_the_place_kind_shape_is_filed() {
    let f = Fake::new(&[
        ("/Users/alice/code/secret", 200, 200),
        ("probe", 200, 200),
        ("web:ENOENT", 200, 200),
        ("probe:EN OENT", 200, 200),
        ("probe:ENOENT", 200, 200),
    ]);
    assert_eq!(run(&f, false), res(1, 0, &["T-1"], 0));
}

#[test]
fn an_e_code_that_is_no_errno_name_and_an_unlisted_node_code_are_never_filed() {
    let f = Fake::new(&[
        ("probe:EZQAA", 120, 120),
        ("probe:ERR_MADE_UP", 120, 120),
        ("probe:ERR_SOCKET_CLOSED", 120, 120),
        ("probe:EPERM", 120, 120),
    ]);
    let r = run(&f, false);
    assert_eq!(r.classes, 2);
    assert!(f.created.borrow().iter().all(|i| !i
        .get("title")
        .unwrap()
        .as_str()
        .unwrap()
        .contains("EZQ")));
}

#[test]
fn the_proofs_count_is_a_class_over_an_hour_old_with_no_ticket_after_the_pass() {
    let mut f = Fake::new(&[("probe:ENOENT", 61, 61), ("probe:EPERM", 30, 30)]);
    f.fail_create = true;
    let r = run(&f, false);
    assert_eq!(r.failed, 2);
    assert_eq!(r.unticketed_over_hour, 1);
    let dry = run(&Fake::new(&[("probe:ENOENT", 61, 61)]), true);
    assert_eq!(dry, res(1, 0, &[], 1));
}

#[test]
fn each_key_goes_only_to_its_own_host_and_the_ticket_text_holds_neither() {
    let f = Fake::new(&[("probe:ENOENT", 120, 120)]);
    run(&f, false);
    for (url, auth, _) in f.calls.borrow().iter() {
        assert_eq!(
            auth,
            if url == LINEAR_URL {
                "ln-test"
            } else {
                "Bearer ph-test"
            }
        );
    }
    let made: String = f.created.borrow().iter().map(Json::render).collect();
    assert!(!made.contains("ph-test") && !made.contains("ln-test"));
}

#[test]
fn the_posthog_query_asks_for_fresh_results() {
    let f = Fake::new(&[]);
    run(&f, false);
    let calls = f.calls.borrow();
    let q = calls.iter().find(|c| c.0 != LINEAR_URL).unwrap();
    assert_eq!(
        parse(&q.2).unwrap().get("refresh").unwrap().as_str(),
        Some("force_blocking")
    );
}

#[test]
fn a_class_whose_only_ticket_was_completed_before_it_was_last_seen_is_filed_again() {
    let f = Fake::new(&[
        ("probe:ENOENT", 500, 10),
        ("verdict:Error", 500, 10),
        ("slow-loop:TypeError", 500, 300),
    ])
    .titled("probe:ENOENT", Some(100))
    .titled("verdict:Error", None)
    .titled("slow-loop:TypeError", Some(100));
    assert_eq!(run(&f, true).unticketed_over_hour, 1);
    let r = run(&f, false);
    assert_eq!(r.filed, ["T-1"]);
    assert!(f.created.borrow()[0]
        .get("title")
        .unwrap()
        .as_str()
        .unwrap()
        .contains("probe:ENOENT"));
    assert!(run(&f, false).filed.is_empty());
}

#[test]
fn a_pass_files_at_most_the_cap() {
    let names = [
        "EACCES",
        "EADDRINUSE",
        "EAGAIN",
        "EBADF",
        "EBUSY",
        "ECHILD",
        "EDOM",
        "EEXIST",
    ];
    let rows: Vec<(String, i64, i64)> = names
        .iter()
        .map(|n| (format!("probe:{n}"), 120, 120))
        .collect();
    let rows: Vec<(&str, i64, i64)> = rows.iter().map(|(c, a, b)| (c.as_str(), *a, *b)).collect();
    let f = Fake::new(&rows);
    let r = run(&f, false);
    assert_eq!(r.filed.len(), MAX_FILED_PER_PASS);
}

#[test]
fn a_dropped_connection_or_5xx_is_retried_but_a_mutation_is_not_after_a_5xx() {
    let f = Fake::new(&[("error-tickets:EACCES", 120, 120)]);
    *f.flaky.borrow_mut() = 1;
    let r = run(&f, false);
    assert_eq!((r.failed, f.created.borrow().len()), (0, 1));
    let mut g = Fake::new(&[("error-tickets:EACCES", 120, 120)]);
    g.create_status = 502;
    let r = run(&g, false);
    assert_eq!(r.failed, 1);
    let creates = g
        .calls
        .borrow()
        .iter()
        .filter(|c| c.2.contains("issueCreate"))
        .count();
    assert_eq!(creates, 1);
}

#[test]
fn a_closed_parent_outcome_gets_no_ticket_and_the_log_says_so() {
    for state in ["completed", "canceled"] {
        let mut f = Fake::new(&[("probe:ENOENT", 120, 120)]);
        f.parent_state = state;
        let r = run(&f, false);
        assert!(r.parent_closed);
        assert!(r.filed.is_empty());
        assert_eq!(r.failed, 0);
        assert!(f.created.borrow().is_empty());
        assert_eq!(r.unticketed_over_hour, 1);
        let line = r.line(NOW, "P-1");
        let j = parse(&line).unwrap();
        assert!(j.get("parentClosed").unwrap().is_true());
        assert!(j
            .get("note")
            .unwrap()
            .as_str()
            .unwrap()
            .contains("P-1 is closed"));
    }
    let open = run(&Fake::new(&[("probe:ENOENT", 120, 120)]), false);
    assert!(!open.parent_closed);
    assert!(!open.line(NOW, "P-1").contains("parentClosed"));
}

#[test]
fn the_launchd_agent_runs_the_rust_program_every_hour_and_holds_no_key() {
    let p = plist(
        "/opt/sj/errtickets",
        "P-1",
        "op://Vault/Item/read key",
        "/opt/keys/linear",
        "/tmp/sj.log",
        None,
    )
    .unwrap();
    assert!(p.contains("<key>StartInterval</key><integer>3600</integer>"));
    assert!(p.contains("<key>RunAtLoad</key><true/>"));
    assert!(p.contains("exec '/opt/sj/errtickets' run --parent 'P-1' --posthog-key-ref 'op://Vault/Item/read key' --linear-key-file '/opt/keys/linear'"));
    assert!(!p.contains("node") && !p.contains(".mjs") && !p.contains("EnvironmentVariables"));
    let e = plist("/x", "P-1", "r", "/k", "/l", Some("KEYS_UNLOCK=1")).unwrap();
    assert!(e.contains(
        "<key>EnvironmentVariables</key><dict><key>KEYS_UNLOCK</key><string>1</string></dict>"
    ));
    assert_eq!(
        plist("/x", "P-1", "r", "/k", "/l", Some("no equals")).unwrap_err(),
        "--env takes NAME=value"
    );
}
