//! The print of a walk's look, as `lookPrint` of `src/slow.mjs` makes it: the first 12 characters of the URL-safe
//! base64 of the SHA-256 of `JSON.stringify([owners read, processes read, rules, "low"?])`. A look keep in `cache.json`
//! is reused only when this print is the same, so the print must match Node's byte for byte. The rules arrive as the
//! JSON text Node would stringify (the rule registry is not ported yet); `None` is `null`.

/// SHA-256 of `data` (FIPS 180-4), by the one hasher of `plaincopy`.
pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut h = crate::plaincopy::Hasher::new(crate::plaincopy::Algo::Sha256);
    h.update(data);
    let mut out = [0u8; 32];
    out.copy_from_slice(&h.finish());
    out
}

/// URL-safe base64 with no padding.
fn base64url(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut s = String::new();
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..=c.len() {
            s.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    s
}

/// `lookPrint(look, rules, low)`: `owners_read` and `procs_read` say whether the look holds an owner list and a
/// process list; `rules_json` is the JSON text of the rules print (`None` for `null`).
pub fn look_print(
    owners_read: bool,
    procs_read: bool,
    rules_json: Option<&str>,
    low: bool,
) -> String {
    let what = format!(
        "[{owners_read},{procs_read},{}{}]",
        rules_json.unwrap_or("null"),
        if low { ",\"low\"" } else { "" }
    );
    base64url(&sha256(what.as_bytes()))[..12].to_string()
}

/// One folder rule as `rulesPrint` of `src/daemon.mjs` lists it: `[name, on, owner ?? null, judge ?? null, marks ?? null]`.
#[derive(Debug, Clone, PartialEq)]
pub struct RuleEntry {
    pub name: String,
    pub on: bool,
    pub owner: Option<String>,
    pub judge: Option<String>,
    pub marks: Option<crate::json::Json>,
}

/// The boot time in ten-minute units: `Math.round((now - uptime * 1000) / 600000)` (a half rounds up).
pub fn boot_minute(now_ms: i64, uptime_secs: f64) -> i64 {
    ((now_ms as f64 - uptime_secs * 1000.0) / 600_000.0 + 0.5).floor() as i64
}

/// The JSON text of `[rulesPrint, bootMinute]`, the rules part of a look print, as `JSON.stringify` writes it.
pub fn rules_json(rules: &[RuleEntry], boot_minute: i64) -> String {
    use crate::json::Json;
    let s = |v: &Option<String>| v.clone().map_or(Json::Null, Json::Str);
    let list = rules
        .iter()
        .map(|r| {
            Json::Arr(vec![
                Json::Str(r.name.clone()),
                Json::Bool(r.on),
                s(&r.owner),
                s(&r.judge),
                r.marks.clone().unwrap_or(Json::Null),
            ])
        })
        .collect();
    Json::Arr(vec![Json::Arr(list), Json::Num(boot_minute as f64)]).render()
}

/// `lookPrint(look, [rulesPrint, bootMinute], low)` from the rule entries the loop holds.
pub fn look_print_rules(
    owners_read: bool,
    procs_read: bool,
    rules: &[RuleEntry],
    boot_minute: i64,
    low: bool,
) -> String {
    look_print(
        owners_read,
        procs_read,
        Some(&rules_json(rules, boot_minute)),
        low,
    )
}

/// The look print the Rust loop writes into its look keeps, made to equal the print the Node loop makes on the same
/// machine: Node's look holds an owner list and a process list, and its rules part carries the boot minute from
/// `os.uptime()` (whole seconds since `kern.boottime`). `boot_secs` is the machine's start; `None` leaves the boot
/// minute at 0, which no Node print equals, so Node's keeps are then asked again, never trusted.
pub fn node_equal_print(entries: &[RuleEntry], now_ms: i64, boot_secs: Option<i64>) -> String {
    look_print(
        true,
        true,
        Some(&node_equal_rules_json(entries, now_ms, boot_secs)),
        false,
    )
}

/// The rules part of `node_equal_print`: the registered rules and the boot minute, as Node writes them. A walk that
/// does not own the cache gives this text to the slow pass, so a look keep the Node engine wrote is answered.
pub fn node_equal_rules_json(entries: &[RuleEntry], now_ms: i64, boot_secs: Option<i64>) -> String {
    let minute = boot_secs.map_or(0, |b| boot_minute(now_ms, (now_ms / 1000 - b) as f64));
    rules_json(entries, minute)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_the_known_vectors() {
        let hex = |d: &[u8]| crate::plaincopy::hex(&sha256(d));
        assert_eq!(
            hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }
}
