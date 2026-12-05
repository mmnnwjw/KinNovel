//! 签到日历、补签卡与账户详情 (成长/漫画额度 + 金币/积分流水), 对照网页版 `SignInDialog.vue` / `User/Account.vue`。
//! 压栈页面, 有返回箭头, 没有标签栏。

use std::any::Any;
use std::collections::HashSet;

use kn_platform::{GestureKind, InputEvent};
use kn_render::{Bitmap, Point, Rect};
use kn_ui::widgets::{self, ButtonStyle, Ink};
use kn_ui::{Cx, HitId, Page, PageId, RefreshHint, Transition};

use crate::api::{self, LedgerPage, MyInfo, OwnedItem, SignInCalendar};
use crate::stats::civil_from_days;
use crate::KinNovel;

const HIT_BACK: HitId = HitId(1);
const HIT_SIGN_IN: HitId = HitId(2);
const HIT_PREV_MONTH: HitId = HitId(3);
const HIT_NEXT_MONTH: HitId = HitId(4);
const HIT_SHOP: HitId = HitId(5);
const HIT_PREV_LOG: HitId = HitId(6);
const HIT_NEXT_LOG: HitId = HitId(7);
const HIT_RETRY: HitId = HitId(8);
const HIT_CONFIRM: HitId = HitId(9);
const HIT_CANCEL: HitId = HitId(10);
const SEG_TAB_BASE: u32 = 20;
const DAY_BASE: u32 = 100;
const TOAST_TOKEN: u32 = 1;
const MAKEUP_WINDOW_DAYS: i64 = 30;
const SIGN_MAKEUP_KEY: &str = "sign_makeup";
const WEEK_LABELS: [&str; 7] = ["日", "一", "二", "三", "四", "五", "六"];

enum Fetch<T> {
    Loading,
    Error(String),
    Ready(T),
}

struct InfoLoaded(Result<MyInfo, String>);
struct CalendarLoaded(i32, u32, Result<SignInCalendar, String>);
struct CardsLoaded(Result<i64, String>);
struct LedgerLoaded(usize, i64, Result<LedgerPage, String>);
struct SignInDone(Result<(), String>);
struct MakeupDone(Result<api::MakeupResult, String>);

/// 1970-01-01 起的天数 ← 公历日期 (Howard Hinnant 算法)。
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = y - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = m as i64 + if m > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn utc_today_days() -> i64 {
    crate::store::unix_now().div_euclid(86_400)
}

fn shift_ym(year: i32, month: u32, delta: i32) -> (i32, u32) {
    let total = year * 12 + (month as i32 - 1) + delta;
    (total.div_euclid(12), total.rem_euclid(12) as u32 + 1)
}

fn days_in_month(year: i32, month: u32) -> u32 {
    let (ny, nm) = shift_ym(year, month, 1);
    (days_from_civil(ny as i64, nm, 1) - days_from_civil(year as i64, month, 1)) as u32
}

pub struct CheckInPage {
    tab: usize,
    info: Option<MyInfo>,
    year: i32,
    month: u32,
    calendar: Fetch<SignInCalendar>,
    makeup_cards: i64,
    coin_log: Option<Fetch<LedgerPage>>,
    coin_page: i64,
    point_log: Option<Fetch<LedgerPage>>,
    point_page: i64,
    busy: bool,
    confirm_makeup: Option<String>,
    toast: Option<String>,
}

impl CheckInPage {
    pub fn new() -> Self {
        let (y, m, _) = civil_from_days(utc_today_days());
        CheckInPage {
            tab: 0,
            info: None,
            year: y as i32,
            month: m,
            calendar: Fetch::Loading,
            makeup_cards: 0,
            coin_log: None,
            coin_page: 1,
            point_log: None,
            point_page: 1,
            busy: false,
            confirm_makeup: None,
            toast: None,
        }
    }

    fn show_toast(&mut self, cx: &mut Cx<KinNovel>, text: impl Into<String>) {
        self.toast = Some(text.into());
        cx.after(std::time::Duration::from_secs(2), TOAST_TOKEN);
        cx.request_redraw(RefreshHint::Ui);
    }

    fn load_info(&mut self, cx: &mut Cx<KinNovel>) {
        let net = cx.app.net();
        cx.spawn_droppable(move || InfoLoaded(api::load_my_info(net.as_ref())));
    }

    fn load_calendar(&mut self, cx: &mut Cx<KinNovel>) {
        self.calendar = Fetch::Loading;
        let (net, y, m) = (cx.app.net(), self.year, self.month);
        cx.spawn_droppable(move || CalendarLoaded(y, m, api::load_sign_in_calendar(net.as_ref(), y, m)));
    }

    fn load_cards(&mut self, cx: &mut Cx<KinNovel>) {
        let net = cx.app.net();
        cx.spawn_droppable(move || {
            let res = api::load_my_items(net.as_ref()).map(|items: Vec<OwnedItem>| {
                items.into_iter().find(|it| it.key == SIGN_MAKEUP_KEY).map_or(0, |it| it.quantity)
            });
            CardsLoaded(res)
        });
    }

    fn load_ledger(&mut self, cx: &mut Cx<KinNovel>, tab: usize, page: i64) {
        let net = cx.app.net();
        if tab == 1 {
            self.coin_page = page;
            self.coin_log = Some(Fetch::Loading);
            cx.spawn_droppable(move || LedgerLoaded(1, page, api::load_coin_log(net.as_ref(), page, 12)));
        } else {
            self.point_page = page;
            self.point_log = Some(Fetch::Loading);
            cx.spawn_droppable(move || LedgerLoaded(2, page, api::load_point_log(net.as_ref(), page, 12)));
        }
    }
}

impl Page<KinNovel> for CheckInPage {
    fn id(&self) -> PageId {
        PageId(360)
    }

    fn enter(&mut self, cx: &mut Cx<KinNovel>, returning: bool) {
        if let Some(info) = &cx.app.my_info {
            self.info = Some(info.clone());
        }
        if !returning {
            self.load_info(cx);
            self.load_calendar(cx);
            self.load_cards(cx);
        }
    }

    fn on_message(&mut self, cx: &mut Cx<KinNovel>, msg: Box<dyn Any + Send>) {
        let msg = match msg.downcast::<InfoLoaded>() {
            Ok(l) => {
                if let Ok(info) = l.0 {
                    cx.app.my_info = Some(info.clone());
                    self.info = Some(info);
                    cx.request_redraw(RefreshHint::Ui);
                }
                return;
            }
            Err(other) => other,
        };
        let msg = match msg.downcast::<CalendarLoaded>() {
            Ok(l) => {
                if l.0 == self.year && l.1 == self.month {
                    self.calendar = match l.2 {
                        Ok(c) => Fetch::Ready(c),
                        Err(e) => Fetch::Error(e),
                    };
                    cx.request_redraw(RefreshHint::Ui);
                }
                return;
            }
            Err(other) => other,
        };
        let msg = match msg.downcast::<CardsLoaded>() {
            Ok(l) => {
                if let Ok(q) = l.0 {
                    self.makeup_cards = q;
                    cx.request_redraw(RefreshHint::Ui);
                }
                return;
            }
            Err(other) => other,
        };
        let msg = match msg.downcast::<LedgerLoaded>() {
            Ok(l) => {
                let state = match l.2 {
                    Ok(p) => Fetch::Ready(p),
                    Err(e) => Fetch::Error(e),
                };
                if l.0 == 1 && l.1 == self.coin_page {
                    self.coin_log = Some(state);
                } else if l.0 == 2 && l.1 == self.point_page {
                    self.point_log = Some(state);
                }
                cx.request_redraw(RefreshHint::Ui);
                return;
            }
            Err(other) => other,
        };
        let msg = match msg.downcast::<SignInDone>() {
            Ok(d) => {
                self.busy = false;
                match d.0 {
                    Ok(()) => {
                        self.show_toast(cx, "签到成功");
                        self.load_info(cx);
                        self.load_calendar(cx);
                    }
                    Err(e) => self.show_toast(cx, format!("签到失败: {e}")),
                }
                cx.request_redraw(RefreshHint::Ui);
                return;
            }
            Err(other) => other,
        };
        if let Ok(m) = msg.downcast::<MakeupDone>() {
            self.busy = false;
            match m.0 {
                Ok(res) => {
                    self.makeup_cards = res.owned;
                    self.show_toast(cx, format!("补签成功 · 连签 {} 天", res.streak));
                    self.load_info(cx);
                    self.load_calendar(cx);
                }
                Err(e) => self.show_toast(cx, format!("补签失败: {e}")),
            }
            cx.request_redraw(RefreshHint::Ui);
        }
    }

    fn on_timer(&mut self, cx: &mut Cx<KinNovel>, token: u32) {
        if token == TOAST_TOKEN && self.toast.take().is_some() {
            cx.request_redraw(RefreshHint::Ui);
        }
    }

    fn render(&mut self, cx: &mut Cx<KinNovel>, frame: &mut Bitmap) {
        let (theme, m) = (cx.theme, cx.app.metrics);
        let chain = cx.app.ui_fonts.clone();
        let mut ink = Ink { fonts: &*cx.fonts, glyphs: &mut *cx.glyphs, chain: &chain };
        let bar = widgets::header(&mut ink, frame, &theme, &m, "签到与账户", &super::status_text(), true, false);
        cx.hits.add(HIT_BACK, Rect::new(0, 0, bar.h, bar.h)).no_feedback();

        let side = m.margin as i32;
        let gap = side / 3;
        let line_h = (m.small * 1.5) as i32;
        let card_h = (line_h * 2 + side) as u32;
        let card = Rect::new(side, bar.bottom() + gap, cx.width - 2 * m.margin, card_h);
        widgets::card(frame, &theme, &m, card);

        let pad = side / 2;
        let tw = (card.w as i32 - 2 * pad) as f32;
        if let Some(info) = &self.info {
            let exp_text = match info.next_level_exp {
                Some(next) if next > 0 => format!("经验 {}/{}", info.exp, next),
                _ => format!("经验 {}", info.exp),
            };
            let ew = ink.width(&exp_text, m.small).ceil() as i32;
            ink.text(frame, card.right() - pad - ew, card.y + pad, &exp_text, m.small, theme.muted);
            let left = ink.fit(&format!("{} · Lv.{}", info.user_name, info.level), m.body, tw - ew as f32 - gap as f32);
            ink.text(frame, card.x + pad, card.y + pad, &left, m.body, theme.foreground);
            let row2 = ink.fit(
                &format!("金币 {} · 今日免费漫画 {} 页 · 额度 {} 点", info.coin, info.comic_quota_today, info.comic_quota),
                m.small,
                tw,
            );
            ink.text(frame, card.x + pad, card.y + pad + line_h, &row2, m.small, theme.muted);
        } else {
            ink.text(frame, card.x + pad, card.y + pad, "正在获取账户信息…", m.body, theme.muted);
        }

        let seg_rect = Rect::new(side, card.bottom() + gap, cx.width - 2 * m.margin, m.touch);
        widgets::segmented(&mut ink, frame, cx.hits, &theme, &m, seg_rect, &["签到日历", "金币流水", "积分流水"], self.tab, SEG_TAB_BASE);
        let top = seg_rect.bottom() + gap;

        if self.tab == 0 {
            self.render_calendar(&mut ink, cx.hits, theme, m, cx.width, cx.height, frame, top);
        } else {
            self.render_ledger(&mut ink, cx.hits, theme, m, cx.width, cx.height, frame, top);
        }

        if let Some(date) = &self.confirm_makeup {
            let msg = format!("消耗 1 张补签卡补签 {date}？（当前持有 {} 张）", self.makeup_cards);
            widgets::dialog(
                &mut ink,
                frame,
                cx.hits,
                &theme,
                &m,
                "使用补签卡",
                &[&msg],
                &[("取消", HIT_CANCEL, ButtonStyle::Secondary), ("确认补签", HIT_CONFIRM, ButtonStyle::Primary)],
            );
        }
        if let Some(text) = &self.toast {
            widgets::toast(&mut ink, frame, &theme, &m, text, cx.height as i32 - m.margin as i32);
        }
    }

    fn on_input(&mut self, cx: &mut Cx<KinNovel>, event: &InputEvent) -> Transition<KinNovel> {
        let InputEvent::Gesture(g) = event else { return Transition::None };
        if self.confirm_makeup.is_some() {
            if g.kind == GestureKind::Tap {
                match cx.hits.at(Point { x: g.start.0, y: g.start.1 }) {
                    Some(HIT_CONFIRM) if !self.busy => {
                        if let Some(date) = self.confirm_makeup.take() {
                            self.busy = true;
                            let net = cx.app.net();
                            cx.spawn(move || MakeupDone(api::use_sign_makeup_card(net.as_ref(), &date)));
                        }
                        cx.request_ui_redraw(RefreshHint::Clean);
                    }
                    Some(HIT_CANCEL) => {
                        self.confirm_makeup = None;
                        cx.request_ui_redraw(RefreshHint::Clean);
                    }
                    _ => {}
                }
            }
            return Transition::None;
        }
        if self.tab != 0 {
            match g.kind {
                GestureKind::SwipeUp | GestureKind::SwipeLeft => {
                    self.turn_ledger(cx, 1);
                    return Transition::None;
                }
                GestureKind::SwipeDown | GestureKind::SwipeRight => {
                    self.turn_ledger(cx, -1);
                    return Transition::None;
                }
                GestureKind::Tap => {}
                _ => return Transition::None,
            }
        } else if g.kind != GestureKind::Tap {
            return Transition::None;
        }
        let Some(hit) = cx.hits.at(Point { x: g.start.0, y: g.start.1 }) else { return Transition::None };
        match hit {
            HIT_BACK => Transition::Back,
            HitId(id) if (SEG_TAB_BASE..SEG_TAB_BASE + 3).contains(&id) => {
                let tab = (id - SEG_TAB_BASE) as usize;
                if tab != self.tab {
                    self.tab = tab;
                    if tab == 1 && self.coin_log.is_none() {
                        self.load_ledger(cx, 1, 1);
                    } else if tab == 2 && self.point_log.is_none() {
                        self.load_ledger(cx, 2, 1);
                    }
                    cx.request_redraw(RefreshHint::Ui);
                }
                Transition::None
            }
            HIT_SIGN_IN if !self.busy => {
                self.busy = true;
                let net = cx.app.net();
                cx.spawn(move || SignInDone(api::sign_in(net.as_ref())));
                cx.request_redraw(RefreshHint::Ui);
                Transition::None
            }
            HIT_PREV_MONTH => {
                let (y, m) = shift_ym(self.year, self.month, -1);
                self.year = y;
                self.month = m;
                self.load_calendar(cx);
                cx.request_redraw(RefreshHint::Ui);
                Transition::None
            }
            HIT_NEXT_MONTH => {
                let (y, m) = shift_ym(self.year, self.month, 1);
                self.year = y;
                self.month = m;
                self.load_calendar(cx);
                cx.request_redraw(RefreshHint::Ui);
                Transition::None
            }
            HIT_SHOP => Transition::Push(Box::new(super::shop::ShopPage::new())),
            HIT_RETRY => {
                if self.tab == 0 {
                    self.load_calendar(cx);
                } else {
                    let page = if self.tab == 1 { self.coin_page } else { self.point_page };
                    self.load_ledger(cx, self.tab, page);
                }
                cx.request_redraw(RefreshHint::Ui);
                Transition::None
            }
            HIT_PREV_LOG => {
                self.turn_ledger(cx, -1);
                Transition::None
            }
            HIT_NEXT_LOG => {
                self.turn_ledger(cx, 1);
                Transition::None
            }
            HitId(id) if (DAY_BASE + 1..=DAY_BASE + 31).contains(&id) => {
                let day = id - DAY_BASE;
                self.confirm_makeup = Some(format!("{:04}-{:02}-{:02}", self.year, self.month, day));
                cx.request_redraw(RefreshHint::Ui);
                Transition::None
            }
            _ => Transition::None,
        }
    }
}

impl CheckInPage {
    fn turn_ledger(&mut self, cx: &mut Cx<KinNovel>, delta: i64) {
        let (log, cur) = if self.tab == 1 { (&self.coin_log, self.coin_page) } else { (&self.point_log, self.point_page) };
        let total = match log {
            Some(Fetch::Ready(p)) => p.total_pages,
            _ => return,
        };
        let next = (cur + delta).clamp(1, total.max(1));
        if next != cur {
            self.load_ledger(cx, self.tab, next);
            cx.request_redraw(RefreshHint::Ui);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_calendar(&self, ink: &mut Ink, hits: &mut kn_ui::Hits, theme: kn_ui::Theme, m: widgets::Metrics, width: u32, height: u32, frame: &mut Bitmap, mut y: i32) {
        let side = m.margin as i32;
        let gap = side / 3;

        let signed_today = self.info.as_ref().is_some_and(|i| i.today_signed);
        let streak = self.info.as_ref().map_or(0, |i| i.sign_streak);
        let btn_w = (m.touch as f32 * 2.3) as u32;
        let sign_rect = Rect::new(width as i32 - side - btn_w as i32, y, btn_w, m.touch);
        let sign_label = if self.busy { "提交中…" } else if signed_today { "今日已签" } else { "每日签到" };
        let can_sign = !signed_today && !self.busy;
        widgets::button(ink, frame, &theme, &m, sign_rect, sign_label, if can_sign { ButtonStyle::Primary } else { ButtonStyle::Disabled });
        hits.add(HIT_SIGN_IN, sign_rect).rounded(m.radius).enabled(can_sign);

        let status = ink.fit(&format!("连续签到 {streak} 天 · 补签卡 {} 张", self.makeup_cards), m.body, (sign_rect.x - side - gap) as f32);
        ink.text(frame, side, y + (m.touch as i32 - (m.body * 1.25) as i32) / 2, &status, m.body, theme.foreground);
        y += m.touch as i32 + gap;

        let today_days = utc_today_days();
        let (today_y, today_m, _) = civil_from_days(today_days);
        let month_start = days_from_civil(self.year as i64, self.month, 1);
        let can_prev = month_start > today_days - MAKEUP_WINDOW_DAYS;
        let can_next = (self.year as i64, self.month) < (today_y, today_m);
        let nav_w = (m.touch as f32 * 1.5) as u32;
        let prev_rect = Rect::new(side, y, nav_w, m.touch);
        widgets::button(ink, frame, &theme, &m, prev_rect, "◀", if can_prev { ButtonStyle::Secondary } else { ButtonStyle::Disabled });
        hits.add(HIT_PREV_MONTH, prev_rect).rounded(m.radius).enabled(can_prev);

        let shop_w = (m.touch as f32 * 1.8) as u32;
        let shop_rect = Rect::new(width as i32 - side - shop_w as i32, y, shop_w, m.touch);
        widgets::button(ink, frame, &theme, &m, shop_rect, "商城", ButtonStyle::Secondary);
        hits.add(HIT_SHOP, shop_rect).rounded(m.radius);

        let next_rect = Rect::new(shop_rect.x - gap - nav_w as i32, y, nav_w, m.touch);
        widgets::button(ink, frame, &theme, &m, next_rect, "▶", if can_next { ButtonStyle::Secondary } else { ButtonStyle::Disabled });
        hits.add(HIT_NEXT_MONTH, next_rect).rounded(m.radius).enabled(can_next);

        let month_rect = Rect::new(prev_rect.right() + gap, y, (next_rect.x - gap - prev_rect.right() - gap).max(0) as u32, m.touch);
        ink.text_centered(frame, month_rect, &format!("{} 年 {} 月 (UTC)", self.year, self.month), m.body, theme.foreground);
        y += m.touch as i32 + gap;

        let cal = match &self.calendar {
            Fetch::Loading => {
                let area = Rect::new(0, y, width, (height as i32 - y).max(0) as u32);
                widgets::state_message(ink, frame, hits, &theme, &m, area, "加载日历中…", None);
                return;
            }
            Fetch::Error(e) => {
                let area = Rect::new(0, y, width, (height as i32 - y).max(0) as u32);
                let text = format!("加载失败\n{}", ink.fit(e, m.small, (width - 2 * m.margin) as f32));
                widgets::state_message(ink, frame, hits, &theme, &m, area, &text, Some(("重试", HIT_RETRY)));
                return;
            }
            Fetch::Ready(c) => c,
        };

        let signed: HashSet<u32> = cal.days.iter().map(|d| d.day).collect();
        let grid_w = width as i32 - 2 * side;
        let cell_gap = (gap / 2).max(4);
        let cell_w = ((grid_w - cell_gap * 6) / 7).max(1);
        let week_h = (m.small * 1.5) as i32;
        for (i, w) in WEEK_LABELS.iter().enumerate() {
            let r = Rect::new(side + i as i32 * (cell_w + cell_gap), y, cell_w as u32, week_h as u32);
            ink.text_centered(frame, r, w, m.small, theme.muted);
        }
        y += week_h + cell_gap / 2;

        let footer_h = (m.small * 2.0) as i32 + side;
        let cell_h = ((height as i32 - y - footer_h - cell_gap * 5) / 6).min(cell_w).max(m.touch as i32);
        let first_weekday = (month_start + 4).rem_euclid(7) as usize;
        let dim = days_in_month(self.year, self.month);
        let floor = today_days - MAKEUP_WINDOW_DAYS;
        for d in 1..=dim {
            let idx = first_weekday + (d - 1) as usize;
            let (col, row) = (idx % 7, idx / 7);
            let r = Rect::new(side + col as i32 * (cell_w + cell_gap), y + row as i32 * (cell_h + cell_gap), cell_w as u32, cell_h as u32);
            let day_days = month_start + (d - 1) as i64;
            let is_signed = signed.contains(&d);
            let is_today = day_days == today_days;
            let can_makeup = self.makeup_cards > 0 && !is_signed && day_days < today_days && day_days >= floor;
            let (fill, border, bw) = match (is_signed, is_today, can_makeup) {
                (true, true, _) => (Some(theme.light), Some(theme.foreground), 4),
                (true, false, _) => (Some(theme.light), Some(theme.foreground), 2),
                (false, true, _) => (None, Some(theme.foreground), 3),
                (false, false, true) => (None, Some(theme.mid), 2),
                _ => (None, None, 0),
            };
            if fill.is_some() || border.is_some() {
                frame.rounded_rect(r, m.radius, fill, border, bw);
            }
            let label = match (is_signed, can_makeup) {
                (true, _) => format!("{d}\n✓"),
                (false, true) => format!("{d}\n补"),
                _ => d.to_string(),
            };
            if label.contains('\n') {
                let (top, bot) = label.split_once('\n').unwrap();
                let r_top = Rect::new(r.x, r.y + r.h as i32 / 8, r.w, r.h / 2);
                let r_bot = Rect::new(r.x, r.y + r.h as i32 / 2, r.w, r.h / 2 - r.h / 8);
                ink.text_centered(frame, r_top, top, m.small, theme.foreground);
                ink.text_centered(frame, r_bot, bot, m.tiny, theme.foreground);
            } else {
                let color = if is_today { theme.foreground } else { theme.muted };
                ink.text_centered(frame, r, &label, m.small, color);
            }
            if can_makeup && !self.busy {
                hits.add(HitId(DAY_BASE + d), r).rounded(m.radius);
            }
        }
        let hint = format!("带「✓」为已签到，带「补」为近 {MAKEUP_WINDOW_DAYS} 天内可补签日");
        let hint = ink.fit(&hint, m.tiny, (width - 2 * m.margin) as f32);
        ink.text(frame, side, height as i32 - side - (m.tiny * 1.4) as i32, &hint, m.tiny, theme.muted);
    }

    #[allow(clippy::too_many_arguments)]
    fn render_ledger(&self, ink: &mut Ink, hits: &mut kn_ui::Hits, theme: kn_ui::Theme, m: widgets::Metrics, width: u32, height: u32, frame: &mut Bitmap, top: i32) {
        let list_bottom = height as i32 - m.pager_h() as i32;
        let area = Rect::new(0, top, width, (list_bottom - top).max(0) as u32);
        let log = if self.tab == 1 { &self.coin_log } else { &self.point_log };
        let data = match log {
            None | Some(Fetch::Loading) => {
                widgets::state_message(ink, frame, hits, &theme, &m, area, "加载中…", None);
                return;
            }
            Some(Fetch::Error(e)) => {
                let text = format!("加载失败\n{}", ink.fit(e, m.small, (width - 2 * m.margin) as f32));
                widgets::state_message(ink, frame, hits, &theme, &m, area, &text, Some(("重试", HIT_RETRY)));
                return;
            }
            Some(Fetch::Ready(p)) => p,
        };
        if data.items.is_empty() {
            widgets::state_message(ink, frame, hits, &theme, &m, area, "暂无记录", None);
            return;
        }
        let row_h = m.row_h();
        let unit = if self.tab == 1 { "金币" } else { "经验" };
        for (row, entry) in data.items.iter().enumerate() {
            let r = Rect::new(0, top + row as i32 * row_h as i32, width, row_h);
            if r.bottom() > list_bottom {
                break;
            }
            let amount = if entry.amount > 0 { format!("+{} {unit}", entry.amount) } else { format!("{} {unit}", entry.amount) };
            let sub = format!("{} · 余额 {}", entry.occurred_at, entry.balance);
            widgets::list_row(ink, frame, &theme, &m, r, &entry.source_label, &sub, &amount);
        }
        if data.total_pages > 1 {
            let pr = Rect::new(0, list_bottom, width, m.pager_h());
            widgets::pager(ink, frame, hits, &theme, &m, pr, (data.page - 1).max(0) as usize, data.total_pages.max(1) as usize, HIT_PREV_LOG, HIT_NEXT_LOG);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_date_round_trip_and_weekday() {
        for (y, m, d) in [(1970, 1, 1), (2024, 2, 29), (2026, 12, 5)] {
            let days = days_from_civil(y, m, d);
            assert_eq!(civil_from_days(days), (y, m, d));
        }
        // 1970-01-01 = Thursday (4); 2026-12-01 = Tuesday (2)
        assert_eq!((days_from_civil(1970, 1, 1) + 4).rem_euclid(7), 4);
        assert_eq!((days_from_civil(2026, 12, 1) + 4).rem_euclid(7), 2);
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2026, 2), 28);
        assert_eq!(shift_ym(2026, 1, -1), (2025, 12));
        assert_eq!(shift_ym(2026, 12, 1), (2027, 1));
    }
}
