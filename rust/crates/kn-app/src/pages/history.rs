//! 历史: 阅读历史 (云端, 对照 Python `history.py` 与网页版 `History.vue`)。
//!
//! 顶部分段切换小说 / 漫画。只取当前页的书籍元数据, 翻页时按需补。漫画历史是分卷 id,
//! 服务器按系列聚合返回 (与网页版一致), 同一系列跨页重复出现时只保留第一次。

use std::any::Any;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use kn_platform::{GestureKind, InputEvent};
use kn_render::{Bitmap, Point, Rect};
use kn_ui::widgets::{self, ButtonStyle, Ink};
use kn_ui::{Cx, HitId, Page, PageId, RefreshHint, Transition};

use super::book::BookDetailPage;
use super::Tab;
use crate::api::{self, BookItem, HistoryIds};
use crate::covers::CoverCache;
use crate::KinNovel;

const HIT_PREV: HitId = HitId(2);
const HIT_NEXT: HitId = HitId(3);
const HIT_RETRY: HitId = HitId(4);
const HIT_LOGIN: HitId = HitId(40);
const HIT_CLEAR: HitId = HitId(5);
const HIT_CLEAR_CONFIRM: HitId = HitId(6);
const HIT_CLEAR_CANCEL: HitId = HitId(7);
const SEG_KIND_BASE: u32 = 10;
const ROW_BASE: u32 = 1000;
const TOAST_TOKEN: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Kind {
    Novel,
    Comic,
}

const KINDS: [(Kind, &str); 2] = [(Kind::Novel, "小说"), (Kind::Comic, "漫画")];

enum Status {
    Loading,
    /// 离线且不是 fixture 模式
    Offline,
    /// 在线但未登录
    NeedLogin,
    Error(String),
    Ready,
}

enum PageState {
    Loading(u64),
    Error(String),
    Ready(Vec<BookItem>),
}

struct IdsLoaded(u64, Result<HistoryIds, String>);
struct Cleared(Result<(), String>);
struct BooksLoaded {
    kind: Kind,
    page: usize,
    request: u64,
    result: Result<Vec<BookItem>, String>,
}

pub struct HistoryPage {
    status: Status,
    kind: Kind,
    ids: HistoryIds,
    pages: HashMap<(Kind, usize), PageState>,
    request: u64,
    page: usize,
    covers: CoverCache,
    confirm_clear: bool,
    clearing: bool,
    toast: Option<String>,
}

impl Default for HistoryPage {
    fn default() -> Self {
        HistoryPage {
            status: Status::Loading,
            kind: Kind::Novel,
            ids: HistoryIds::default(),
            pages: HashMap::new(),
            request: 0,
            page: 0,
            covers: CoverCache::default(),
            confirm_clear: false,
            clearing: false,
            toast: None,
        }
    }
}

/// 分段控件与右侧「清空历史」所在的一行 (表头下方)。
fn seg_rect(cx: &Cx<KinNovel>) -> Rect {
    let m = cx.app.metrics;
    let total_w = cx.width - 2 * m.margin;
    let clear_w = (m.touch as f32 * 2.1) as u32;
    let gap = m.margin / 3;
    Rect::new(m.margin as i32, m.header_h() as i32 + m.margin as i32 / 3, total_w.saturating_sub(clear_w + gap), m.touch)
}

fn clear_rect(cx: &Cx<KinNovel>) -> Rect {
    let m = cx.app.metrics;
    let seg = seg_rect(cx);
    let clear_w = (m.touch as f32 * 2.1) as u32;
    Rect::new(cx.width as i32 - m.margin as i32 - clear_w as i32, seg.y, clear_w, seg.h)
}

fn list_top(cx: &Cx<KinNovel>) -> i32 {
    seg_rect(cx).bottom() + cx.app.metrics.margin as i32 / 3
}

fn per_page(cx: &Cx<KinNovel>) -> usize {
    let m = cx.app.metrics;
    let bottom = m.tab_bar_h() as i32 + m.pager_h() as i32;
    let area = cx.height as i32 - list_top(cx) - bottom;
    (area / m.row_h_cover() as i32).max(1) as usize
}

fn online(cx: &Cx<KinNovel>) -> bool {
    cx.app.net().is_some() || api::fake_mode()
}

fn logged_in(cx: &Cx<KinNovel>) -> bool {
    cx.app.signed_in()
}

impl HistoryPage {
    fn show_toast(&mut self, cx: &mut Cx<KinNovel>, text: impl Into<String>) {
        self.toast = Some(text.into());
        cx.after(std::time::Duration::from_secs(2), TOAST_TOKEN);
        cx.request_redraw(RefreshHint::Ui);
    }

    fn page_items(&self) -> Cow<'_, [BookItem]> {
        let Some(PageState::Ready(items)) = self.pages.get(&(self.kind, self.page)) else {
            return Cow::Borrowed(&[]);
        };
        if self.kind != Kind::Comic {
            return Cow::Borrowed(items);
        }
        let mut seen: HashSet<&str> = HashSet::new();
        for (&(kind, page), state) in &self.pages {
            if kind == Kind::Comic && page < self.page {
                if let PageState::Ready(prev) = state {
                    seen.extend(prev.iter().map(|b| b.title.as_str()));
                }
            }
        }
        Cow::Owned(items.iter().filter(|b| seen.insert(b.title.as_str())).cloned().collect())
    }

    #[cfg(test)]
    fn visible_items(&self) -> Vec<BookItem> {
        self.page_items().into_owned()
    }

    fn ids(&self) -> &[i64] {
        match self.kind {
            Kind::Novel => &self.ids.novel,
            Kind::Comic => &self.ids.comic,
        }
    }

    fn start_load(&mut self, cx: &mut Cx<KinNovel>) {
        self.request += 1;
        self.pages.clear();
        if !online(cx) {
            self.status = Status::Offline;
            return;
        }
        if !logged_in(cx) {
            self.status = Status::NeedLogin;
            return;
        }
        self.status = Status::Loading;
        let net = cx.app.net();
        let request = self.request;
        cx.spawn_droppable(move || IdsLoaded(request, api::load_history_ids(net.as_ref())));
    }

    fn load_page(&mut self, cx: &mut Cx<KinNovel>, page: usize) {
        let kind = self.kind;
        if self.pages.contains_key(&(kind, page)) {
            return;
        }
        let per = per_page(cx);
        let slice: Vec<i64> = self.ids().iter().skip(page * per).take(per).copied().collect();
        if slice.is_empty() {
            self.pages.insert((kind, page), PageState::Ready(Vec::new()));
            return;
        }
        self.request += 1;
        let request = self.request;
        self.pages.insert((kind, page), PageState::Loading(request));
        let net = cx.app.net();
        cx.spawn_droppable(move || BooksLoaded {
            kind,
            page,
            request,
            result: match kind {
                Kind::Novel => api::load_books_by_ids(net.as_ref(), &slice),
                Kind::Comic => api::load_comic_series_by_ids(net.as_ref(), &slice),
            },
        });
    }

    fn total_pages(&self, cx: &Cx<KinNovel>) -> usize {
        self.ids().len().div_ceil(per_page(cx)).max(1)
    }

    fn turn(&mut self, cx: &mut Cx<KinNovel>, delta: i64) -> Transition<KinNovel> {
        if !matches!(self.status, Status::Ready) {
            return Transition::None;
        }
        let total = self.total_pages(cx) as i64;
        let next = (self.page as i64 + delta).clamp(0, total - 1) as usize;
        if next != self.page {
            self.page = next;
            self.load_page(cx, next);
            cx.request_redraw(RefreshHint::Ui);
        }
        Transition::None
    }

    fn switch(&mut self, cx: &mut Cx<KinNovel>, kind: Kind) {
        if kind == self.kind {
            return;
        }
        self.kind = kind;
        self.page = 0;
        if matches!(self.status, Status::Ready) {
            self.load_page(cx, 0);
        }
        cx.request_redraw(RefreshHint::Ui);
    }
}

impl Page<KinNovel> for HistoryPage {
    fn id(&self) -> PageId {
        PageId(110)
    }

    fn enter(&mut self, cx: &mut Cx<KinNovel>, _returning: bool) {
        self.start_load(cx);
    }

    fn on_message(&mut self, cx: &mut Cx<KinNovel>, msg: Box<dyn Any + Send>) {
        let msg = match msg.downcast::<crate::covers::CoverLoaded>() {
            Ok(loaded) => {
                self.covers.on_loaded(*loaded);
                cx.request_redraw(RefreshHint::Ui);
                return;
            }
            Err(other) => other,
        };
        let msg = match msg.downcast::<IdsLoaded>() {
            Ok(ids) => {
                if ids.0 != self.request || !matches!(self.status, Status::Loading) { return; }
                match ids.1 {
                    Ok(ids) => {
                        self.ids = ids;
                        self.pages.clear();
                        self.page = 0;
                        self.status = Status::Ready;
                        self.load_page(cx, 0);
                    }
                    Err(e) => self.status = Status::Error(e),
                }
                cx.request_redraw(RefreshHint::Ui);
                return;
            }
            Err(other) => other,
        };
        let msg = match msg.downcast::<Cleared>() {
            Ok(done) => {
                self.clearing = false;
                match done.0 {
                    Ok(()) => {
                        self.ids = HistoryIds::default();
                        self.pages.clear();
                        self.page = 0;
                        self.show_toast(cx, "已清空阅读历史");
                    }
                    Err(e) => self.show_toast(cx, format!("清空失败: {e}")),
                }
                cx.request_redraw(RefreshHint::Ui);
                return;
            }
            Err(other) => other,
        };
        if let Ok(books) = msg.downcast::<BooksLoaded>() {
            if !matches!(self.pages.get(&(books.kind, books.page)), Some(PageState::Loading(request)) if *request == books.request) {
                return;
            }
            let state = match books.result {
                Ok(items) => PageState::Ready(items),
                Err(e) => PageState::Error(e),
            };
            self.pages.insert((books.kind, books.page), state);
            if books.kind == self.kind {
                cx.request_redraw(RefreshHint::Ui);
            }
        }
    }

    fn on_timer(&mut self, cx: &mut Cx<KinNovel>, token: u32) {
        if token == TOAST_TOKEN && self.toast.take().is_some() {
            cx.request_redraw(RefreshHint::Ui);
        }
    }

    fn render(&mut self, cx: &mut Cx<KinNovel>, frame: &mut Bitmap) {
        let theme = cx.theme;
        let m = cx.app.metrics;
        let tabs_top = super::draw_tabs(cx, frame, Tab::History);

        // cx 整体借用 (分页计算、封面预取) 必须在创建下面的 `ink` 之前完成。
        let per = per_page(cx);
        let total = self.total_pages(cx);
        self.page = self.page.min(total.saturating_sub(1));
        let seg = seg_rect(cx);
        let cr = clear_rect(cx);
        let top = list_top(cx);
        let row_h = m.row_h_cover();
        let list_bottom = tabs_top - m.pager_h() as i32;
        if matches!(self.status, Status::Ready) {
            let cover_rect = widgets::cover_slot(&m, Rect::new(0, 0, cx.width, row_h));
            let covers: Vec<String> = self
                .page_items()
                .iter()
                .enumerate()
                .take_while(|(row, _)| top + (*row as i32 + 1) * row_h as i32 <= list_bottom)
                .map(|(_, b)| b.cover.clone())
                .collect();
            for url in covers {
                self.covers.request(cx, &url, cover_rect.w, cover_rect.h);
            }
        }

        let chain = cx.app.ui_fonts.clone();
        let mut ink = Ink { fonts: &*cx.fonts, glyphs: &mut *cx.glyphs, chain: &chain };
        widgets::header(&mut ink, frame, &theme, &m, "历史", &super::status_text(), false, false);
        let labels: Vec<&str> = KINDS.iter().map(|(_, l)| *l).collect();
        let active = KINDS.iter().position(|(k, _)| *k == self.kind).unwrap_or(0);
        widgets::segmented(&mut ink, frame, cx.hits, &theme, &m, seg, &labels, active, SEG_KIND_BASE);
        let has_any = matches!(self.status, Status::Ready) && (!self.ids.novel.is_empty() || !self.ids.comic.is_empty());
        let c_label = if self.clearing { "清空中…" } else { "清空历史" };
        widgets::button(&mut ink, frame, &theme, &m, cr, c_label, if has_any && !self.clearing { ButtonStyle::Secondary } else { ButtonStyle::Disabled });
        cx.hits.add(HIT_CLEAR, cr).rounded(m.radius).enabled(has_any && !self.clearing);
        let area = Rect::new(0, top, cx.width, (tabs_top - top).max(0) as u32);
        match &self.status {
            Status::Loading => {
                widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, area, "加载中…", None);
                return;
            }
            Status::Offline => {
                widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, area, "离线，无法加载\n点击重试", Some(("重试", HIT_RETRY)));
                return;
            }
            Status::NeedLogin => {
                widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, area, "登录后可以查看阅读历史", Some(("登录", HIT_LOGIN)));
                return;
            }
            Status::Error(e) => {
                let text = format!("加载失败\n{}", ink.fit(e, m.small, (cx.width - 2 * m.margin) as f32));
                widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, area, &text, Some(("重试", HIT_RETRY)));
                return;
            }
            Status::Ready => {}
        }
        if self.ids().is_empty() {
            let text = if self.kind == Kind::Comic { "暂无漫画阅读历史" } else { "暂无阅读历史" };
            widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, area, text, None);
            return;
        }
        let items = self.page_items();
        for (row, book) in items.iter().enumerate() {
            let r = Rect::new(0, top + row as i32 * row_h as i32, cx.width, row_h);
            if r.bottom() > list_bottom {
                break;
            }
            let cover_rect = widgets::cover_slot(&m, r);
            let img = self.covers.get(&book.cover, cover_rect.w, cover_rect.h);
            widgets::list_row_cover_badged(&mut ink, frame, &theme, &m, r, img, &book.badge(), &book.title, &book.subtitle(), &book.last_update);
            cx.hits.add(HitId(ROW_BASE + row as u32), r);
        }
        if !matches!(self.pages.get(&(self.kind, self.page)), Some(PageState::Ready(_))) {
            let loading_area = Rect::new(0, top, cx.width, (list_bottom - top).max(0) as u32);
            match self.pages.get(&(self.kind, self.page)) {
                Some(PageState::Error(e)) => {
                    let text = format!("加载失败\n{}", ink.fit(e, m.small, (cx.width - 2 * m.margin) as f32));
                    widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, loading_area, &text, Some(("重试", HIT_RETRY)));
                }
                _ => widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, loading_area, "加载中…", None),
            }
        }
        if total > 1 || per < self.ids().len() {
            let pr = Rect::new(0, list_bottom, cx.width, m.pager_h());
            widgets::pager(&mut ink, frame, cx.hits, &theme, &m, pr, self.page, total, HIT_PREV, HIT_NEXT);
        }
        if self.confirm_clear {
            widgets::dialog(
                &mut ink,
                frame,
                cx.hits,
                &theme,
                &m,
                "清空阅读历史？",
                &["小说与漫画的云端阅读历史都会被清空", "此操作不可撤销"],
                &[("取消", HIT_CLEAR_CANCEL, ButtonStyle::Secondary), ("清空", HIT_CLEAR_CONFIRM, ButtonStyle::Primary)],
            );
        }
        if let Some(text) = &self.toast {
            widgets::toast(&mut ink, frame, &theme, &m, text, tabs_top - m.margin as i32 / 2);
        }
    }

    fn on_input(&mut self, cx: &mut Cx<KinNovel>, event: &InputEvent) -> Transition<KinNovel> {
        let InputEvent::Gesture(g) = event else { return Transition::None };
        if self.confirm_clear {
            if g.kind == GestureKind::Tap {
                match cx.hits.at(Point { x: g.start.0, y: g.start.1 }) {
                    Some(HIT_CLEAR_CONFIRM) => {
                        self.confirm_clear = false;
                        self.clearing = true;
                        let net = cx.app.net();
                        cx.spawn(move || Cleared(api::clear_read_history(net.as_ref())));
                        cx.request_ui_redraw(RefreshHint::Clean);
                    }
                    Some(HIT_CLEAR_CANCEL) => {
                        self.confirm_clear = false;
                        cx.request_ui_redraw(RefreshHint::Clean);
                    }
                    _ => {}
                }
            }
            return Transition::None;
        }
        match g.kind {
            GestureKind::SwipeUp | GestureKind::SwipeLeft => return self.turn(cx, 1),
            GestureKind::SwipeDown | GestureKind::SwipeRight => return self.turn(cx, -1),
            GestureKind::Tap => {}
            _ => return Transition::None,
        }
        let Some(hit) = cx.hits.at(Point { x: g.start.0, y: g.start.1 }) else { return Transition::None };
        if let Some(t) = super::tab_transition(hit, Tab::History) {
            return t;
        }
        match hit {
            HitId(id) if (SEG_KIND_BASE..SEG_KIND_BASE + KINDS.len() as u32).contains(&id) => {
                self.switch(cx, KINDS[(id - SEG_KIND_BASE) as usize].0);
                Transition::None
            }
            HIT_LOGIN => Transition::Push(Box::new(super::login::LoginPage::new())),
            HIT_RETRY => {
                if matches!(self.status, Status::Ready) {
                    self.pages.remove(&(self.kind, self.page));
                    self.load_page(cx, self.page);
                } else {
                    self.start_load(cx);
                }
                cx.request_redraw(RefreshHint::Ui);
                Transition::None
            }
            HIT_PREV => self.turn(cx, -1),
            HIT_NEXT => self.turn(cx, 1),
            HIT_CLEAR => {
                self.confirm_clear = true;
                cx.request_redraw(RefreshHint::Ui);
                Transition::None
            }
            HitId(id) if id >= ROW_BASE => {
                let index = (id - ROW_BASE) as usize;
                match self.page_items().get(index) {
                    Some(book) => Transition::Push(Box::new(BookDetailPage::new(book.id))),
                    None => Transition::None,
                }
            }
            _ => Transition::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_page_can_retry_and_stale_results_are_ignored() {
        crate::test_support::with_cx(|cx, frame| {
            let mut page = HistoryPage::default();
            page.status = Status::Ready;
            page.ids.novel = vec![1];
            page.pages.insert((Kind::Novel, 0), PageState::Loading(1));
            page.on_message(cx, Box::new(BooksLoaded { kind: Kind::Novel, page: 0, request: 1, result: Err("连接超时".into()) }));
            page.render(cx, frame);
            let retry = cx.hits.rect_of(HIT_RETRY).expect("分页失败显示重试按钮");
            let event = InputEvent::Gesture(kn_platform::Gesture { kind: GestureKind::Tap, start: (retry.x + 1, retry.y + 1), end: (retry.x + 1, retry.y + 1), duration_ms: 80 });
            page.on_input(cx, &event);
            let Some(PageState::Loading(request)) = page.pages.get(&(Kind::Novel, 0)) else { panic!("应重新加载当前页") };
            let request = *request;
            page.on_message(cx, Box::new(BooksLoaded { kind: Kind::Novel, page: 0, request: request - 1, result: Err("旧请求".into()) }));
            assert!(matches!(page.pages.get(&(Kind::Novel, 0)), Some(PageState::Loading(_))));
            page.on_message(cx, Box::new(BooksLoaded { kind: Kind::Novel, page: 0, request, result: Ok(vec![BookItem { id: 1, title: "恢复".into(), ..Default::default() }]) }));
            assert_eq!(page.visible_items()[0].id, 1);
        });
    }

    #[test]
    fn duplicate_comic_result_preserves_the_page() {
        crate::test_support::with_cx(|cx, _| {
            let mut page = HistoryPage::default();
            page.status = Status::Ready;
            page.kind = Kind::Comic;
            page.pages.insert((Kind::Comic, 0), PageState::Loading(1));
            let items = vec![BookItem { id: 7, title: "系列".into(), ..Default::default() }];
            for _ in 0..2 {
                page.on_message(cx, Box::new(BooksLoaded { kind: Kind::Comic, page: 0, request: 1, result: Ok(items.clone()) }));
                assert_eq!(page.visible_items(), items);
            }
            page.page = 1;
            page.pages.insert((Kind::Comic, 1), PageState::Ready(vec![items[0].clone(), BookItem { id: 8, title: "其它系列".into(), ..Default::default() }]));
            assert_eq!(page.visible_items().iter().map(|b| b.id).collect::<Vec<_>>(), vec![8]);
        });
    }
}
