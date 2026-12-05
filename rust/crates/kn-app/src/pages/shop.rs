//! 积分商城与我的道具: 商品列表 + 我的道具 (使用道具 / 改名卡), 对照网页版 `pages/Shop/Index.vue`。
//! 压栈页面, 有返回箭头, 没有标签栏。

use std::any::Any;

use kn_platform::{GestureKind, InputEvent};
use kn_render::{Bitmap, Point, Rect};
use kn_ui::keyboard::{EditorEvent, TextEditor};
use kn_ui::widgets::{self, ButtonStyle, Ink};
use kn_ui::{Cx, HitId, Page, PageId, RefreshHint, Transition};

use crate::api::{self, OwnedItem, Shop, ShopItem, UseItemResult};
use crate::KinNovel;

const HIT_BACK: HitId = HitId(1);
const HIT_PREV: HitId = HitId(2);
const HIT_NEXT: HitId = HitId(3);
const HIT_RETRY: HitId = HitId(4);
const HIT_LOGIN: HitId = HitId(40);
const HIT_DIALOG_CANCEL: HitId = HitId(5);
const HIT_DIALOG_CONFIRM: HitId = HitId(6);
const SEG_TAB_BASE: u32 = 10;
const ROW_BASE: u32 = 1000;
const EDITOR_BASE: u32 = 5000;
const TOAST_TOKEN: u32 = 1;
const RENAME_CARD_KEY: &str = "rename_card";
const SIGN_MAKEUP_KEY: &str = "sign_makeup";
const MAX_USERNAME: usize = 20;

enum Status<T> {
    Loading,
    Offline,
    NeedLogin,
    Error(String),
    Ready(T),
}

enum Dialog {
    Buy(ShopItem),
    Use(OwnedItem),
}

struct ShopLoaded(Result<Shop, String>);
struct ItemsLoaded(Result<Vec<OwnedItem>, String>);
struct BoughtDone(ShopItem, Result<(), String>);
struct UsedDone(OwnedItem, Result<UseItemResult, String>);
struct Renamed(Result<String, String>);

pub struct ShopPage {
    tab: usize,
    shop: Status<Shop>,
    my_items: Option<Status<Vec<OwnedItem>>>,
    page: usize,
    pending: Option<Dialog>,
    busy: bool,
    toast: Option<String>,
}

impl ShopPage {
    pub fn new() -> Self {
        ShopPage {
            tab: 0,
            shop: Status::Loading,
            my_items: None,
            page: 0,
            pending: None,
            busy: false,
            toast: None,
        }
    }

    fn online(&self, cx: &Cx<KinNovel>) -> bool {
        cx.app.net().is_some() || api::fake_mode()
    }

    fn check_ready<T>(&self, cx: &Cx<KinNovel>) -> Option<Status<T>> {
        if !self.online(cx) {
            return Some(Status::Offline);
        }
        if !cx.app.signed_in() {
            return Some(Status::NeedLogin);
        }
        None
    }

    fn load_shop(&mut self, cx: &mut Cx<KinNovel>) {
        if let Some(s) = self.check_ready(cx) {
            self.shop = s;
            return;
        }
        self.shop = Status::Loading;
        let net = cx.app.net();
        cx.spawn_droppable(move || ShopLoaded(api::load_shop(net.as_ref())));
    }

    fn load_my_items(&mut self, cx: &mut Cx<KinNovel>) {
        if let Some(s) = self.check_ready(cx) {
            self.my_items = Some(s);
            return;
        }
        self.my_items = Some(Status::Loading);
        let net = cx.app.net();
        cx.spawn_droppable(move || ItemsLoaded(api::load_my_items(net.as_ref())));
    }

    fn reload_active(&mut self, cx: &mut Cx<KinNovel>) {
        if self.tab == 0 {
            self.load_shop(cx);
        } else {
            self.load_my_items(cx);
        }
    }

    fn show_toast(&mut self, cx: &mut Cx<KinNovel>, text: impl Into<String>) {
        self.toast = Some(text.into());
        cx.after(std::time::Duration::from_secs(2), TOAST_TOKEN);
        cx.request_redraw(RefreshHint::Ui);
    }

    fn list_len(&self) -> Option<usize> {
        if self.tab == 0 {
            match &self.shop {
                Status::Ready(s) => Some(s.items.len()),
                _ => None,
            }
        } else {
            match &self.my_items {
                Some(Status::Ready(items)) => Some(items.len()),
                _ => None,
            }
        }
    }

    fn turn(&mut self, cx: &mut Cx<KinNovel>, delta: isize) {
        let Some(len) = self.list_len() else { return };
        let per = per_page(cx);
        let pages = len.div_ceil(per).max(1);
        let next = (self.page as isize + delta).clamp(0, pages as isize - 1) as usize;
        if next != self.page {
            self.page = next;
            cx.request_redraw(RefreshHint::Ui);
        }
    }
}

fn seg_rect(cx: &Cx<KinNovel>) -> Rect {
    let m = cx.app.metrics;
    Rect::new(m.margin as i32, m.header_h() as i32 + m.margin as i32 / 3, cx.width - 2 * m.margin, m.touch)
}

fn list_top(cx: &Cx<KinNovel>) -> i32 {
    seg_rect(cx).bottom() + cx.app.metrics.margin as i32 / 3
}

fn per_page(cx: &Cx<KinNovel>) -> usize {
    let m = cx.app.metrics;
    let bottom = m.pager_h() as i32;
    let area = cx.height as i32 - list_top(cx) - bottom;
    (area / m.row_h() as i32).max(1) as usize
}

impl Page<KinNovel> for ShopPage {
    fn id(&self) -> PageId {
        PageId(330)
    }

    fn enter(&mut self, cx: &mut Cx<KinNovel>, returning: bool) {
        if !returning {
            self.load_shop(cx);
        } else if self.tab == 0 && matches!(self.shop, Status::NeedLogin) {
            self.load_shop(cx);
        } else if self.tab == 1 {
            // 从改名页或登录页回来: 刷新背包和商城余额
            self.load_my_items(cx);
            self.load_shop(cx);
        }
    }

    fn on_message(&mut self, cx: &mut Cx<KinNovel>, msg: Box<dyn Any + Send>) {
        let msg = match msg.downcast::<ShopLoaded>() {
            Ok(l) => {
                self.shop = match l.0 {
                    Ok(shop) => Status::Ready(shop),
                    Err(e) => Status::Error(e),
                };
                cx.request_redraw(RefreshHint::Ui);
                return;
            }
            Err(other) => other,
        };
        let msg = match msg.downcast::<ItemsLoaded>() {
            Ok(l) => {
                self.my_items = Some(match l.0 {
                    Ok(items) => Status::Ready(items),
                    Err(e) => Status::Error(e),
                });
                cx.request_redraw(RefreshHint::Ui);
                return;
            }
            Err(other) => other,
        };
        let msg = match msg.downcast::<BoughtDone>() {
            Ok(b) => {
                self.busy = false;
                match b.1 {
                    Ok(()) => {
                        self.my_items = None;
                        self.show_toast(cx, format!("购买成功: {}", b.0.name));
                        self.load_shop(cx);
                    }
                    Err(e) => self.show_toast(cx, format!("购买失败: {e}")),
                }
                cx.request_redraw(RefreshHint::Ui);
                return;
            }
            Err(other) => other,
        };
        if let Ok(u) = msg.downcast::<UsedDone>() {
            self.busy = false;
            match u.1 {
                Ok(res) => {
                    let msg = if res.message.is_empty() { format!("已使用 {}", u.0.name) } else { res.message };
                    self.show_toast(cx, msg);
                    self.load_my_items(cx);
                    self.load_shop(cx);
                }
                Err(e) => self.show_toast(cx, format!("使用失败: {e}")),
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
        let theme = cx.theme;
        let m = cx.app.metrics;
        let per = per_page(cx);
        let seg = seg_rect(cx);
        let top = list_top(cx);
        let list_bottom = cx.height as i32 - m.pager_h() as i32;
        let chain = cx.app.ui_fonts.clone();
        let mut ink = Ink { fonts: &*cx.fonts, glyphs: &mut *cx.glyphs, chain: &chain };

        let title = match &self.shop {
            Status::Ready(shop) => format!("积分商城 · 金币 {}", shop.coin),
            _ => "积分商城".to_string(),
        };
        let bar = widgets::header(&mut ink, frame, &theme, &m, &title, &super::status_text(), true, false);
        cx.hits.add(HIT_BACK, Rect::new(0, 0, bar.h, bar.h)).no_feedback();
        widgets::segmented(&mut ink, frame, cx.hits, &theme, &m, seg, &["商城", "我的道具"], self.tab, SEG_TAB_BASE);
        let area = Rect::new(0, top, cx.width, (cx.height as i32 - top).max(0) as u32);
        let row_h = m.row_h();

        if self.tab == 0 {
            let shop = match &self.shop {
                Status::Loading => {
                    widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, area, "加载中…", None);
                    return;
                }
                Status::Offline => {
                    widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, area, "离线，无法加载", Some(("重试", HIT_RETRY)));
                    return;
                }
                Status::NeedLogin => {
                    widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, area, "登录后可以使用积分商城", Some(("登录", HIT_LOGIN)));
                    return;
                }
                Status::Error(e) => {
                    let text = format!("加载失败\n{}", ink.fit(e, m.small, (cx.width - 2 * m.margin) as f32));
                    widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, area, &text, Some(("重试", HIT_RETRY)));
                    return;
                }
                Status::Ready(s) => s,
            };
            if shop.items.is_empty() {
                widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, area, "暂无商品", None);
            } else {
                let pages = shop.items.len().div_ceil(per).max(1);
                self.page = self.page.min(pages - 1);
                for (row, item) in shop.items.iter().skip(self.page * per).take(per).enumerate() {
                    let r = Rect::new(0, top + row as i32 * row_h as i32, cx.width, row_h);
                    if r.bottom() > list_bottom {
                        break;
                    }
                    let meta = format!("{} 金币 · 持有 {}", item.price, item.owned);
                    widgets::list_row(&mut ink, frame, &theme, &m, r, &item.name, &item.description, &meta);
                    cx.hits.add(HitId(ROW_BASE + (self.page * per + row) as u32), r);
                }
                if pages > 1 {
                    let pr = Rect::new(0, list_bottom, cx.width, m.pager_h());
                    widgets::pager(&mut ink, frame, cx.hits, &theme, &m, pr, self.page, pages, HIT_PREV, HIT_NEXT);
                }
            }
        } else {
            let items = match self.my_items.as_ref().unwrap_or(&Status::Loading) {
                Status::Loading => {
                    widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, area, "加载中…", None);
                    return;
                }
                Status::Offline => {
                    widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, area, "离线，无法加载", Some(("重试", HIT_RETRY)));
                    return;
                }
                Status::NeedLogin => {
                    widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, area, "登录后可以查看我的道具", Some(("登录", HIT_LOGIN)));
                    return;
                }
                Status::Error(e) => {
                    let text = format!("加载失败\n{}", ink.fit(e, m.small, (cx.width - 2 * m.margin) as f32));
                    widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, area, &text, Some(("重试", HIT_RETRY)));
                    return;
                }
                Status::Ready(items) => items,
            };
            if items.is_empty() {
                widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, area, "暂无道具", None);
            } else {
                let pages = items.len().div_ceil(per).max(1);
                self.page = self.page.min(pages - 1);
                for (row, item) in items.iter().skip(self.page * per).take(per).enumerate() {
                    let r = Rect::new(0, top + row as i32 * row_h as i32, cx.width, row_h);
                    if r.bottom() > list_bottom {
                        break;
                    }
                    let meta = if item.usable {
                        format!("持有 {} · 使用", item.quantity)
                    } else if item.key == RENAME_CARD_KEY {
                        format!("持有 {} · 改名", item.quantity)
                    } else if item.key == SIGN_MAKEUP_KEY {
                        format!("持有 {} · 去补签", item.quantity)
                    } else {
                        format!("持有 {}", item.quantity)
                    };
                    widgets::list_row(&mut ink, frame, &theme, &m, r, &item.name, &item.description, &meta);
                    if item.usable || item.key == RENAME_CARD_KEY || item.key == SIGN_MAKEUP_KEY {
                        cx.hits.add(HitId(ROW_BASE + (self.page * per + row) as u32), r);
                    }
                }
                if pages > 1 {
                    let pr = Rect::new(0, list_bottom, cx.width, m.pager_h());
                    widgets::pager(&mut ink, frame, cx.hits, &theme, &m, pr, self.page, pages, HIT_PREV, HIT_NEXT);
                }
            }
        }

        match &self.pending {
            Some(Dialog::Buy(item)) => {
                let price_line = format!("售价: {} 金币", item.price);
                let mut lines: Vec<&str> = Vec::new();
                if !item.description.is_empty() {
                    lines.push(&item.description);
                }
                lines.push(&price_line);
                widgets::dialog(
                    &mut ink,
                    frame,
                    cx.hits,
                    &theme,
                    &m,
                    &format!("购买 {}？", item.name),
                    &lines,
                    &[("取消", HIT_DIALOG_CANCEL, ButtonStyle::Secondary), ("购买", HIT_DIALOG_CONFIRM, ButtonStyle::Primary)],
                );
            }
            Some(Dialog::Use(item)) => {
                let mut lines: Vec<&str> = Vec::new();
                if !item.description.is_empty() {
                    lines.push(&item.description);
                }
                let qty_line = format!("当前持有 {}", item.quantity);
                lines.push(&qty_line);
                widgets::dialog(
                    &mut ink,
                    frame,
                    cx.hits,
                    &theme,
                    &m,
                    &format!("使用 {}？", item.name),
                    &lines,
                    &[("取消", HIT_DIALOG_CANCEL, ButtonStyle::Secondary), ("使用", HIT_DIALOG_CONFIRM, ButtonStyle::Primary)],
                );
            }
            None => {}
        }
        if let Some(text) = &self.toast {
            widgets::toast(&mut ink, frame, &theme, &m, text, list_bottom - m.margin as i32 / 2);
        }
    }

    fn on_input(&mut self, cx: &mut Cx<KinNovel>, event: &InputEvent) -> Transition<KinNovel> {
        let InputEvent::Gesture(g) = event else { return Transition::None };
        if self.pending.is_none() {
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
        } else if g.kind != GestureKind::Tap {
            return Transition::None;
        }
        let Some(hit) = cx.hits.at(Point { x: g.start.0, y: g.start.1 }) else { return Transition::None };
        if self.pending.is_some() {
            match hit {
                HIT_DIALOG_CANCEL => {
                    self.pending = None;
                    cx.request_ui_redraw(RefreshHint::Clean);
                }
                HIT_DIALOG_CONFIRM => {
                    match self.pending.take() {
                        Some(Dialog::Buy(item)) => {
                            self.busy = true;
                            let net = cx.app.net();
                            let key = item.key.clone();
                            cx.spawn(move || BoughtDone(item, api::buy_shop_item(net.as_ref(), &key)));
                        }
                        Some(Dialog::Use(item)) => {
                            self.busy = true;
                            let net = cx.app.net();
                            let key = item.key.clone();
                            cx.spawn(move || UsedDone(item, api::use_shop_item(net.as_ref(), &key)));
                        }
                        None => {}
                    }
                    cx.request_ui_redraw(RefreshHint::Clean);
                }
                _ => {}
            }
            return Transition::None;
        }
        match hit {
            HIT_BACK => return Transition::Back,
            HIT_LOGIN => return Transition::Push(Box::new(super::login::LoginPage::new())),
            HIT_RETRY => {
                self.reload_active(cx);
                cx.request_redraw(RefreshHint::Ui);
            }
            HitId(id) if (SEG_TAB_BASE..SEG_TAB_BASE + 2).contains(&id) => {
                let tab = (id - SEG_TAB_BASE) as usize;
                if tab != self.tab {
                    self.tab = tab;
                    self.page = 0;
                    if tab == 1 && self.my_items.is_none() {
                        self.load_my_items(cx);
                    }
                    cx.request_redraw(RefreshHint::Ui);
                }
            }
            HIT_PREV => self.turn(cx, -1),
            HIT_NEXT => self.turn(cx, 1),
            HitId(id) if id >= ROW_BASE && !self.busy => {
                let index = (id - ROW_BASE) as usize;
                if self.tab == 0 {
                    if let Status::Ready(shop) = &self.shop {
                        if let Some(item) = shop.items.get(index) {
                            self.pending = Some(Dialog::Buy(item.clone()));
                            cx.request_redraw(RefreshHint::Ui);
                        }
                    }
                } else if let Some(Status::Ready(items)) = &self.my_items {
                    if let Some(item) = items.get(index) {
                        if item.key == RENAME_CARD_KEY {
                            return Transition::Push(Box::new(RenamePage::new()));
                        }
                        if item.key == SIGN_MAKEUP_KEY {
                            return Transition::Push(Box::new(super::checkin::CheckInPage::new()));
                        }
                        if item.usable {
                            self.pending = Some(Dialog::Use(item.clone()));
                            cx.request_redraw(RefreshHint::Ui);
                        }
                    }
                }
            }
            _ => {}
        }
        Transition::None
    }
}

/// 改名卡输入页 (从「我的道具」点改名卡进入, 成功后返回)。
struct RenamePage {
    editor: TextEditor,
    saving: bool,
    error: Option<String>,
    done: bool,
}

impl RenamePage {
    fn new() -> Self {
        RenamePage { editor: TextEditor::new(EDITOR_BASE, ""), saving: false, error: None, done: false }
    }

    fn save(&mut self, cx: &mut Cx<KinNovel>) {
        self.editor.finish();
        let name: String = self.editor.text().trim().chars().take(MAX_USERNAME).collect();
        if name.is_empty() {
            self.error = Some("请输入新昵称".into());
            cx.request_redraw(RefreshHint::Ui);
            return;
        }
        self.saving = true;
        self.error = None;
        let net = cx.app.net();
        cx.spawn(move || Renamed(api::use_rename_card(net.as_ref(), &name)));
        cx.request_redraw(RefreshHint::Ui);
    }
}

impl Page<KinNovel> for RenamePage {
    fn id(&self) -> PageId {
        PageId(331)
    }

    fn take_transition(&mut self) -> Transition<KinNovel> {
        if std::mem::take(&mut self.done) { Transition::Back } else { Transition::None }
    }

    fn on_message(&mut self, cx: &mut Cx<KinNovel>, msg: Box<dyn Any + Send>) {
        if let Ok(done) = msg.downcast::<Renamed>() {
            self.saving = false;
            match done.0 {
                Ok(_) => {
                    cx.app.my_info = None;
                    self.done = true;
                }
                Err(e) => {
                    self.error = Some(format!("改名失败: {e}"));
                    cx.request_redraw(RefreshHint::Ui);
                }
            }
        }
    }

    fn render(&mut self, cx: &mut Cx<KinNovel>, frame: &mut Bitmap) {
        let (theme, m) = (cx.theme, cx.app.metrics);
        let chain = cx.app.ui_fonts.clone();
        let mut ink = Ink { fonts: &*cx.fonts, glyphs: &mut *cx.glyphs, chain: &chain };
        let bar = widgets::header(&mut ink, frame, &theme, &m, "使用改名卡", &super::status_text(), true, false);
        cx.hits.add(HIT_BACK, Rect::new(0, 0, bar.h, bar.h)).no_feedback();
        let side = m.margin as i32;
        let mut y = bar.bottom() + side;
        ink.text(frame, side, y, "输入新的账号昵称，确认后消耗一张改名卡。", m.body, theme.muted);
        y += (m.body * 1.8) as i32;
        let status = if self.saving { Some("正在修改…".to_string()) } else { self.error.clone() };
        if let Some(text) = status {
            let text = ink.fit(&text, m.body, (cx.width - 2 * m.margin) as f32);
            ink.text(frame, side, y, &text, m.body, theme.foreground);
        }
        let kb_h = TextEditor::height(&m);
        let kb = Rect::new(0, cx.height as i32 - kb_h as i32, cx.width, kb_h);
        self.editor.render(&mut ink, frame, cx.hits, &theme, &m, kb, &format!("新昵称 (最多 {MAX_USERNAME} 字)"), "确认");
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
                EditorEvent::Submit => self.save(cx),
            }
            return Transition::None;
        }
        if g.kind == GestureKind::Tap && hit == Some(HIT_BACK) {
            return Transition::Back;
        }
        Transition::None
    }
}
