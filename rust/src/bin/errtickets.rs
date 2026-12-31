//! The hourly error-ticket job, as a program of its own (no Node): `errtickets run|install --parent <issue>
//! [--posthog-key-ref <op ref>] [--linear-key-file <path>] [--dry-run] [--env NAME=value]`. See `errtickets.rs`.
//! Keys: POSTHOG_READ_KEY or `op read <ref>`; LINEAR_API_KEY or the file named by --linear-key-file.
use std::io::Write;
use std::process::{Command, ExitCode, Stdio};
use swarmjanitor::errtickets::{self, Keys, Reply, Transport, DEFAULT_PARENT, LABEL};

fn config_quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The real transport: `curl` with its settings on standard input, so a key is never in a process list.
struct CurlTransport;

impl Transport for CurlTransport {
    fn post(&self, url: &str, auth: &str, body: &str, timeout_s: u32) -> Result<Reply, String> {
        let config = format!(
            "url = {}\nrequest = \"POST\"\nsilent\nmax-time = {timeout_s}\nheader = {}\nheader = \"content-type: application/json\"\ndata = {}\nwrite-out = \"\\n%{{http_code}}\"\n",
            config_quote(url),
            config_quote(&format!("authorization: {auth}")),
            config_quote(body)
        );
        let mut child = Command::new("curl")
            .args(["--config", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("curl did not start: {}", e.kind()))?;
        child
            .stdin
            .take()
            .ok_or("curl has no input")?
            .write_all(config.as_bytes())
            .map_err(|e| format!("curl input failed: {}", e.kind()))?;
        let out = child
            .wait_with_output()
            .map_err(|e| format!("curl failed: {}", e.kind()))?;
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let (body, code) = text.rsplit_once('\n').ok_or("curl gave no status")?;
        let status: u16 = code.trim().parse().unwrap_or(0);
        if status == 0 {
            return Err("the connection failed".into());
        }
        Ok(Reply {
            status,
            body: body.to_string(),
        })
    }
}

fn flag<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    let i = args.iter().position(|a| a == name)?;
    args.get(i + 1)
        .map(String::as_str)
        .filter(|v| !v.starts_with("--"))
}

fn keys(args: &[String]) -> Result<(String, String), String> {
    let posthog = match std::env::var("POSTHOG_READ_KEY") {
        Ok(k) if !k.is_empty() => k,
        _ => {
            let r = flag(args, "--posthog-key-ref")
                .ok_or("No PostHog key: set POSTHOG_READ_KEY or pass --posthog-key-ref")?;
            let o = Command::new("op")
                .args(["read", r])
                .output()
                .map_err(|_| "op did not start")?;
            if !o.status.success() {
                return Err("op could not read the PostHog key".into());
            }
            String::from_utf8_lossy(&o.stdout).trim().to_string()
        }
    };
    let linear = match std::env::var("LINEAR_API_KEY") {
        Ok(k) if !k.is_empty() => k,
        _ => {
            let f = flag(args, "--linear-key-file")
                .ok_or("No Linear key: set LINEAR_API_KEY or pass --linear-key-file")?;
            std::fs::read_to_string(f)
                .map_err(|_| "The Linear key file cannot be read")?
                .trim()
                .to_string()
        }
    };
    Ok((posthog, linear))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let parent = flag(&args, "--parent").unwrap_or(DEFAULT_PARENT);
    match args.first().map(String::as_str) {
        Some("run") => {
            let now = errtickets::now();
            let result = keys(&args).and_then(|(p, l)| {
                let sleep = |ms: u64| std::thread::sleep(std::time::Duration::from_millis(ms));
                errtickets::pass(
                    &CurlTransport,
                    &sleep,
                    &Keys {
                        posthog: &p,
                        linear: &l,
                    },
                    parent,
                    now,
                    args.iter().any(|a| a == "--dry-run"),
                )
            });
            match result {
                Ok(r) => {
                    println!("{}", r.line(now, parent));
                    ExitCode::from(u8::from(r.failed > 0))
                }
                Err(e) => {
                    println!(
                        "{{\"at\":\"{}\",\"error\":{}}}",
                        swarmjanitor::log::iso(now),
                        swarmjanitor::json::Json::Str(e).render()
                    );
                    ExitCode::from(1)
                }
            }
        }
        Some("install") => {
            let (Some(ph), Some(lk)) = (
                flag(&args, "--posthog-key-ref"),
                flag(&args, "--linear-key-file"),
            ) else {
                eprintln!("install needs --posthog-key-ref and --linear-key-file: the agent reads both keys at each pass");
                return ExitCode::from(2);
            };
            let home = std::env::var("HOME").unwrap_or_default();
            let program = std::env::current_exe()
                .ok()
                .and_then(|p| p.to_str().map(str::to_string))
                .unwrap_or_default();
            let log = format!("{home}/.swarmjanitor/error-tickets.log");
            let file = format!("{home}/Library/LaunchAgents/{LABEL}.plist");
            let key_file = std::fs::canonicalize(lk)
                .ok()
                .and_then(|p| p.to_str().map(str::to_string))
                .unwrap_or_else(|| lk.to_string());
            let text = match errtickets::plist(
                &program,
                parent,
                ph,
                &key_file,
                &log,
                flag(&args, "--env"),
            ) {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("{e}");
                    return ExitCode::from(2);
                }
            };
            let _ = std::fs::create_dir_all(format!("{home}/.swarmjanitor"));
            let _ = std::fs::create_dir_all(format!("{home}/Library/LaunchAgents"));
            if std::fs::write(&file, text).is_err() {
                eprintln!("The agent file cannot be written");
                return ExitCode::from(1);
            }
            let uid = Command::new("id")
                .arg("-u")
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .unwrap_or_default();
            let domain = format!("gui/{uid}");
            let _ = Command::new("launchctl")
                .args(["bootout", &format!("{domain}/{LABEL}")])
                .output();
            if !Command::new("launchctl")
                .args(["bootstrap", &domain, &file])
                .status()
                .is_ok_and(|s| s.success())
            {
                return ExitCode::from(1);
            }
            println!("{{\"installed\":\"{LABEL}\",\"every\":\"1h\"}}");
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("usage: errtickets run|install [--parent <issue>] [--posthog-key-ref <op ref>] [--linear-key-file <path>] [--env NAME=value] [--dry-run]");
            ExitCode::from(2)
        }
    }
}
