//! 休眠屏保: 显示最近在读的书的封面 (设置「休眠显示封面」, 重启后生效)。
//!
//! 做法同 KOReader (frontend/device/kindle/device.lua): 启动脚本在暂停框架前卸载系统屏保模块
//! (非广告版 `screensaver`, 广告版 `ad_screensaver`), 退出时再加载原来的模块,
//! 并用环境变量 `KN_SLEEP_COVER=1` 告诉程序; 进入屏保时运行时渲染 [`SleepPage`] 并整屏闪刷。
//! 自定义屏保期间停用原生状态栏, 窗口管理器保持暂停, 电源等系统服务继续运行。
//!
//! 封面地址: 书目接口解析时顺手记下 (书 id → 封面 URL, 只在内存); 打开阅读页时把当前书的地址写进
//! `data/sleep_cover.json`, 并在后台把大尺寸封面下载进缓存 (休眠时不联网)。

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use kn_platform::InputEvent;
use kn_render::{Bitmap, Rect, HEIGHT_BUCKETS};
use kn_ui::widgets::Ink;
use kn_ui::{Cx, Page, PageId, Transition};
use serde_json::{json, Value};

use crate::store::{self, atomic_write, Paths};
use crate::KinNovel;

/// 书 id → 封面 URL, 最多记这么多本 (超出时丢掉最久没用过的四分之一)
const COVERS_MAX: usize = 2048;

/// 书 id → (封面 URL, 最近一次记下 / 查询的序号)
#[derive(Default)]
struct Covers {
    map: HashMap<i64, (String, u64)>,
    tick: u64,
}

impl Covers {
    fn insert(&mut self, book_id: i64, url: &str) {
        self.tick += 1;
        self.map.insert(book_id, (url.to_string(), self.tick));
        if self.map.len() > COVERS_MAX {
            let mut ticks: Vec<u64> = self.map.values().map(|(_, t)| *t).collect();
            let (_, &mut cut, _) = ticks.select_nth_unstable(COVERS_MAX / 4);
            self.map.retain(|_, (_, t)| *t > cut);
        }
    }

    fn get(&mut self, book_id: i64) -> Option<String> {
        self.tick += 1;
        let tick = self.tick;
        self.map.get_mut(&book_id).map(|(url, t)| {
            *t = tick;
            url.clone()
        })
    }
}

static COVERS: OnceLock<Mutex<Covers>> = OnceLock::new();

fn covers() -> std::sync::MutexGuard<'static, Covers> {
    COVERS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// 启动脚本卸载了系统屏保。
pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("KN_SLEEP_COVER").as_deref() == Ok("1"))
}

/// 记下一本书的封面地址 (书目接口解析时调用)。
pub fn note_cover(book_id: i64, url: &str) {
    if book_id > 0 && !url.is_empty() {
        covers().insert(book_id, url);
    }
}

/// 书目接口里见过的封面地址。
pub fn known_cover(book_id: i64) -> Option<String> {
    covers().get(book_id)
}

fn cover_file(paths: &Paths) -> std::path::PathBuf {
    paths.data_dir().join("sleep_cover.json")
}

/// 休眠封面显示风格配置键。
pub const STYLE_KEY: &str = "sleep_cover_style";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SleepCoverStyle {
    Classic,
    ImageOnly,
}

impl SleepCoverStyle {
    pub fn from_str(s: &str) -> Self {
        if s == "image" {
            Self::ImageOnly
        } else {
            Self::Classic
        }
    }
}

/// 封面在屏保里请求的高度 (按整屏高度取最高清档位, 兼顾「仅封面图片」全屏显示)。
fn cover_height(screen_h: u32) -> u32 {
    screen_h
}

/// 保存的 (书 id, 封面 URL)。
fn saved(paths: &Paths) -> Option<(i64, String)> {
    let v: Value = serde_json::from_slice(&std::fs::read(cover_file(paths)).ok()?).ok()?;
    Some((v.get("book_id")?.as_i64()?, v.get("url")?.as_str()?.to_string()))
}

/// 打开一本书时调用: 记下它的封面并在后台下载大图 (未开启封面屏保时什么都不做)。
pub fn on_book_opened(paths: &Paths, net: Option<kn_net::Client>, book_id: i64, screen_h: u32) {
    if !enabled() {
        return;
    }
    let url = covers().get(book_id);
    let url = match url {
        Some(u) => u,
        None => match saved(paths) {
            Some((id, u)) if id == book_id => u,
            _ => return,
        },
    };
    if saved(paths).as_ref() != Some(&(book_id, url.clone())) {
        if let Err(e) = atomic_write(&cover_file(paths), json!({"book_id": book_id, "url": url}).to_string().as_bytes()) {
            log::warn!("[sleep] 无法保存封面地址: {e}");
        }
    }
    let paths = paths.clone();
    std::thread::spawn(move || {
        if let Err(e) = crate::net::image_bytes(&paths, net.as_ref(), &url, cover_height(screen_h)) {
            log::warn!("[sleep] 封面下载失败: {e}");
        }
    });
}

/// 缓存里最大的一份封面 (先试屏保档位, 再往小找)。
fn cached_cover(paths: &Paths, url: &str, screen_h: u32) -> Option<Vec<u8>> {
    let want = kn_render::height_bucket(cover_height(screen_h));
    let mut buckets: Vec<u32> = HEIGHT_BUCKETS.iter().copied().filter(|&b| b <= want).collect();
    buckets.reverse();
    buckets.into_iter().find_map(|h| crate::net::image_bytes(paths, None, url, h).ok().flatten())
}

/// 屏保页: 支持「经典」(封面/缺省卡片 + 书名、章节与进度信息) 和「仅封面图片」。
#[derive(Default)]
pub struct SleepPage;

fn title_card_lines(title: &str, ink: &Ink, size: f32, max_w: f32) -> Vec<String> {
    let mut lines = Vec::new();
    let mut rest: Vec<char> = title.chars().collect();
    while !rest.is_empty() && lines.len() < 5 {
        let mut n = rest.len();
        while n > 1 && ink.width(&rest[..n].iter().collect::<String>(), size) > max_w {
            n -= 1;
        }
        lines.push(rest.drain(..n).collect::<String>());
    }
    lines
}

fn draw_title_card(ink: &mut Ink, frame: &mut Bitmap, theme: &kn_ui::Theme, m: &kn_ui::widgets::Metrics, bounds: Rect, title: &str, footer: Option<&str>) {
    let card_h = (bounds.h as f32 * 0.78).round().max(1.0) as u32;
    let card_w = ((card_h as f32 * 0.72).round() as u32).min(bounds.w * 4 / 5).max(1);
    let card = Rect::new(bounds.x + (bounds.w as i32 - card_w as i32) / 2, bounds.y + (bounds.h as i32 - card_h as i32) / 2, card_w, card_h);
    let shadow_off = (4.0 * m.scale).round().max(2.0) as i32;
    frame.rounded_rect(Rect::new(card.x + shadow_off, card.y + shadow_off, card.w, card.h), m.radius, Some(theme.mid), None, 0);
    frame.rounded_rect(card, m.radius, Some(theme.background), Some(theme.foreground), 2);
    let inset = (m.margin as i32 / 3).max(8);
    if card.w > 2 * inset as u32 + 8 && card.h > 2 * inset as u32 + 8 {
        frame.rounded_rect(card.inflate(-inset), (m.radius / 2).max(4), None, Some(theme.mid), 1);
    }
    let size = m.title * 1.25;
    let lines = title_card_lines(title, ink, size, (card.w as i32 - 2 * inset - m.margin as i32).max(40) as f32);
    let line_h = (size * 1.5) as i32;
    let mut y = card.y + (card.h as i32 - line_h * lines.len() as i32) / 2;
    for line in &lines {
        ink.text_centered(frame, Rect::new(card.x + inset, y, (card.w as i32 - 2 * inset).max(1) as u32, line_h as u32), line, size, theme.foreground);
        y += line_h;
    }
    if let Some(label) = footer {
        let fh = (m.tiny * 1.4) as i32;
        ink.text_centered(frame, Rect::new(card.x + inset, card.bottom() - inset - fh - m.margin as i32 / 3, (card.w as i32 - 2 * inset).max(1) as u32, fh as u32), label, m.tiny, theme.muted);
    }
}

impl Page<KinNovel> for SleepPage {
    fn id(&self) -> PageId {
        PageId(900)
    }

    fn render(&mut self, cx: &mut Cx<KinNovel>, frame: &mut Bitmap) {
        let theme = cx.theme;
        let m = cx.app.metrics;
        let style = SleepCoverStyle::from_str(&cx.app.config.string(STYLE_KEY, "classic"));
        let (w, h) = (cx.width as i32, cx.height as i32);
        let side = m.margin as i32;
        let last = store::load_last_read(&cx.app.paths);
        let cover_url = saved(&cx.app.paths)
            .filter(|(id, _)| last.as_ref().is_none_or(|l| l.book_id == *id))
            .map(|(_, url)| url)
            .or_else(|| last.as_ref().map(|l| l.cover.clone()).filter(|u| !u.is_empty()));
        let cover_bytes = cover_url.and_then(|url| cached_cover(&cx.app.paths, &url, cx.height));
        let chain = cx.app.ui_fonts.clone();
        let mut ink = Ink { fonts: &*cx.fonts, glyphs: &mut *cx.glyphs, chain: &chain };
        let title_fallback = last.as_ref().map(|l| l.book_name.clone()).filter(|t| !t.is_empty()).unwrap_or_else(|| "KinNovel".into());

        if style == SleepCoverStyle::ImageOnly {
            let image = cover_bytes.and_then(|bytes| {
                kn_render::decode_gray(&bytes, Some((cx.width, cx.height)))
                    .ok()
                    .map(|img| img.fit_within(cx.width, cx.height).dithered())
            });
            match &image {
                Some(img) => {
                    let x = (w - img.width() as i32) / 2;
                    let y = (h - img.height() as i32) / 2;
                    frame.blit(img, img.bounds(), x, y);
                }
                None => {
                    let bounds = Rect::new(side, side, (w - 2 * side).max(1) as u32, (h - 2 * side).max(1) as u32);
                    draw_title_card(&mut ink, frame, &theme, &m, bounds, &title_fallback, Some("KinNovel · 休眠中"));
                }
            }
            return;
        }

        // 经典模式: 上方装帧感封面 / 书名卡, 下方分三行展示书名、章节与阅读进度
        let shadow_off = (4.0 * m.scale).round().max(2.0) as i32;
        let info_h = (m.title * 1.4 + m.small * 1.45 + m.tiny * 1.5) as i32 + side;
        let info_top = h - info_h;
        let area = Rect::new(side, side, (w - 2 * side).max(1) as u32, (info_top - side * 3 / 2).max(1) as u32);
        let max_bw = area.w.saturating_sub(shadow_off as u32 + 4).max(1);
        let max_bh = area.h.saturating_sub(shadow_off as u32 + 4).max(1);
        let image = cover_bytes.and_then(|bytes| {
            kn_render::decode_gray(&bytes, Some((max_bw, max_bh)))
                .ok()
                .map(|img| img.fit_within(max_bw, max_bh).dithered())
        });
        match &image {
            Some(img) => {
                let x = area.x + (area.w as i32 - img.width() as i32) / 2;
                let y = area.y + (area.h as i32 - img.height() as i32) / 2;
                frame.fill_rect(Rect::new(x + shadow_off, y + shadow_off, img.width(), img.height()), theme.mid);
                frame.blit(img, img.bounds(), x, y);
                frame.rounded_rect(Rect::new(x, y, img.width(), img.height()).inflate(1), 0, None, Some(theme.foreground), 1);
            }
            None => draw_title_card(&mut ink, frame, &theme, &m, area, &title_fallback, None),
        }

        frame.fill_rect(Rect::new(side, info_top, (w - 2 * side).max(1) as u32, 1), theme.mid);
        let mut y = info_top + side / 2;
        if let Some(l) = &last {
            let name = ink.fit(&l.book_name, m.title, (w - 2 * side) as f32);
            ink.text(frame, side, y, &name, m.title, theme.foreground);
            y += (m.title * 1.4) as i32;
            let chapter = if l.comic {
                if l.chapter_title.is_empty() { format!("第 {} 话", l.sort_num) } else { l.chapter_title.clone() }
            } else {
                format!("第 {} 章 · {}", l.sort_num, l.chapter_title)
            };
            let chapter = ink.fit(&chapter, m.small, (w - 2 * side) as f32);
            ink.text(frame, side, y, &chapter, m.small, theme.muted);
            if l.pages > 0 {
                let page = (l.page + 1).min(l.pages);
                let pct = (page * 100 / l.pages).min(100);
                let prog = format!("第 {page} / {} 页 · {pct}%", l.pages);
                let pw = ink.width(&prog, m.tiny).ceil() as i32;
                let py = h - side / 2 - (m.tiny * 1.3) as i32;
                let label_w = ink.width("KinNovel · 休眠中", m.tiny).ceil() as i32;
                let max_pw = (w - 2 * side - label_w - side / 2).max(0);
                if pw <= max_pw {
                    ink.text(frame, side, py, &prog, m.tiny, theme.muted);
                }
            }
        }
        let label = "KinNovel · 休眠中";
        let lw = ink.width(label, m.tiny).ceil() as i32;
        ink.text(frame, w - side - lw, h - side / 2 - (m.tiny * 1.3) as i32, label, m.tiny, theme.muted);
    }

    fn on_input(&mut self, _cx: &mut Cx<KinNovel>, _event: &InputEvent) -> Transition<KinNovel> {
        Transition::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_parses_known_and_fallback_values() {
        assert_eq!(SleepCoverStyle::from_str("image"), SleepCoverStyle::ImageOnly);
        assert_eq!(SleepCoverStyle::from_str("classic"), SleepCoverStyle::Classic);
        assert_eq!(SleepCoverStyle::from_str(""), SleepCoverStyle::Classic);
        assert_eq!(SleepCoverStyle::from_str("unknown"), SleepCoverStyle::Classic);
    }

    #[test]
    fn sleep_page_renders_classic_and_image_only_without_cover() {
        let dir = std::env::temp_dir().join(format!("kn-sleep-style-{}", std::process::id()));
        let paths = Paths { app_dir: dir.clone() };
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(paths.cache_dir()).unwrap();
        let last = store::LastRead {
            book_id: 10,
            sort_num: 3,
            comic: false,
            chapter_id: 30,
            book_name: "测试轻小说书名".into(),
            chapter_title: "第三章 启程".into(),
            page: 4,
            pages: 20,
            time: 100,
            cover: String::new(),
        };
        store::save_last_read(&paths, &last).unwrap();
        let mut config = store::Config::load(paths.settings_file());
        let mut fonts = kn_render::FontStore::new();
        let chain = vec![fonts.load_bytes(crate::SYMBOL_FONT.to_vec()).unwrap()];
        let mut glyphs = kn_render::GlyphCache::new(512 * 1024);
        let mut hits = kn_ui::Hits::default();

        for (style, (w, h)) in [("classic", (1236, 1648)), ("image", (1236, 1648)), ("classic", (600, 800)), ("image", (600, 800))] {
            config.set(STYLE_KEY, Value::from(style));
            let cfg = store::Config::load(paths.settings_file());
            let mut app = KinNovel::new(paths.clone(), cfg, chain.clone(), w, h, 300, kn_platform::Frontlight::detect(None), false);
            let mut frame = Bitmap::new(w, h, 255);
            let mut page = SleepPage;
            kn_ui::render_once(&mut app, &mut fonts, &mut glyphs, &mut hits, &mut page, &mut frame);
            assert!(frame.data().iter().any(|&p| p != 255), "{style} {w}x{h} rendered blank");
            app.net_client.shutdown();
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cover_urls_are_bounded_and_keep_recent_books() {
        let mut c = Covers::default();
        c.insert(1, "a");
        for id in 2..10_000 {
            c.insert(id, "u");
            // 正在读的书一直被查询
            if id % 100 == 0 {
                assert_eq!(c.get(1).as_deref(), Some("a"));
            }
        }
        assert!(c.map.len() <= COVERS_MAX);
        assert_eq!(c.get(1).as_deref(), Some("a"));
        assert!(c.get(9_999).is_some());
        assert!(c.get(2).is_none());
    }
}
