//! The recorded clone cases of `test/cases/folders-clones.json` for the `temp-clones` rule: each case plants real git
//! clones under a made-up root and must give the verdict and reason of Node. The git questions are answered by git,
//! started by `gitcli.rs` only. A state that cannot be read keeps the clone.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use swarmjanitor::clones::{find_clones, judge_clone, CloneFound, QUIET_HOURS};
use swarmjanitor::gitcli::GitCli;
use swarmjanitor::json::{self, Json};
use swarmjanitor::judge::Look;
use swarmjanitor::types::{ProcRef, Verdict};

const NOW_MS: i64 = 1_800_000_000_000;
const DAY_MS: i64 = 86_400_000;

fn git(dir: &Path, args: &[&str]) {
    let o = Command::new("git")
        .args([
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "user.name=t",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=trunk",
        ])
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("git runs in the test");
    assert!(
        o.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
}

fn fill(s: &str, root: &str) -> String {
    s.replace("$ROOT", root)
}

/// A clone of another planted repository, as git makes it.
fn plant_clone_of(root: &Path, e: &Json, of: &str) {
    let path = root.join(e.get("path").and_then(Json::as_str).unwrap());
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let ok = Command::new("git")
        .args(["clone", "-q"])
        .arg(root.join(of))
        .arg(&path)
        .status()
        .unwrap();
    assert!(ok.success());
    if let Some(extra) = e.get("extraRemote").and_then(Json::as_str) {
        git(
            &path,
            &[
                "remote",
                "add",
                "lasting",
                root.join(extra).to_str().unwrap(),
            ],
        );
    }
    if e.get("extraCommit").and_then(Json::as_bool) == Some(true) {
        fs::write(path.join("more.txt"), "more\n").unwrap();
        git(&path, &["add", "more.txt"]);
        git(&path, &["commit", "-q", "-m", "more"]);
    }
}

/// What the source of a clone does once its clones exist.
fn after_clones(root: &Path, tree: &[Json]) {
    for e in tree {
        let at = root.join(e.get("path").and_then(Json::as_str).unwrap());
        let after = e.get("afterClones").and_then(Json::as_str);
        if matches!(after, Some("dropBranch" | "dropBranchKeepTag")) {
            if after == Some("dropBranchKeepTag") {
                git(&at, &["tag", "v1"]);
            }
            git(&at, &["checkout", "-q", "--detach"]);
            git(&at, &["branch", "-q", "-D", "trunk"]);
        }
        if after == Some("notGit") {
            fs::remove_dir_all(at.join(".git")).unwrap();
        }
        if let Some(from) = e.get("borrowsFrom").and_then(Json::as_str) {
            let info = at.join(".git/objects/info");
            fs::create_dir_all(&info).unwrap();
            let objects = root.join(from).join(".git/objects");
            fs::write(info.join("alternates"), format!("{}\n", objects.display())).unwrap();
        }
    }
    for e in tree {
        if e.get("afterClones").and_then(Json::as_str) == Some("gone") {
            fs::remove_dir_all(root.join(e.get("path").and_then(Json::as_str).unwrap())).unwrap();
        }
    }
}

fn plant_repo(root: &Path, e: &Json) {
    let path = root.join(e.get("path").and_then(Json::as_str).unwrap());
    fs::create_dir_all(&path).unwrap();
    let ignore: Vec<&str> = e
        .get("ignore")
        .map(Json::arr)
        .unwrap_or(&[])
        .iter()
        .filter_map(Json::as_str)
        .collect();
    fs::write(path.join(".gitignore"), format!("{}\n", ignore.join("\n"))).unwrap();
    git(&path, &["init", "-q", "-b", "trunk"]);
    if let Some(Json::Obj(files)) = e.get("tracked") {
        for (name, text) in files {
            fs::write(path.join(name), text.as_str().unwrap()).unwrap();
        }
    }
    git(&path, &["add", "."]);
    git(&path, &["commit", "-q", "-m", "init"]);
    if let Some(remote) = e.get("remote").and_then(Json::as_str) {
        let remote = root.join(remote);
        fs::create_dir_all(remote.parent().unwrap()).unwrap();
        let status = Command::new("git")
            .args(["clone", "-q", "--bare"])
            .arg(&path)
            .arg(&remote)
            .status()
            .unwrap();
        assert!(status.success());
        git(
            &path,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        git(&path, &["fetch", "-q", "origin"]);
    }
    if let Some(url) = e.get("hostRemote").and_then(Json::as_str) {
        git(&path, &["remote", "add", "origin", url]);
        git(&path, &["update-ref", "refs/remotes/origin/trunk", "HEAD"]);
    }
    if e.get("extraCommit").and_then(Json::as_bool) == Some(true) {
        fs::write(path.join("more.txt"), "more\n").unwrap();
        git(&path, &["add", "more.txt"]);
        git(&path, &["commit", "-q", "-m", "more"]);
    }
    if e.get("stash").and_then(Json::as_bool) == Some(true) {
        fs::write(path.join("a.txt"), "stashed\n").unwrap();
        git(&path, &["stash", "-q"]);
    }
    for w in e.get("worktrees").map(Json::arr).unwrap_or(&[]) {
        let at = root.join(w.get("path").and_then(Json::as_str).unwrap());
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        let branch = format!("claude/{}", at.file_name().unwrap().to_string_lossy());
        git(
            &path,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                &branch,
                at.to_str().unwrap(),
                "trunk",
            ],
        );
    }
}

fn plant(root: &Path, tree: &[Json]) {
    let rs = root.to_string_lossy().to_string();
    for e in tree {
        let p = root.join(e.get("path").and_then(Json::as_str).unwrap());
        match e.get("type").and_then(Json::as_str) {
            Some("repo") => match e.get("cloneOf").and_then(Json::as_str) {
                Some(of) => plant_clone_of(root, e, of),
                None => plant_repo(root, e),
            },
            Some("file") => {
                fs::create_dir_all(p.parent().unwrap()).unwrap();
                match e.get("content").and_then(Json::as_str) {
                    Some(c) => fs::write(&p, fill(c, &rs)).unwrap(),
                    None => fs::write(
                        &p,
                        vec![b'x'; e.get("bytes").and_then(Json::as_f64).unwrap_or(1.0) as usize],
                    )
                    .unwrap(),
                }
            }
            _ => fs::create_dir_all(&p).unwrap(),
        }
    }
    after_clones(root, tree);
    // Ages last, deepest first, as the Node planter sets them.
    for e in tree.iter().rev() {
        if e.get("afterClones").and_then(Json::as_str) == Some("gone") {
            continue;
        }
        let days = e.get("ageDays").and_then(Json::as_f64).unwrap_or(60.0);
        let at = std::time::UNIX_EPOCH
            + std::time::Duration::from_millis((NOW_MS - (days * DAY_MS as f64) as i64) as u64);
        let p = root.join(e.get("path").and_then(Json::as_str).unwrap());
        fs::File::open(&p).unwrap().set_modified(at).unwrap();
    }
}

fn uid() -> u32 {
    fs::metadata(".").map(|m| m.uid()).unwrap()
}

/// The look of a case: its open files, working folders and processes, all made of the root.
fn look(c: &Json, root: &Path) -> Look {
    let rs = root.to_string_lossy().to_string();
    let paths = |key: &str| -> Vec<String> {
        c.get(key)
            .map(Json::arr)
            .unwrap_or(&[])
            .iter()
            .filter_map(Json::as_str)
            .map(|s| root.join(s).to_string_lossy().to_string())
            .collect()
    };
    let procs = c
        .get("processes")
        .map(Json::arr)
        .unwrap_or(&[])
        .iter()
        .map(|p| ProcRef {
            pid: p.get("pid").and_then(Json::as_f64).unwrap() as i32,
            ppid: 1,
            uid: uid(),
            command: fill(p.get("command").and_then(Json::as_str).unwrap(), &rs),
            started_ms: 0,
        })
        .collect();
    Look {
        read: true,
        now_ms: NOW_MS,
        user_id: uid(),
        owners_readable: true,
        cwds: Some(paths("cwds")),
        open_paths: Some(paths("openFiles")),
        procs: Some(procs),
        ..Look::default()
    }
}

fn judge(c: &CloneFound, l: &Look) -> Verdict {
    judge_clone(c, l, QUIET_HOURS, &|f| {
        GitCli::new(&f.path).clone_keep(f.lent, &f.roots)
    })
}

#[test]
fn the_clone_cases_give_the_verdict_and_reason_of_node() {
    let dir = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../test/cases/folders-clones.json"
    );
    let cases = json::parse(&fs::read_to_string(dir).unwrap()).unwrap();
    let mut ran = 0;
    for (n, c) in cases.arr().iter().enumerate() {
        let id = c.get("id").and_then(Json::as_str).unwrap();
        let root: PathBuf = {
            let d = std::env::temp_dir().join(format!("sj-clone-{n}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&d);
            fs::create_dir_all(&d).unwrap();
            fs::canonicalize(&d).unwrap()
        };
        let rs = root.to_string_lossy().to_string();
        plant(&root, c.get("tree").unwrap().arr());
        let roots: Vec<String> = c
            .get("ctx")
            .and_then(|x| x.get("cloneRoots"))
            .map(Json::arr)
            .unwrap_or(&[])
            .iter()
            .filter_map(Json::as_str)
            .map(|s| fill(s, &rs))
            .collect();
        let l = look(c, &root);
        let found = find_clones(&roots, uid());
        let expect = c.get("expect").unwrap().arr();
        assert_eq!(found.len(), expect.len(), "{id}: only what Node finds");
        for e in expect {
            let path = root
                .join(e.get("path").and_then(Json::as_str).unwrap())
                .to_string_lossy()
                .to_string();
            let item = found
                .iter()
                .find(|f| f.path == path)
                .unwrap_or_else(|| panic!("{id}: {path} is not found"));
            let got = judge(item, &l);
            match e.get("verdict").and_then(Json::as_str).unwrap() {
                "go" => assert!(
                    matches!(got, Verdict::Remove(_)),
                    "{id}: {path} gave {got:?}"
                ),
                _ => assert_eq!(
                    got,
                    Verdict::Keep(e.get("reason").and_then(Json::as_str).unwrap().to_string()),
                    "{id}: {path}"
                ),
            }
            ran += 1;
        }
        for left in c.get("left").map(Json::arr).unwrap_or(&[]) {
            let path = root
                .join(left.as_str().unwrap())
                .to_string_lossy()
                .to_string();
            assert!(
                found.iter().all(|f| f.path != path),
                "{id}: {path} is left alone"
            );
        }
        let _ = fs::remove_dir_all(&root);
    }
    assert!(ran >= 15, "the cases ran: {ran}");
}
