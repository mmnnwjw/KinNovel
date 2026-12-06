//! 设置 (从 "我的" 进入): 分三组 —— 阅读 / 显示 / 内容, 顶部分段切换, 任何屏幕尺寸都放得下。
//! 每次改动即时写回 config.json (与 Python 版共用同一份配置与键名)。

use kn_platform::{GestureKind, InputEvent};
use kn_render::{Bitmap, Point, Rect};
use kn_ui::widgets::{self, ButtonStyle, Ink};
use kn_ui::{Cx, HitId, Page, PageId, RefreshHint, Transition};
use serde_json::Value;

use crate::KinNovel;

#[derive(Clone, Copy)]
enum Kind {
    /// 数值: 最小、最大、步长、小数位
    Step { min: f64, max: f64, step: f64, decimals: usize },
    Toggle { default: bool },
    /// 字符串取值循环切换: (配置值, 显示名); 配置值 "" 写成 null (Python 的 None)
    Choice(&'static [(&'static str, &'static str)]),
    /// 锁屏密码 (`pages::lock`): 开 / 关
    LockToggle,
    /// 修改锁屏密码 (开着时可用)
    LockChange,
}

#[derive(Clone, Copy)]
struct Setting {
    key: &'static str,
    label: &'static str,
    note: &'static str,
    kind: Kind,
    default: f64,
}

const fn step(key: &'static str, label: &'static str, note: &'static str, min: f64, max: f64, step: f64, decimals: usize, default: f64) -> Setting {
    Setting { key, label, note, kind: Kind::Step { min, max, step, decimals }, default }
}

const fn toggle(key: &'static str, label: &'static str, note: &'static str, default: bool) -> Setting {
    Setting { key, label, note, kind: Kind::Toggle { default }, default: 0.0 }
}

const CONVERT: &[(&str, &str)] = &[("", "关闭"), ("t2s", "繁转简"), ("s2t", "简转繁")];
const COMIC_DIRECTION: &[(&str, &str)] = &[("ltr", "从左往右"), ("rtl", "从右往左")];
const COMIC_QUALITY: &[(&str, &str)] = &[("high", "高清"), ("standard", "标准")];
const ORIENTATION: &[(&str, &str)] = &[("portrait", "竖屏"), ("landscape", "横屏")];
const LANDSCAPE_SIDE: &[(&str, &str)] = &[("left", "向左转"), ("right", "向右转")];
const UI_REFRESH: &[(&str, &str)] = &[("smooth", "流畅"), ("classic", "经典")];
const SLEEP_COVER_STYLE: &[(&str, &str)] = &[("classic", "经典"), ("image", "仅封面图片")];
/// 漫画分组的下标 (漫画阅读页的 "设置" 直接打开它)。
const COMIC_GROUP: usize = 3;

const GROUPS: &[(&str, &[Setting])] = &[
    (
        "阅读",
        &[
            step("font_size", "正文字号", "", 28.0, 80.0, 4.0, 0, 48.0),
            step("font_weight", "字体粗细", "0 为原始粗细", -4.0, 4.0, 1.0, 0, 0.0),
            step("line_spacing", "行距", "", 1.2, 2.2, 0.1, 1, 1.42),
            step("paragraph_spacing", "段间距", "行", 0.0, 1.5, 0.1, 1, 0.2),
            step("reader_margin", "页边距", "", 16.0, 96.0, 8.0, 0, 34.0),
            toggle("first_line_indent", "首行缩进", "", true),
            Setting { key: "convert", label: "简繁转换", note: "", kind: Kind::Choice(CONVERT), default: 0.0 },
            Setting { key: super::READER_ORIENTATION, label: "屏幕方向", note: "阅读菜单里也能切换", kind: Kind::Choice(ORIENTATION), default: 0.0 },
            toggle("prefetch_chapters", "预加载前后章节", "", false),
        ],
    ),
    (
        "显示",
        &[
            toggle("night_mode", "夜间模式", "", false),
            Setting { key: "ui_refresh_mode", label: "UI 刷新模式", note: "流畅少闪刷，经典兼容旧版", kind: Kind::Choice(UI_REFRESH), default: 0.0 },
            toggle("page_turn_animation", "翻页动画", "PW5 及更新机型", true),
            step(super::SWIPE_STEPS, "翻页动画阶数", "越多越细腻, 动画越长", 6.0, 60.0, 6.0, 0, 12.0),
            Setting { key: super::LANDSCAPE_SIDE, label: "横屏握持", note: "设备往哪边转", kind: Kind::Choice(LANDSCAPE_SIDE), default: 0.0 },
            toggle("page_flash", "翻页全屏刷新", "", false),
            toggle("chapter_start_flash", "章首时全刷", "进入每章第一页时", true),
            toggle("image_page_flash", "插图页自动全刷", "进入或退出插图页时", false),
            step("full_refresh_every", "残影清理间隔 (屏)", "0 为关闭", 0.0, 30.0, 1.0, 0, 6.0),
            toggle("sleep_cover", "休眠显示封面", "重启后生效", false),
            Setting { key: crate::sleep::STYLE_KEY, label: "休眠封面风格", note: "开启休眠封面后生效", kind: Kind::Choice(SLEEP_COVER_STYLE), default: 0.0 },
            toggle(super::tips::CONFIG_ENABLED, "操作提示", "第一次进入页面时弹出", true),
        ],
    ),
    (
        "内容",
        &[
            toggle("ignore_japanese", "忽略日文书籍", "", false),
            toggle("ignore_ai", "忽略 AI 翻译", "", false),
            step("cache_limit_mb", "缓存上限 (MB)", "启动时清理", 64.0, 1024.0, 64.0, 0, 192.0),
            toggle("check_update", "自动检查更新", "每天一次, 访问更新服务器和 GitHub", true),
            Setting { key: "lock_pin", label: "锁屏密码", note: "启动和唤醒时输入 6 位数字", kind: Kind::LockToggle, default: 0.0 },
            Setting { key: "lock_pin", label: "修改锁屏密码", note: "", kind: Kind::LockChange, default: 0.0 },
        ],
    ),
    (
        "漫画",
        &[
            Setting { key: "comic_direction", label: "翻页方向", note: "日漫选从右往左", kind: Kind::Choice(COMIC_DIRECTION), default: 0.0 },
            toggle("comic_page_flash", "每页全屏刷新", "", true),
            Setting { key: super::COMIC_ORIENTATION, label: "屏幕方向", note: "", kind: Kind::Choice(ORIENTATION), default: 0.0 },
            Setting { key: "comic_quality", label: "画质", note: "标准: 更快、更省流量", kind: Kind::Choice(COMIC_QUALITY), default: 0.0 },
            step("comic_prefetch", "预加载页数", "", 1.0, 4.0, 1.0, 0, 2.0),
            step("comic_cache_mb", "漫画缓存 (MB)", "启动时清理", 64.0, 2048.0, 64.0, 0, 256.0),
        ],
    ),
];

const HIT_BACK: HitId = HitId(1);
const GROUP_BASE: u32 = 10;
const SET_BASE: u32 = 100;

#[derive(Default)]
pub struct SettingsPage {
    group: usize,
}

impl SettingsPage {
    pub fn comic() -> Self {
        SettingsPage { group: COMIC_GROUP }
    }
}

/// 正文字号与页边距按 300 ppi 设计, 范围/步长/默认值按本机 ppi 换算 (与阅读页一致)。
fn for_screen(s: &Setting, app: &KinNovel) -> Setting {
    let (min, max, default, step) = match s.key {
        "font_size" => super::reader::font_range(app),
        "reader_margin" => (app.dpi_px(16.0), app.dpi_px(96.0), super::reader::default_margin(app), app.dpi_px(8.0).max(1)),
        _ => return *s,
    };
    let Kind::Step { decimals, .. } = s.kind else { return *s };
    Setting { kind: Kind::Step { min: min as f64, max: max as f64, step: step as f64, decimals }, default: default as f64, ..*s }
}

fn number(config: &crate::store::Config, s: &Setting) -> f64 {
    match s.kind {
        Kind::Toggle { default } => config.bool(s.key, default) as u8 as f64,
        // 已保存的值可能超出本机范围 (换机型 / 低 ppi 缩放): 显示与步进都按钳过的值, 与阅读页实际用的一致
        Kind::Step { min, max, .. } => config.float(s.key, s.default).clamp(min, max),
        Kind::Choice(options) => {
            let v = config.string(s.key, "");
            options.iter().position(|(value, _)| *value == v).unwrap_or(0) as f64
        }
        Kind::LockToggle | Kind::LockChange => super::lock::pin_set(config) as u8 as f64,
    }
}

impl SettingsPage {
    fn change(&mut self, cx: &mut Cx<KinNovel>, s: &Setting, delta: i32) {
        let v = number(&cx.app.config, s);
        match s.kind {
            Kind::Toggle { .. } => {
                let on = v == 0.0;
                cx.app.config.set(s.key, Value::from(on));
                if s.key == super::tips::CONFIG_ENABLED && on {
                    // 重新打开: 之前点过「我知道了」的提示也再显示一次
                    cx.app.config.set(super::tips::CONFIG_SEEN, Value::Array(Vec::new()));
                    cx.app.tips_later.clear();
                }
                if s.key == "night_mode" {
                    cx.app.night = on;
                    cx.request_redraw(RefreshHint::Flash);
                    return;
                }
            }
            Kind::Step { min, max, step, decimals } => {
                let scale = 10f64.powi(decimals as i32);
                let next = (((v + step * delta as f64) * scale).round() / scale).clamp(min, max);
                if next == v {
                    return;
                }
                let value = if decimals == 0 { Value::from(next as i64) } else { Value::from(next) };
                cx.app.config.set(s.key, value);
            }
            Kind::Choice(options) => {
                let (value, _) = options[(v as usize + 1) % options.len()];
                cx.app.config.set(s.key, if value.is_empty() { Value::Null } else { Value::from(value) });
            }
            // 由 on_input 压栈锁屏页处理
            Kind::LockToggle | Kind::LockChange => {}
        }
        cx.request_redraw(RefreshHint::Ui);
    }
}

impl Page<KinNovel> for SettingsPage {
    fn id(&self) -> PageId {
        PageId(131)
    }

    fn render(&mut self, cx: &mut Cx<KinNovel>, frame: &mut Bitmap) {
        let theme = cx.theme;
        let m = cx.app.metrics;
        let chain = cx.app.ui_fonts.clone();
        let mut ink = Ink { fonts: &*cx.fonts, glyphs: &mut *cx.glyphs, chain: &chain };
        let bar = widgets::header(&mut ink, frame, &theme, &m, "设置", &super::status_text(), true, false);
        cx.hits.add(HIT_BACK, Rect::new(0, 0, bar.h, bar.h)).no_feedback();
        let side = m.margin as i32;
        let mut y = bar.bottom() + side / 3;
        let names: Vec<&str> = GROUPS.iter().map(|(name, _)| *name).collect();
        let seg = Rect::new(side, y, cx.width - 2 * m.margin, m.touch);
        widgets::segmented(&mut ink, frame, cx.hits, &theme, &m, seg, &names, self.group, GROUP_BASE);
        y = seg.bottom() + side / 2;

        let count = GROUPS[self.group].1.len().max(1) as i32;
        let max_row = ((cx.height as i32 - y - side / 3) / count).max(m.touch as i32);
        let row_h = ((m.touch as f32 * 1.15) as i32).min(max_row);
        let btn = m.touch as i32;
        let step_w = btn * 3 / 4;
        let step_h = btn * 2 / 3;
        let value_w = (m.body * 2.4) as i32;
        for (i, s) in GROUPS[self.group].1.iter().enumerate() {
            let s = &for_screen(s, cx.app);
            let r = Rect::new(0, y, cx.width, row_h as u32);
            let ctrl_x = match s.kind {
                Kind::Step { .. } => cx.width as i32 - side - step_w * 2 - value_w,
                _ => cx.width as i32 - side - btn * 2,
            };
            let label_y = r.y + (row_h - (m.body * 1.25) as i32) / 2;
            let label_w = ink.width(s.label, m.body).ceil() as i32;
            ink.text(frame, side, label_y, s.label, m.body, theme.foreground);
            let note_x = side + label_w + side / 3;
            let note_max = ctrl_x - note_x - side / 3;
            if !s.note.is_empty() && note_max >= m.tiny as i32 {
                let note = ink.fit(s.note, m.tiny, note_max as f32);
                ink.text(frame, note_x, r.y + (row_h - (m.tiny * 1.25) as i32) / 2, &note, m.tiny, theme.muted);
            }
            let v = number(&cx.app.config, s);
            let id = |k: u32| HitId(SET_BASE + i as u32 * 4 + k);
            // 开关/选项: 右侧一个宽按钮, 整行可点
            let wide = |label: &str, on: bool, ink: &mut Ink, frame: &mut Bitmap| {
                let sw = Rect::new(cx.width as i32 - side - btn * 2, r.y + (row_h - btn * 2 / 3) / 2, (btn * 2) as u32, (btn * 2 / 3) as u32);
                widgets::button(ink, frame, &theme, &m, sw, label, if on { ButtonStyle::Primary } else { ButtonStyle::Secondary });
            };
            match s.kind {
                Kind::Step { min, max, decimals, .. } => {
                    let btn_y = r.y + (row_h - step_h) / 2;
                    let plus = Rect::new(cx.width as i32 - side - step_w, btn_y, step_w as u32, step_h as u32);
                    let value_r = Rect::new(plus.x - value_w, r.y, value_w as u32, row_h as u32);
                    let minus = Rect::new(value_r.x - step_w, btn_y, step_w as u32, step_h as u32);
                    let style = |enabled: bool| if enabled { ButtonStyle::Secondary } else { ButtonStyle::Disabled };
                    widgets::button(&mut ink, frame, &theme, &m, minus, "－", style(v > min));
                    let value_text = if s.key == "full_refresh_every" && v == 0.0 {
                        "关".to_string()
                    } else {
                        format!("{v:.decimals$}")
                    };
                    ink.text_centered(frame, value_r, &value_text, m.body, theme.foreground);
                    widgets::button(&mut ink, frame, &theme, &m, plus, "＋", style(v < max));
                    let pad_x = (btn - step_w).max(0) / 2;
                    let minus_hit = Rect::new(minus.x - pad_x, r.y, btn as u32, row_h as u32);
                    let plus_hit = Rect::new(plus.x - pad_x, r.y, (btn + side / 2) as u32, row_h as u32);
                    cx.hits.add(id(0), minus_hit).feedback_shape(minus, m.radius).enabled(v > min);
                    cx.hits.add(id(1), plus_hit).feedback_shape(plus, m.radius).enabled(v < max);
                }
                Kind::Toggle { .. } => {
                    let on = v != 0.0;
                    wide(if on { "开" } else { "关" }, on, &mut ink, frame);
                    cx.hits.add(id(2), r);
                }
                Kind::Choice(options) => {
                    let index = v as usize;
                    wide(options[index].1, index != 0, &mut ink, frame);
                    cx.hits.add(id(2), r);
                }
                Kind::LockToggle => {
                    let on = v != 0.0;
                    wide(if on { "开" } else { "关" }, on, &mut ink, frame);
                    cx.hits.add(id(2), r);
                }
                Kind::LockChange => {
                    let on = v != 0.0;
                    let sw = Rect::new(cx.width as i32 - side - btn * 2, r.y + (row_h - btn * 2 / 3) / 2, (btn * 2) as u32, (btn * 2 / 3) as u32);
                    widgets::button(&mut ink, frame, &theme, &m, sw, "修改", if on { ButtonStyle::Secondary } else { ButtonStyle::Disabled });
                    cx.hits.add(id(2), r).enabled(on);
                }
            }
            frame.fill_rect(Rect::new(side, r.bottom() - 1, cx.width - 2 * m.margin, 1), theme.mid);
            y += row_h;
        }
    }

    fn on_input(&mut self, cx: &mut Cx<KinNovel>, event: &InputEvent) -> Transition<KinNovel> {
        let InputEvent::Gesture(g) = event else { return Transition::None };
        match g.kind {
            GestureKind::SwipeLeft => {
                if self.group + 1 < GROUPS.len() {
                    self.group += 1;
                    cx.request_ui_redraw(RefreshHint::Flash);
                }
                return Transition::None;
            }
            GestureKind::SwipeRight => {
                if self.group > 0 {
                    self.group -= 1;
                    cx.request_ui_redraw(RefreshHint::Flash);
                }
                return Transition::None;
            }
            GestureKind::Tap => {}
            _ => return Transition::None,
        }
        let Some(hit) = cx.hits.at(Point { x: g.start.0, y: g.start.1 }) else { return Transition::None };
        match hit {
            HIT_BACK => return Transition::Back,
            HitId(id) if (GROUP_BASE..GROUP_BASE + GROUPS.len() as u32).contains(&id) => {
                let group = (id - GROUP_BASE) as usize;
                if group != self.group {
                    self.group = group;
                    cx.request_ui_redraw(RefreshHint::Flash);
                }
            }
            HitId(id) if id >= SET_BASE => {
                let settings = GROUPS[self.group].1;
                let index = ((id - SET_BASE) / 4) as usize;
                if let Some(s) = settings.get(index) {
                    let on = super::lock::pin_set(&cx.app.config);
                    match s.kind {
                        Kind::LockToggle if on => return Transition::Push(Box::new(super::lock::LockPage::verify(super::lock::After::Disable))),
                        Kind::LockToggle => return Transition::Push(Box::new(super::lock::LockPage::enable())),
                        Kind::LockChange if on => return Transition::Push(Box::new(super::lock::LockPage::verify(super::lock::After::Change))),
                        Kind::LockChange => return Transition::None,
                        _ => {}
                    }
                    let delta = if (id - SET_BASE) % 4 == 0 { -1 } else { 1 };
                    let s = for_screen(s, cx.app);
                    self.change(cx, &s, delta);
                }
            }
            _ => {}
        }
        Transition::None
    }
}
