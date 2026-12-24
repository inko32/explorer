//! Developer switches read from the environment (all optional):
//!
//! - `EXPLORER_DEBUG=1` — trace archive backend selection on stderr
//! - `EXPLORER_DEBUG_SELECT=<text>` — preselect items whose name contains
//!   `<text>` after every listing (screenshots, UI tests)
//! - `EXPLORER_ARCHIVE_ORDER=tar,so,cli` — archive backend order
//! - `EXPLORER_SIZE=WxH` — initial window size

pub fn trace() -> bool {
    std::env::var_os("EXPLORER_DEBUG").is_some()
}

pub fn select_pattern() -> Option<String> {
    std::env::var("EXPLORER_DEBUG_SELECT").ok().filter(|s| !s.is_empty())
}

pub fn archive_order() -> Option<String> {
    std::env::var("EXPLORER_ARCHIVE_ORDER").ok()
}

pub fn window_size() -> Option<(f32, f32)> {
    let v = std::env::var("EXPLORER_SIZE").ok()?;
    let (w, h) = v.split_once('x')?;
    Some((w.parse().ok()?, h.parse().ok()?))
}
