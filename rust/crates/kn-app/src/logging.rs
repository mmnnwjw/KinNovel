//! 统一日志输出: 带本地时间戳与单字母级别 (`[E]`/`[W]`/`[I]`/`[D]`), 单次锁写入 stderr,
//! 避免多线程交错; 过滤第三方依赖 (rustls 等) 的噪音。
//!
//! 级别优先级: `KN_LOG=error|warn|info|debug` > `KN_DEBUG=1` (等于 `debug`) > 默认 `info`。

use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use log::{Level, LevelFilter, Metadata, Record};

static SHOW_MILLIS: AtomicBool = AtomicBool::new(false);
static LOGGER: Logger = Logger;

struct Logger;

fn parse_level(kn_log: Option<&str>, has_kn_debug: bool) -> LevelFilter {
    match kn_log.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        Some("error") => LevelFilter::Error,
        Some("warn") | Some("warning") => LevelFilter::Warn,
        Some("info") => LevelFilter::Info,
        Some("debug") | Some("trace") => LevelFilter::Debug,
        Some("off") => LevelFilter::Off,
        _ if has_kn_debug => LevelFilter::Debug,
        _ => LevelFilter::Info,
    }
}

fn target_allowed(target: &str) -> bool {
    target.starts_with("kinnovel") || target.starts_with("kn_")
}

fn level_tag(level: Level) -> char {
    match level {
        Level::Error => 'E',
        Level::Warn => 'W',
        Level::Info => 'I',
        Level::Debug | Level::Trace => 'D',
    }
}

pub fn format_timestamp(unix_secs: i64, millis: Option<u32>) -> String {
    let local = unix_secs + crate::tz::local_utc_offset_secs(unix_secs);
    let days = local.div_euclid(86_400);
    let secs_of_day = local.rem_euclid(86_400);
    let (y, m, d) = crate::stats::civil_from_days(days);
    let hh = secs_of_day / 3600;
    let mm = (secs_of_day % 3600) / 60;
    let ss = secs_of_day % 60;
    match millis {
        Some(ms) => format!("{y:04}-{m:02}-{d:02} {hh:02}:{mm:02}:{ss:02}.{ms:03}"),
        None => format!("{y:04}-{m:02}-{d:02} {hh:02}:{mm:02}:{ss:02}"),
    }
}

pub fn now_timestamp(with_millis: bool) -> String {
    let dur = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = dur.as_secs() as i64;
    let millis = with_millis.then_some(dur.subsec_millis());
    format_timestamp(secs, millis)
}

impl log::Log for Logger {
    fn enabled(&self, meta: &Metadata) -> bool {
        target_allowed(meta.target())
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let ts = now_timestamp(SHOW_MILLIS.load(Ordering::Relaxed));
        let tag = level_tag(record.level());
        let line = format!("{ts} [{tag}] {}\n", record.args());
        let mut out = std::io::stderr().lock();
        let _ = out.write_all(line.as_bytes());
    }

    fn flush(&self) {
        let _ = std::io::stderr().flush();
    }
}

pub fn init() {
    let env_log = std::env::var("KN_LOG").ok();
    let level = parse_level(env_log.as_deref(), std::env::var_os("KN_DEBUG").is_some());
    SHOW_MILLIS.store(level >= LevelFilter::Debug, Ordering::Relaxed);
    let _ = log::set_logger(&LOGGER);
    log::set_max_level(level);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_timestamp_formats_seconds_and_millis() {
        // 2026-10-11 04:05:06 UTC → 在 UTC+8 下应为 12:05:06
        let utc_secs = 1_791_691_506;
        let offset = crate::tz::local_utc_offset_secs(utc_secs);
        let expected_local = utc_secs + offset;
        let days = expected_local.div_euclid(86_400);
        let sod = expected_local.rem_euclid(86_400);
        let (y, m, d) = crate::stats::civil_from_days(days);
        let base = format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}", sod / 3600, (sod % 3600) / 60, sod % 60);
        assert_eq!(format_timestamp(utc_secs, None), base);
        assert_eq!(format_timestamp(utc_secs, Some(42)), format!("{base}.042"));
    }

    #[test]
    fn parse_level_prefers_kn_log_then_kn_debug() {
        assert_eq!(parse_level(None, false), LevelFilter::Info);
        assert_eq!(parse_level(None, true), LevelFilter::Debug);
        assert_eq!(parse_level(Some("warn"), true), LevelFilter::Warn);
        assert_eq!(parse_level(Some("ERROR"), false), LevelFilter::Error);
        assert_eq!(parse_level(Some("debug"), false), LevelFilter::Debug);
        assert_eq!(parse_level(Some("garbage"), true), LevelFilter::Debug);
        assert_eq!(parse_level(Some("garbage"), false), LevelFilter::Info);
    }

    #[test]
    fn target_filter_accepts_only_kn_crates() {
        assert!(target_allowed("kinnovel::pages::reader"));
        assert!(target_allowed("kn_ui::app"));
        assert!(target_allowed("kn_platform::display"));
        assert!(target_allowed("kn_net::client"));
        assert!(!target_allowed("rustls::client::hs"));
        assert!(!target_allowed("tungstenite::handshake"));
    }
}
