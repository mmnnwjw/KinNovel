//! 社区论坛: 板块/排序浏览、帖子详情 (点赞/收藏/回复/删评) 与发帖。
//! 压栈页面, 有返回箭头, 没有标签栏。

use std::any::Any;

use kn_platform::{GestureKind, InputEvent};
use kn_render::{Bitmap, Point, Rect};
use kn_ui::keyboard::{EditorEvent, TextEditor};
use kn_ui::widgets::{self, ButtonStyle, Ink};
use kn_ui::{Cx, HitId, Page, PageId, RefreshHint, Transition};

use crate::api::{self, ForumBoard, ForumDetail, ForumFeedPage, ForumThreadItem};
use crate::KinNovel;

const HIT_BACK: HitId = HitId(1);
const HIT_PREV: HitId = HitId(2);
const HIT_NEXT: HitId = HitId(3);
const HIT_RETRY: HitId = HitId(4);
const HIT_BOARD_BTN: HitId = HitId(5);
const HIT_NEW_THREAD: HitId = HitId(6);
const HIT_BOARD_CLOSE: HitId = HitId(7);
const HIT_LOGIN: HitId = HitId(40);
const SEG_ORDER_BASE: u32 = 10;
const BOARD_PICK_BASE: u32 = 100;
const ROW_BASE: u32 = 1000;
const TOAST_TOKEN: u32 = 1;

const ORDERS: [(&str, &str); 4] = [("reply", "回复"), ("latest", "最新"), ("hot", "热门"), ("featured", "精华")];

enum Fetch<T> {
    Loading,
    Offline,
    Error(String),
    Ready(T),
}

struct FeedLoaded(String, &'static str, i64, Result<ForumFeedPage, String>);

pub struct ForumPage {
    boards: Vec<ForumBoard>,
    board_key: String,
    order: &'static str,
    page: i64,
    feed: Fetch<Vec<ForumThreadItem>>,
    total_pages: i64,
    picking_board: bool,
    reload_on_return: bool,
}

impl ForumPage {
    pub fn new() -> Self {
        ForumPage {
            boards: Vec::new(),
            board_key: "all".into(),
            order: "reply",
            page: 1,
            feed: Fetch::Loading,
            total_pages: 1,
            picking_board: false,
            reload_on_return: false,
        }
    }

    fn board_title(&self) -> &str {
        if self.board_key == "all" {
            return "全部板块";
        }
        self.boards.iter().find(|b| b.key == self.board_key).map_or("全部板块", |b| b.title.as_str())
    }

    fn load(&mut self, cx: &mut Cx<KinNovel>, page: i64, home: bool) {
        if cx.app.net().is_none() && !api::fake_mode() {
            self.feed = Fetch::Offline;
            return;
        }
        self.feed = Fetch::Loading;
        self.page = page;
        let net = cx.app.net();
        let board = self.board_key.clone();
        let order = self.order;
        let per = per_page(cx).max(4);
        cx.spawn_droppable(move || {
            let res = if home {
                api::load_community_home(net.as_ref(), &board, order, page, per)
            } else {
                api::load_community_feed(net.as_ref(), &board, order, page, per)
            };
            FeedLoaded(board, order, page, res)
        });
    }

    fn turn(&mut self, cx: &mut Cx<KinNovel>, delta: i64) {
        let next = (self.page + delta).clamp(1, self.total_pages.max(1));
        if next != self.page {
            self.load(cx, next, false);
            cx.request_redraw(RefreshHint::Ui);
        }
    }
}

fn list_top(cx: &Cx<KinNovel>) -> i32 {
    let m = cx.app.metrics;
    let gap = m.margin as i32 / 3;
    m.header_h() as i32 + gap * 3 + (m.touch as i32) * 2
}

fn per_page(cx: &Cx<KinNovel>) -> i64 {
    let m = cx.app.metrics;
    let bottom = cx.height as i32 - m.pager_h() as i32;
    ((bottom - list_top(cx)) / m.row_h() as i32).max(1) as i64
}

impl Page<KinNovel> for ForumPage {
    fn id(&self) -> PageId {
        PageId(370)
    }

    fn enter(&mut self, cx: &mut Cx<KinNovel>, returning: bool) {
        if !returning || std::mem::take(&mut self.reload_on_return) {
            self.load(cx, 1, self.boards.is_empty());
        }
    }

    fn on_message(&mut self, cx: &mut Cx<KinNovel>, msg: Box<dyn Any + Send>) {
        if let Ok(l) = msg.downcast::<FeedLoaded>() {
            if l.0 == self.board_key && l.1 == self.order && l.2 == self.page {
                match l.3 {
                    Ok(p) => {
                        if !p.boards.is_empty() {
                            self.boards = p.boards;
                        }
                        self.page = p.page;
                        self.total_pages = p.total_pages;
                        self.feed = Fetch::Ready(p.items);
                    }
                    Err(e) => self.feed = Fetch::Error(e),
                }
                cx.request_redraw(RefreshHint::Ui);
            }
        }
    }

    fn render(&mut self, cx: &mut Cx<KinNovel>, frame: &mut Bitmap) {
        let (theme, m) = (cx.theme, cx.app.metrics);
        let top = list_top(cx);
        let chain = cx.app.ui_fonts.clone();
        let mut ink = Ink { fonts: &*cx.fonts, glyphs: &mut *cx.glyphs, chain: &chain };
        let bar = widgets::header(&mut ink, frame, &theme, &m, "社区论坛", &super::status_text(), true, false);
        cx.hits.add(HIT_BACK, Rect::new(0, 0, bar.h, bar.h)).no_feedback();

        let side = m.margin as i32;
        let gap = side / 3;
        let row1_y = bar.bottom() + gap;
        let post_w = if cx.app.signed_in() && !self.boards.is_empty() { (m.touch as f32 * 2.1) as u32 } else { 0 };
        let board_w = cx.width - 2 * m.margin - if post_w > 0 { post_w + gap as u32 } else { 0 };
        let board_rect = Rect::new(side, row1_y, board_w, m.touch);
        widgets::button(&mut ink, frame, &theme, &m, board_rect, &format!("板块: {} ▾", self.board_title()), ButtonStyle::Secondary);
        cx.hits.add(HIT_BOARD_BTN, board_rect).rounded(m.radius);
        if post_w > 0 {
            let post_rect = Rect::new(board_rect.right() + gap, row1_y, post_w, m.touch);
            widgets::button(&mut ink, frame, &theme, &m, post_rect, "发帖", ButtonStyle::Primary);
            cx.hits.add(HIT_NEW_THREAD, post_rect).rounded(m.radius);
        }

        let seg_rect = Rect::new(side, board_rect.bottom() + gap, cx.width - 2 * m.margin, m.touch);
        let labels: Vec<&str> = ORDERS.iter().map(|(_, l)| *l).collect();
        let active = ORDERS.iter().position(|(o, _)| *o == self.order).unwrap_or(0);
        widgets::segmented(&mut ink, frame, cx.hits, &theme, &m, seg_rect, &labels, active, SEG_ORDER_BASE);

        let list_bottom = cx.height as i32 - m.pager_h() as i32;
        let area = Rect::new(0, top, cx.width, (list_bottom - top).max(0) as u32);
        match &self.feed {
            Fetch::Loading => widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, area, "加载中…", None),
            Fetch::Offline => widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, area, "离线，无法加载", Some(("重试", HIT_RETRY))),
            Fetch::Error(e) => {
                let text = format!("加载失败\n{}", ink.fit(e, m.small, (cx.width - 2 * m.margin) as f32));
                widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, area, &text, Some(("重试", HIT_RETRY)));
            }
            Fetch::Ready(items) if items.is_empty() => {
                widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, area, "暂无帖子", None);
            }
            Fetch::Ready(items) => {
                let row_h = m.row_h();
                for (row, item) in items.iter().enumerate() {
                    let r = Rect::new(0, top + row as i32 * row_h as i32, cx.width, row_h);
                    if r.bottom() > list_bottom {
                        break;
                    }
                    let prefix = match (item.pinned, item.featured) {
                        (true, true) => "[顶·精] ",
                        (true, false) => "[置顶] ",
                        (false, true) => "[精华] ",
                        (false, false) => "",
                    };
                    let title = format!("{prefix}{}", item.title);
                    let sub = format!("{} · {}", item.board_name, item.author_name);
                    let meta = format!("赞{} · 评{} · {}", item.likes, item.replies, item.published_at);
                    widgets::list_row(&mut ink, frame, &theme, &m, r, &title, &sub, &meta);
                    cx.hits.add(HitId(ROW_BASE + row as u32), r);
                }
                if self.total_pages > 1 {
                    let pr = Rect::new(0, list_bottom, cx.width, m.pager_h());
                    widgets::pager(&mut ink, frame, cx.hits, &theme, &m, pr, (self.page - 1).max(0) as usize, self.total_pages.max(1) as usize, HIT_PREV, HIT_NEXT);
                }
            }
        }

        if self.picking_board {
            let mut btns: Vec<(String, HitId, ButtonStyle)> = vec![(
                "全部板块".into(),
                HitId(BOARD_PICK_BASE),
                if self.board_key == "all" { ButtonStyle::Primary } else { ButtonStyle::Secondary },
            )];
            for (i, b) in self.boards.iter().take(10).enumerate() {
                let style = if self.board_key == b.key { ButtonStyle::Primary } else { ButtonStyle::Secondary };
                btns.push((b.title.clone(), HitId(BOARD_PICK_BASE + 1 + i as u32), style));
            }
            btns.push(("取消".into(), HIT_BOARD_CLOSE, ButtonStyle::Secondary));
            let refs: Vec<(&str, HitId, ButtonStyle)> = btns.iter().map(|(s, h, st)| (s.as_str(), *h, *st)).collect();
            widgets::dialog(&mut ink, frame, cx.hits, &theme, &m, "选择板块", &[], &refs);
        }
    }

    fn on_input(&mut self, cx: &mut Cx<KinNovel>, event: &InputEvent) -> Transition<KinNovel> {
        let InputEvent::Gesture(g) = event else { return Transition::None };
        if self.picking_board {
            if g.kind == GestureKind::Tap {
                let Some(hit) = cx.hits.at(Point { x: g.start.0, y: g.start.1 }) else { return Transition::None };
                match hit {
                    HIT_BOARD_CLOSE => {
                        self.picking_board = false;
                        cx.request_ui_redraw(RefreshHint::Clean);
                    }
                    HitId(id) if id == BOARD_PICK_BASE => {
                        self.picking_board = false;
                        if self.board_key != "all" {
                            self.board_key = "all".into();
                            self.load(cx, 1, false);
                        }
                        cx.request_ui_redraw(RefreshHint::Clean);
                    }
                    HitId(id) if (BOARD_PICK_BASE + 1..BOARD_PICK_BASE + 16).contains(&id) => {
                        let idx = (id - BOARD_PICK_BASE - 1) as usize;
                        self.picking_board = false;
                        if let Some(b) = self.boards.get(idx).cloned() {
                            if self.board_key != b.key {
                                self.board_key = b.key;
                                self.load(cx, 1, false);
                            }
                        }
                        cx.request_ui_redraw(RefreshHint::Clean);
                    }
                    _ => {}
                }
            }
            return Transition::None;
        }
        match g.kind {
            GestureKind::SwipeUp | GestureKind::SwipeLeft => {
                self.turn(cx, 1);
                return Transition::None;
            }
            GestureKind::SwipeDown | GestureKind::SwipeRight => {
                self.turn(cx, -1);
                return Transition::None;
            }
            GestureKind::Tap => {}
            _ => return Transition::None,
        }
        let Some(hit) = cx.hits.at(Point { x: g.start.0, y: g.start.1 }) else { return Transition::None };
        match hit {
            HIT_BACK => Transition::Back,
            HIT_BOARD_BTN => {
                self.picking_board = true;
                cx.request_redraw(RefreshHint::Ui);
                Transition::None
            }
            HIT_NEW_THREAD => {
                self.reload_on_return = true;
                Transition::Push(Box::new(ForumEditorPage::new_thread(self.boards.clone(), &self.board_key)))
            }
            HIT_RETRY => {
                self.load(cx, self.page, self.boards.is_empty());
                cx.request_redraw(RefreshHint::Ui);
                Transition::None
            }
            HIT_PREV => {
                self.turn(cx, -1);
                Transition::None
            }
            HIT_NEXT => {
                self.turn(cx, 1);
                Transition::None
            }
            HitId(id) if (SEG_ORDER_BASE..SEG_ORDER_BASE + ORDERS.len() as u32).contains(&id) => {
                let (order, _) = ORDERS[(id - SEG_ORDER_BASE) as usize];
                if order != self.order {
                    self.order = order;
                    self.load(cx, 1, false);
                    cx.request_redraw(RefreshHint::Ui);
                }
                Transition::None
            }
            HitId(id) if id >= ROW_BASE => {
                let idx = (id - ROW_BASE) as usize;
                match &self.feed {
                    Fetch::Ready(items) => match items.get(idx) {
                        Some(t) => Transition::Push(Box::new(ForumThreadPage::new(t.id, None))),
                        None => Transition::None,
                    },
                    _ => Transition::None,
                }
            }
            _ => Transition::None,
        }
    }
}

// ---------------------------------------------------------------------------
// 帖子详情 + 回复列表
// ---------------------------------------------------------------------------

const DET_SEG_BASE: u32 = 20;
const DET_LIKE: HitId = HitId(30);
const DET_FAV: HitId = HitId(31);
const DET_REPLY: HitId = HitId(32);
const DET_REPLY_ACT_REPLY: HitId = HitId(33);
const DET_REPLY_ACT_DEL: HitId = HitId(34);
const DET_REPLY_ACT_CLOSE: HitId = HitId(35);
const REPLY_BASE: u32 = 1000;

struct ThreadLoaded(i64, Result<ForumDetail, String>);
struct LikeToggled(Result<(bool, i64), String>);
struct FavToggled(Result<(bool, i64), String>);
struct ReplyDeleted(Result<(), String>);
struct ForumSubmitted(Result<i64, String>);

#[derive(Clone)]
struct ReplyMeta {
    id: i64,
    author_name: String,
    excerpt: String,
    can_delete: bool,
}

struct BodyLine {
    text: String,
    bold: bool,
    meta_idx: Option<usize>,
}

pub struct ForumThreadPage {
    thread_id: i64,
    focus_reply_id: Option<i64>,
    detail: Fetch<ForumDetail>,
    tab: usize,
    reply_page: i64,
    body_lines: Vec<BodyLine>,
    body_layout: Option<u32>,
    body_page: usize,
    reply_lines: Vec<BodyLine>,
    reply_metas: Vec<ReplyMeta>,
    reply_layout: Option<(u32, i64)>,
    reply_local_page: usize,
    pending_reply: Option<ReplyMeta>,
    busy: bool,
    reload_on_return: bool,
    toast: Option<String>,
}

impl ForumThreadPage {
    pub fn new(thread_id: i64, focus_reply_id: Option<i64>) -> Self {
        ForumThreadPage {
            thread_id,
            focus_reply_id,
            detail: Fetch::Loading,
            tab: if focus_reply_id.is_some() { 1 } else { 0 },
            reply_page: 1,
            body_lines: Vec::new(),
            body_layout: None,
            body_page: 0,
            reply_lines: Vec::new(),
            reply_metas: Vec::new(),
            reply_layout: None,
            reply_local_page: 0,
            pending_reply: None,
            busy: false,
            reload_on_return: false,
            toast: None,
        }
    }

    fn show_toast(&mut self, cx: &mut Cx<KinNovel>, text: impl Into<String>) {
        self.toast = Some(text.into());
        cx.after(std::time::Duration::from_secs(2), TOAST_TOKEN);
        cx.request_redraw(RefreshHint::Ui);
    }

    fn load(&mut self, cx: &mut Cx<KinNovel>, reply_page: i64) {
        if cx.app.net().is_none() && !api::fake_mode() {
            self.detail = Fetch::Offline;
            return;
        }
        self.detail = Fetch::Loading;
        self.reply_page = reply_page;
        self.reply_layout = None;
        self.reply_local_page = 0;
        let net = cx.app.net();
        let tid = self.thread_id;
        let focus = self.focus_reply_id;
        cx.spawn_droppable(move || ThreadLoaded(reply_page, api::load_community_thread(net.as_ref(), tid, reply_page, 10, focus)));
    }
}

impl Page<KinNovel> for ForumThreadPage {
    fn id(&self) -> PageId {
        PageId(371)
    }

    fn enter(&mut self, cx: &mut Cx<KinNovel>, returning: bool) {
        if !returning || std::mem::take(&mut self.reload_on_return) {
            self.load(cx, self.reply_page.max(1));
        }
    }

    fn on_message(&mut self, cx: &mut Cx<KinNovel>, msg: Box<dyn Any + Send>) {
        let msg = match msg.downcast::<ThreadLoaded>() {
            Ok(l) => {
                if l.0 == self.reply_page {
                    self.body_layout = None;
                    self.reply_layout = None;
                    self.detail = match l.1 {
                        Ok(d) => Fetch::Ready(d),
                        Err(e) => Fetch::Error(e),
                    };
                    cx.request_redraw(RefreshHint::Ui);
                }
                return;
            }
            Err(other) => other,
        };
        let msg = match msg.downcast::<LikeToggled>() {
            Ok(r) => {
                self.busy = false;
                match r.0 {
                    Ok((liked, likes)) => {
                        if let Fetch::Ready(d) = &mut self.detail {
                            d.liked = liked;
                            d.likes = likes;
                        }
                    }
                    Err(e) => self.show_toast(cx, format!("操作失败: {e}")),
                }
                cx.request_redraw(RefreshHint::Ui);
                return;
            }
            Err(other) => other,
        };
        let msg = match msg.downcast::<FavToggled>() {
            Ok(r) => {
                self.busy = false;
                match r.0 {
                    Ok((fav, favs)) => {
                        if let Fetch::Ready(d) = &mut self.detail {
                            d.favorited = fav;
                            d.favorites = favs;
                        }
                    }
                    Err(e) => self.show_toast(cx, format!("操作失败: {e}")),
                }
                cx.request_redraw(RefreshHint::Ui);
                return;
            }
            Err(other) => other,
        };
        if let Ok(r) = msg.downcast::<ReplyDeleted>() {
            self.busy = false;
            match r.0 {
                Ok(()) => {
                    self.show_toast(cx, "已删除回复");
                    self.load(cx, self.reply_page);
                }
                Err(e) => self.show_toast(cx, format!("删除失败: {e}")),
            }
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
        let bar = widgets::header(&mut ink, frame, &theme, &m, "帖子详情", &super::status_text(), true, false);
        cx.hits.add(HIT_BACK, Rect::new(0, 0, bar.h, bar.h)).no_feedback();
        let area = Rect::new(0, bar.bottom(), cx.width, cx.height - bar.h);

        let d = match &self.detail {
            Fetch::Loading => {
                widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, area, "加载中…", None);
                return;
            }
            Fetch::Offline => {
                widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, area, "离线，无法加载", Some(("重试", HIT_RETRY)));
                return;
            }
            Fetch::Error(e) => {
                let text = format!("加载失败\n{}", ink.fit(e, m.small, (cx.width - 2 * m.margin) as f32));
                widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, area, &text, Some(("重试", HIT_RETRY)));
                return;
            }
            Fetch::Ready(d) => d.clone(),
        };

        let side = m.margin as i32;
        let gap = side / 3;
        let seg_rect = Rect::new(side, bar.bottom() + gap, cx.width - 2 * m.margin, m.touch);
        let reply_tab = format!("回复 ({})", d.replies_count);
        widgets::segmented(&mut ink, frame, cx.hits, &theme, &m, seg_rect, &["正文", &reply_tab], self.tab, DET_SEG_BASE);

        let top = seg_rect.bottom() + gap;
        let action_y = cx.height as i32 - m.touch as i32 - gap;
        let list_bottom = action_y - m.pager_h() as i32 - gap / 2;
        let text_w = (cx.width - 2 * m.margin) as f32;

        if self.tab == 0 {
            if self.body_layout != Some(cx.width) {
                self.body_lines.clear();
                for t in super::announce::wrap_all(&d.title, &ink, m.body, text_w) {
                    self.body_lines.push(BodyLine { text: t, bold: true, meta_idx: None });
                }
                let meta = format!("{} · {} · {} · 浏览 {}", d.board_name, d.author_name, d.published_at, d.views);
                for t in super::announce::wrap_all(&meta, &ink, m.tiny, text_w) {
                    self.body_lines.push(BodyLine { text: t, bold: false, meta_idx: None });
                }
                self.body_lines.push(BodyLine { text: String::new(), bold: false, meta_idx: None });
                for para in &d.paragraphs {
                    for t in super::announce::wrap_all(para, &ink, m.small, text_w) {
                        self.body_lines.push(BodyLine { text: t, bold: false, meta_idx: None });
                    }
                    self.body_lines.push(BodyLine { text: String::new(), bold: false, meta_idx: None });
                }
                self.body_layout = Some(cx.width);
            }
            let line_h = (m.small * 1.45) as i32;
            let per = ((list_bottom - top) / line_h).max(1) as usize;
            let pages = self.body_lines.len().div_ceil(per).max(1);
            self.body_page = self.body_page.min(pages - 1);
            for (row, line) in self.body_lines.iter().skip(self.body_page * per).take(per).enumerate() {
                let (size, color) = if line.bold { (m.body, theme.foreground) } else { (m.small, theme.foreground) };
                ink.text(frame, side, top + row as i32 * line_h, &line.text, size, color);
            }
            if pages > 1 {
                let pr = Rect::new(0, list_bottom, cx.width, m.pager_h());
                widgets::pager(&mut ink, frame, cx.hits, &theme, &m, pr, self.body_page, pages, HIT_PREV, HIT_NEXT);
            }
        } else if d.replies.is_empty() {
            let empty_area = Rect::new(0, top, cx.width, (list_bottom - top).max(0) as u32);
            widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, empty_area, "暂无回复", None);
        } else {
            let line_h = (m.small * 1.4).ceil() as i32;
            let per = ((list_bottom - top) / line_h).max(1) as usize;
            if self.reply_layout != Some((cx.width, d.reply_page)) {
                self.reply_lines.clear();
                self.reply_metas.clear();
                for r in &d.replies {
                    let meta_idx = self.reply_metas.len();
                    self.reply_metas.push(ReplyMeta {
                        id: r.id,
                        author_name: r.author_name.clone(),
                        excerpt: r.content.chars().take(40).collect(),
                        can_delete: r.can_delete,
                    });
                    let head = if r.reply_to_name.is_empty() {
                        format!("{} · {}", r.author_name, r.published_at)
                    } else {
                        format!("{} 回复 {} · {}", r.author_name, r.reply_to_name, r.published_at)
                    };
                    for t in super::announce::wrap_all(&head, &ink, m.small, text_w) {
                        self.reply_lines.push(BodyLine { text: t, bold: true, meta_idx: Some(meta_idx) });
                    }
                    for t in super::announce::wrap_all(&r.content, &ink, m.tiny, text_w) {
                        self.reply_lines.push(BodyLine { text: t, bold: false, meta_idx: Some(meta_idx) });
                    }
                    self.reply_lines.push(BodyLine { text: String::new(), bold: false, meta_idx: None });
                }
                self.reply_layout = Some((cx.width, d.reply_page));
            }
            let local_total = self.reply_lines.len().div_ceil(per).max(1);
            self.reply_local_page = self.reply_local_page.min(local_total - 1);
            for (row, line) in self.reply_lines.iter().skip(self.reply_local_page * per).take(per).enumerate() {
                let (size, color) = if line.bold { (m.small, theme.foreground) } else { (m.tiny, theme.muted) };
                let y = top + row as i32 * line_h;
                ink.text(frame, side, y, &line.text, size, color);
                if let Some(idx) = line.meta_idx {
                    cx.hits.add(HitId(REPLY_BASE + idx as u32), Rect::new(0, y, cx.width, line_h as u32)).no_feedback();
                }
            }
            if d.reply_total_pages > 1 || local_total > 1 {
                let label = format!("{} / {} · {}屏", d.reply_page, d.reply_total_pages, self.reply_local_page + 1);
                let pr = Rect::new(0, list_bottom, cx.width, m.pager_h());
                widgets::pager_with_label(
                    &mut ink,
                    frame,
                    cx.hits,
                    &theme,
                    &m,
                    pr,
                    &label,
                    self.reply_local_page > 0 || d.reply_page > 1,
                    self.reply_local_page + 1 < local_total || d.reply_page < d.reply_total_pages,
                    HIT_PREV,
                    HIT_NEXT,
                );
            }
        }

        // 底部互动栏: 赞 / 收藏 / 回复
        let col_w = ((cx.width as i32 - 2 * side - 2 * gap) / 3) as u32;
        let signed = cx.app.signed_in() && !self.busy;
        let like_rect = Rect::new(side, action_y, col_w, m.touch);
        let like_label = if d.liked { format!("已赞 {}", d.likes) } else { format!("赞 {}", d.likes) };
        widgets::button(&mut ink, frame, &theme, &m, like_rect, &like_label, if signed { ButtonStyle::Secondary } else { ButtonStyle::Disabled });
        cx.hits.add(DET_LIKE, like_rect).rounded(m.radius).enabled(signed);

        let fav_rect = Rect::new(like_rect.right() + gap, action_y, col_w, m.touch);
        let fav_label = if d.favorited { format!("已藏 {}", d.favorites) } else { format!("收藏 {}", d.favorites) };
        widgets::button(&mut ink, frame, &theme, &m, fav_rect, &fav_label, if signed { ButtonStyle::Secondary } else { ButtonStyle::Disabled });
        cx.hits.add(DET_FAV, fav_rect).rounded(m.radius).enabled(signed);

        let reply_rect = Rect::new(fav_rect.right() + gap, action_y, col_w, m.touch);
        let can_reply = signed && !d.locked;
        let reply_label = if d.locked { "已锁定" } else { "回帖" };
        widgets::button(&mut ink, frame, &theme, &m, reply_rect, reply_label, if can_reply { ButtonStyle::Primary } else { ButtonStyle::Disabled });
        cx.hits.add(DET_REPLY, reply_rect).rounded(m.radius).enabled(can_reply);

        if let Some(meta) = &self.pending_reply {
            let mut btns = vec![("取消", DET_REPLY_ACT_CLOSE, ButtonStyle::Secondary)];
            if meta.can_delete {
                btns.push(("删除", DET_REPLY_ACT_DEL, ButtonStyle::Secondary));
            }
            if !d.locked && cx.app.signed_in() {
                btns.push(("回复", DET_REPLY_ACT_REPLY, ButtonStyle::Primary));
            }
            widgets::dialog(&mut ink, frame, cx.hits, &theme, &m, &format!("{} 的回复", meta.author_name), &[&meta.excerpt], &btns);
        }

        if let Some(text) = &self.toast {
            widgets::toast(&mut ink, frame, &theme, &m, text, action_y - gap);
        }
    }

    fn on_input(&mut self, cx: &mut Cx<KinNovel>, event: &InputEvent) -> Transition<KinNovel> {
        let InputEvent::Gesture(g) = event else { return Transition::None };
        if let Some(meta) = self.pending_reply.clone() {
            if g.kind == GestureKind::Tap {
                match cx.hits.at(Point { x: g.start.0, y: g.start.1 }) {
                    Some(DET_REPLY_ACT_REPLY) => {
                        self.pending_reply = None;
                        self.reload_on_return = true;
                        return Transition::Push(Box::new(ForumEditorPage::reply(self.thread_id, Some(meta.id), meta.author_name)));
                    }
                    Some(DET_REPLY_ACT_DEL) if !self.busy => {
                        self.pending_reply = None;
                        self.busy = true;
                        let net = cx.app.net();
                        cx.spawn(move || ReplyDeleted(api::delete_community_reply(net.as_ref(), meta.id)));
                        cx.request_ui_redraw(RefreshHint::Clean);
                    }
                    Some(DET_REPLY_ACT_CLOSE) => {
                        self.pending_reply = None;
                        cx.request_ui_redraw(RefreshHint::Clean);
                    }
                    _ => {}
                }
            }
            return Transition::None;
        }
        match g.kind {
            GestureKind::SwipeUp | GestureKind::SwipeLeft => {
                self.turn(cx, 1);
                return Transition::None;
            }
            GestureKind::SwipeDown | GestureKind::SwipeRight => {
                self.turn(cx, -1);
                return Transition::None;
            }
            GestureKind::Tap => {}
            _ => return Transition::None,
        }
        let Some(hit) = cx.hits.at(Point { x: g.start.0, y: g.start.1 }) else { return Transition::None };
        match hit {
            HIT_BACK => Transition::Back,
            HIT_RETRY => {
                self.load(cx, self.reply_page);
                cx.request_redraw(RefreshHint::Ui);
                Transition::None
            }
            HIT_LOGIN => Transition::Push(Box::new(super::login::LoginPage::new())),
            HitId(id) if (DET_SEG_BASE..DET_SEG_BASE + 2).contains(&id) => {
                let tab = (id - DET_SEG_BASE) as usize;
                if tab != self.tab {
                    self.tab = tab;
                    cx.request_redraw(RefreshHint::Ui);
                }
                Transition::None
            }
            HIT_PREV => {
                self.turn(cx, -1);
                Transition::None
            }
            HIT_NEXT => {
                self.turn(cx, 1);
                Transition::None
            }
            DET_LIKE if !self.busy => {
                self.busy = true;
                let (net, tid) = (cx.app.net(), self.thread_id);
                cx.spawn(move || LikeToggled(api::toggle_community_like(net.as_ref(), tid)));
                cx.request_redraw(RefreshHint::Ui);
                Transition::None
            }
            DET_FAV if !self.busy => {
                self.busy = true;
                let (net, tid) = (cx.app.net(), self.thread_id);
                cx.spawn(move || FavToggled(api::toggle_community_favorite(net.as_ref(), tid)));
                cx.request_redraw(RefreshHint::Ui);
                Transition::None
            }
            DET_REPLY => {
                self.reload_on_return = true;
                Transition::Push(Box::new(ForumEditorPage::reply(self.thread_id, None, String::new())))
            }
            HitId(id) if id >= REPLY_BASE => {
                if let Some(meta) = self.reply_metas.get((id - REPLY_BASE) as usize).cloned() {
                    self.pending_reply = Some(meta);
                    cx.request_redraw(RefreshHint::Ui);
                }
                Transition::None
            }
            _ => Transition::None,
        }
    }
}

impl ForumThreadPage {
    fn turn(&mut self, cx: &mut Cx<KinNovel>, delta: i64) {
        let m = cx.app.metrics;
        let side = m.margin as i32;
        let gap = side / 3;
        let top = m.header_h() as i32 + gap * 2 + m.touch as i32;
        let action_y = cx.height as i32 - m.touch as i32 - gap;
        let list_bottom = action_y - m.pager_h() as i32 - gap / 2;
        if self.tab == 0 {
            let line_h = (m.small * 1.45) as i32;
            let per = ((list_bottom - top) / line_h).max(1) as usize;
            let pages = self.body_lines.len().div_ceil(per).max(1) as i64;
            let next = (self.body_page as i64 + delta).clamp(0, pages - 1) as usize;
            if next != self.body_page {
                self.body_page = next;
                cx.request_redraw(RefreshHint::Ui);
            }
            return;
        }
        let Fetch::Ready(d) = &self.detail else { return };
        let line_h = (m.small * 1.4).ceil() as i32;
        let per = ((list_bottom - top) / line_h).max(1) as usize;
        let local_total = self.reply_lines.len().div_ceil(per).max(1);
        if delta > 0 && self.reply_local_page + 1 < local_total {
            self.reply_local_page += 1;
            cx.request_redraw(RefreshHint::Ui);
        } else if delta < 0 && self.reply_local_page > 0 {
            self.reply_local_page -= 1;
            cx.request_redraw(RefreshHint::Ui);
        } else if delta > 0 && d.reply_page < d.reply_total_pages {
            self.load(cx, d.reply_page + 1);
            cx.request_redraw(RefreshHint::Ui);
        } else if delta < 0 && d.reply_page > 1 {
            self.load(cx, d.reply_page - 1);
            cx.request_redraw(RefreshHint::Ui);
        }
    }
}

// ---------------------------------------------------------------------------
// 论坛编辑页 (回复帖子 / 新建帖子两步输入)
// ---------------------------------------------------------------------------

const ED_HIT_BOARD_CYCLE: HitId = HitId(2);
const EDITOR_BASE: u32 = 5000;

enum EditorMode {
    Reply { thread_id: i64, reply_to_id: Option<i64>, to_name: String },
    ThreadTitle { boards: Vec<ForumBoard>, board_idx: usize },
    ThreadBody { boards: Vec<ForumBoard>, board_idx: usize, title: String },
}

pub struct ForumEditorPage {
    mode: EditorMode,
    editor: TextEditor,
    saving: bool,
    error: Option<String>,
    done: bool,
}

impl ForumEditorPage {
    fn reply(thread_id: i64, reply_to_id: Option<i64>, to_name: String) -> Self {
        ForumEditorPage {
            mode: EditorMode::Reply { thread_id, reply_to_id, to_name },
            editor: TextEditor::new(EDITOR_BASE, ""),
            saving: false,
            error: None,
            done: false,
        }
    }

    fn new_thread(boards: Vec<ForumBoard>, initial_board: &str) -> Self {
        let board_idx = boards.iter().position(|b| b.key == initial_board).unwrap_or(0);
        ForumEditorPage {
            mode: EditorMode::ThreadTitle { boards, board_idx },
            editor: TextEditor::new(EDITOR_BASE, ""),
            saving: false,
            error: None,
            done: false,
        }
    }

    fn submit(&mut self, cx: &mut Cx<KinNovel>) {
        self.editor.finish();
        let text = self.editor.text().trim().to_string();
        if text.is_empty() {
            self.error = Some("请输入内容".into());
            cx.request_redraw(RefreshHint::Ui);
            return;
        }
        match &self.mode {
            EditorMode::ThreadTitle { boards, board_idx } => {
                self.mode = EditorMode::ThreadBody { boards: boards.clone(), board_idx: *board_idx, title: text };
                self.editor = TextEditor::new(EDITOR_BASE, "");
                self.error = None;
                cx.request_redraw(RefreshHint::Ui);
            }
            EditorMode::Reply { thread_id, reply_to_id, .. } => {
                self.saving = true;
                self.error = None;
                let (net, tid, rid) = (cx.app.net(), *thread_id, *reply_to_id);
                cx.spawn(move || ForumSubmitted(api::create_community_reply(net.as_ref(), tid, &text, rid).map(|_| tid)));
                cx.request_redraw(RefreshHint::Ui);
            }
            EditorMode::ThreadBody { boards, board_idx, title } => {
                let board_key = boards.get(*board_idx).map(|b| b.key.clone()).unwrap_or_else(|| "chat".into());
                let title = title.clone();
                self.saving = true;
                self.error = None;
                let net = cx.app.net();
                cx.spawn(move || ForumSubmitted(api::create_community_thread(net.as_ref(), &board_key, &title, &text)));
                cx.request_redraw(RefreshHint::Ui);
            }
        }
    }
}

impl Page<KinNovel> for ForumEditorPage {
    fn id(&self) -> PageId {
        PageId(372)
    }

    fn take_transition(&mut self) -> Transition<KinNovel> {
        if std::mem::take(&mut self.done) { Transition::Back } else { Transition::None }
    }

    fn on_message(&mut self, cx: &mut Cx<KinNovel>, msg: Box<dyn Any + Send>) {
        if let Ok(done) = msg.downcast::<ForumSubmitted>() {
            self.saving = false;
            match done.0 {
                Ok(_) => self.done = true,
                Err(e) => {
                    self.error = Some(format!("发布失败: {e}"));
                    cx.request_redraw(RefreshHint::Ui);
                }
            }
        }
    }

    fn render(&mut self, cx: &mut Cx<KinNovel>, frame: &mut Bitmap) {
        let (theme, m) = (cx.theme, cx.app.metrics);
        let chain = cx.app.ui_fonts.clone();
        let mut ink = Ink { fonts: &*cx.fonts, glyphs: &mut *cx.glyphs, chain: &chain };
        let title = match &self.mode {
            EditorMode::Reply { to_name, .. } if !to_name.is_empty() => format!("回复 {to_name}"),
            EditorMode::Reply { .. } => "回复帖子".to_string(),
            EditorMode::ThreadTitle { .. } => "发帖 (1/2) · 标题".to_string(),
            EditorMode::ThreadBody { .. } => "发帖 (2/2) · 正文".to_string(),
        };
        let bar = widgets::header(&mut ink, frame, &theme, &m, &title, &super::status_text(), true, false);
        cx.hits.add(HIT_BACK, Rect::new(0, 0, bar.h, bar.h)).no_feedback();
        let side = m.margin as i32;
        let mut y = bar.bottom() + side / 2;

        if let EditorMode::ThreadTitle { boards, board_idx } = &self.mode {
            if let Some(b) = boards.get(*board_idx) {
                let rect = Rect::new(side, y, cx.width - 2 * m.margin, m.touch);
                widgets::button(&mut ink, frame, &theme, &m, rect, &format!("板块: {}（点此切换）", b.title), ButtonStyle::Secondary);
                cx.hits.add(ED_HIT_BOARD_CYCLE, rect).rounded(m.radius);
                y = rect.bottom() + side / 2;
            }
        } else if let EditorMode::ThreadBody { title, .. } = &self.mode {
            let t = ink.fit(&format!("标题: {title}"), m.body, (cx.width - 2 * m.margin) as f32);
            ink.text(frame, side, y, &t, m.body, theme.foreground);
            y += (m.body * 1.6) as i32;
        }
        let status = if self.saving { Some("正在提交…".to_string()) } else { self.error.clone() };
        if let Some(text) = status {
            let text = ink.fit(&text, m.body, (cx.width - 2 * m.margin) as f32);
            ink.text(frame, side, y, &text, m.body, theme.foreground);
        }
        let (ph, submit) = match &self.mode {
            EditorMode::ThreadTitle { .. } => ("输入帖子标题", "下一步"),
            EditorMode::ThreadBody { .. } => ("输入帖子正文", "发布"),
            EditorMode::Reply { .. } => ("输入回复内容", "发送"),
        };
        let kb_h = TextEditor::height(&m);
        let kb = Rect::new(0, cx.height as i32 - kb_h as i32, cx.width, kb_h);
        self.editor.render(&mut ink, frame, cx.hits, &theme, &m, kb, ph, submit);
        super::tips::show(cx, frame, &super::tips::KEYBOARD, true);
    }

    fn on_input(&mut self, cx: &mut Cx<KinNovel>, event: &InputEvent) -> Transition<KinNovel> {
        if super::tips::input(cx, event, &super::tips::KEYBOARD) {
            return Transition::None;
        }
        let InputEvent::Gesture(g) = event else { return Transition::None };
        if g.kind == GestureKind::Down || self.saving {
            return Transition::None;
        }
        let hit = cx.hits.at(Point { x: g.start.0, y: g.start.1 });
        if let Some(hit) = hit.filter(|h| self.editor.owns(*h)) {
            match self.editor.on_gesture(hit, g.kind) {
                EditorEvent::None => {}
                EditorEvent::Edited => cx.request_redraw(RefreshHint::Ui),
                EditorEvent::Submit => self.submit(cx),
            }
            return Transition::None;
        }
        if g.kind == GestureKind::Tap {
            if hit == Some(HIT_BACK) {
                if let EditorMode::ThreadBody { boards, board_idx, title } = &self.mode {
                    let t = title.clone();
                    self.mode = EditorMode::ThreadTitle { boards: boards.clone(), board_idx: *board_idx };
                    self.editor = TextEditor::new(EDITOR_BASE, &t);
                    cx.request_redraw(RefreshHint::Ui);
                    return Transition::None;
                }
                return Transition::Back;
            }
            if hit == Some(ED_HIT_BOARD_CYCLE) {
                if let EditorMode::ThreadTitle { boards, board_idx } = &mut self.mode {
                    if !boards.is_empty() {
                        *board_idx = (*board_idx + 1) % boards.len();
                        cx.request_redraw(RefreshHint::Ui);
                    }
                }
            }
        }
        Transition::None
    }
}
