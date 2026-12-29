//! The verdict on one Docker image, the same as `judgeImage` in `src/docker-images.mjs`: no container uses it, it has a
//! registry digest, nothing is built on it, its registry still has the digest and it has been unused for the idle time,
//! while space is low. `test/docker-cases/images.json` holds the cases both engines judge. This part only judges: the
//! Rust engine runs no Docker program, so it reads no image and removes none.

/// What an image shows the judge. `registry` is the registry's answer: "same", "gone", "signin" or "unanswered".
pub struct Image<'a> {
    pub used: bool,
    pub digests: usize,
    pub layers_known: bool,
    pub has_child: bool,
    pub unused_since_ms: Option<i64>,
    pub registry: &'a str,
}

/// The idle time an image needs before it goes: 24 hours.
pub const UNUSED_MS: i64 = 24 * 60 * 60 * 1000;

/// `None` when the image goes, else the reason it stays; the order is the Node engine's.
pub fn keep_reason(
    image: &Image,
    now_ms: i64,
    low_space: bool,
    unused_ms: i64,
) -> Option<&'static str> {
    if !low_space {
        return Some("space-not-low");
    }
    if image.used {
        return Some("in-use");
    }
    if image.digests == 0 {
        return Some("no-digest");
    }
    if !image.layers_known {
        return Some("layers-unknown");
    }
    if image.has_child {
        return Some("base-of-another");
    }
    let Some(since) = image.unused_since_ms else {
        return Some("not-seen-unused");
    };
    if now_ms - since < unused_ms {
        return Some("too-new");
    }
    match image.registry {
        "same" => None,
        "gone" => Some("registry-gone"),
        "signin" => Some("registry-signin"),
        _ => Some("registry-unanswered"),
    }
}
