//! 站内私信: 会话列表 + 对话记录 + 发送 / 已读 / 拉黑, 对照网页版 `services/direct-message`。
//! 压栈页面, 有返回箭头, 没有标签栏。

use std::any::Any;
use std::sync::atomic::{AtomicU64, Ordering};

use kn_platform::{GestureKind, InputEvent};
use kn_render::{Bitmap, Point, Rect};
use kn_ui::keyboard::{EditorEvent, TextEditor};
use kn_ui::widgets::{self, ButtonStyle, Ink};
use kn_ui::{Cx, HitId, Page, PageId, RefreshHint, Transition};

use crate::api::{self, DmConversation, DmConversationsPage, DmMessagesPage};
use crate::KinNovel;

const HIT_BACK: HitId = HitId(1);
const HIT_PREV: HitId = HitId(2);
const HIT_NEXT: HitId = HitId(3);
const HIT_RETRY: HitId = HitId(4);
const HIT_COMPOSE: HitId = HitId(5);
const HIT_BLOCK: HitId = HitId(6);
const HIT_CONFIRM_BLOCK: HitId = HitId(7);
const HIT_CANCEL_BLOCK: HitId = HitId(8);
const HIT_LOGIN: HitId = HitId(40);
const ROW_BASE: u32 = 1000;
const EDITOR_BASE: u32 = 5000;
const TOAST_TOKEN: u32 = 1;

enum Fetch<T> {
    Loading,
    Offline,
    NeedLogin,
    Error(String),
    Ready(T),
}

struct ConvsLoaded(Option<i64>, Result<DmConversationsPage, String>);
struct MsgsLoaded(Option<i64>, Result<DmMessagesPage, String>);
struct BlockToggled(Result<(bool, bool), String>);
struct MessageSent(Result<(), String>);

pub struct DmListPage {
    status: Fetch<Vec<DmConversation>>,
    has_more: bool,
    next_before: Option<i64>,
    before_stack: Vec<Option<i64>>,
    current_before: Option<i64>,
    reload_on_return: bool,
}

impl DmListPage {
    pub fn new() -> Self {
        DmListPage {
            status: Fetch::Loading,
            has_more: false,
            next_before: None,
            before_stack: Vec::new(),
            current_before: None,
            reload_on_return: false,
        }
    }

    fn load(&mut self, cx: &mut Cx<KinNovel>, before: Option<i64>) {
        if cx.app.net().is_none() && !api::fake_mode() {
            self.status = Fetch::Offline;
            return;
        }
        if !cx.app.signed_in() {
            self.status = Fetch::NeedLogin;
            return;
        }
        self.status = Fetch::Loading;
        self.current_before = before;
        let net = cx.app.net();
        cx.spawn_droppable(move || ConvsLoaded(before, api::load_dm_conversations(net.as_ref(), before, 20)));
    }
}

impl Page<KinNovel> for DmListPage {
    fn id(&self) -> PageId {
        PageId(380)
    }

    fn enter(&mut self, cx: &mut Cx<KinNovel>, returning: bool) {
        if !returning || matches!(self.status, Fetch::NeedLogin) || std::mem::take(&mut self.reload_on_return) {
            self.before_stack.clear();
            self.load(cx, None);
        }
    }

    fn on_message(&mut self, cx: &mut Cx<KinNovel>, msg: Box<dyn Any + Send>) {
        if let Ok(l) = msg.downcast::<ConvsLoaded>() {
            if l.0 == self.current_before {
                match l.1 {
                    Ok(p) => {
                        self.has_more = p.has_more && p.next_before_id > 0;
                        self.next_before = (p.next_before_id > 0).then_some(p.next_before_id);
                        self.status = Fetch::Ready(p.items);
                    }
                    Err(e) => self.status = Fetch::Error(e),
                }
                cx.request_redraw(RefreshHint::Ui);
            }
        }
    }

    fn render(&mut self, cx: &mut Cx<KinNovel>, frame: &mut Bitmap) {
        let (theme, m) = (cx.theme, cx.app.metrics);
        let chain = cx.app.ui_fonts.clone();
        let mut ink = Ink { fonts: &*cx.fonts, glyphs: &mut *cx.glyphs, chain: &chain };
        let bar = widgets::header(&mut ink, frame, &theme, &m, "站内私信", &super::status_text(), true, false);
        cx.hits.add(HIT_BACK, Rect::new(0, 0, bar.h, bar.h)).no_feedback();
        let area = Rect::new(0, bar.bottom(), cx.width, cx.height - bar.h);

        let items = match &self.status {
            Fetch::Loading => {
                widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, area, "加载中…", None);
                return;
            }
            Fetch::Offline => {
                widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, area, "离线，无法加载", Some(("重试", HIT_RETRY)));
                return;
            }
            Fetch::NeedLogin => {
                widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, area, "登录后可以查看私信", Some(("登录", HIT_LOGIN)));
                return;
            }
            Fetch::Error(e) => {
                let text = format!("加载失败\n{}", ink.fit(e, m.small, (cx.width - 2 * m.margin) as f32));
                widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, area, &text, Some(("重试", HIT_RETRY)));
                return;
            }
            Fetch::Ready(items) => items,
        };

        if items.is_empty() {
            widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, area, "暂无私信", None);
            return;
        }
        let list_bottom = cx.height as i32 - m.pager_h() as i32;
        let row_h = m.row_h();
        for (row, conv) in items.iter().enumerate() {
            let r = Rect::new(0, bar.bottom() + row as i32 * row_h as i32, cx.width, row_h);
            if r.bottom() > list_bottom {
                break;
            }
            let prefix = if conv.unread_count > 0 { "● " } else { "" };
            let suffix = if conv.is_blocked_by_me { " [已拉黑]" } else { "" };
            let title = format!("{prefix}{}{suffix}", conv.peer_name);
            let meta = if conv.unread_count > 0 {
                format!("未读 {} · {}", conv.unread_count, conv.last_at)
            } else {
                conv.last_at.clone()
            };
            widgets::list_row(&mut ink, frame, &theme, &m, r, &title, &conv.last_content, &meta);
            cx.hits.add(HitId(ROW_BASE + row as u32), r);
        }
        if !self.before_stack.is_empty() || self.has_more {
            let pr = Rect::new(0, list_bottom, cx.width, m.pager_h());
            let label = format!("第 {} 页", self.before_stack.len() + 1);
            widgets::pager_with_label(&mut ink, frame, cx.hits, &theme, &m, pr, &label, !self.before_stack.is_empty(), self.has_more, HIT_PREV, HIT_NEXT);
        }
    }

    fn on_input(&mut self, cx: &mut Cx<KinNovel>, event: &InputEvent) -> Transition<KinNovel> {
        let InputEvent::Gesture(g) = event else { return Transition::None };
        match g.kind {
            GestureKind::SwipeUp | GestureKind::SwipeLeft if self.has_more => {
                if let Some(next) = self.next_before {
                    self.before_stack.push(self.current_before);
                    self.load(cx, Some(next));
                    cx.request_redraw(RefreshHint::Ui);
                }
                return Transition::None;
            }
            GestureKind::SwipeDown | GestureKind::SwipeRight if !self.before_stack.is_empty() => {
                let prev = self.before_stack.pop().unwrap_or(None);
                self.load(cx, prev);
                cx.request_redraw(RefreshHint::Ui);
                return Transition::None;
            }
            GestureKind::Tap => {}
            _ => return Transition::None,
        }
        let Some(hit) = cx.hits.at(Point { x: g.start.0, y: g.start.1 }) else { return Transition::None };
        match hit {
            HIT_BACK => Transition::Back,
            HIT_LOGIN => Transition::Push(Box::new(super::login::LoginPage::new())),
            HIT_RETRY => {
                self.load(cx, self.current_before);
                cx.request_redraw(RefreshHint::Ui);
                Transition::None
            }
            HIT_PREV => {
                if let Some(prev) = self.before_stack.pop() {
                    self.load(cx, prev);
                    cx.request_redraw(RefreshHint::Ui);
                }
                Transition::None
            }
            HIT_NEXT => {
                if self.has_more {
                    if let Some(next) = self.next_before {
                        self.before_stack.push(self.current_before);
                        self.load(cx, Some(next));
                        cx.request_redraw(RefreshHint::Ui);
                    }
                }
                Transition::None
            }
            HitId(id) if id >= ROW_BASE => {
                let idx = (id - ROW_BASE) as usize;
                match &self.status {
                    Fetch::Ready(items) => match items.get(idx) {
                        Some(conv) => {
                            self.reload_on_return = true;
                            Transition::Push(Box::new(DmChatPage::new(conv.peer_id, conv.peer_name.clone())))
                        }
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
// 对话记录页 + 发私信输入页
// ---------------------------------------------------------------------------

struct MsgLine {
    text: String,
    header: bool,
    mine: bool,
}

pub struct DmChatPage {
    peer_id: i64,
    peer_name: String,
    status: Fetch<DmMessagesPage>,
    current_before: Option<i64>,
    before_stack: Vec<Option<i64>>,
    lines: Vec<MsgLine>,
    layout: Option<u32>,
    local_page: usize,
    confirm_block: bool,
    busy: bool,
    reload_on_return: bool,
    toast: Option<String>,
}

impl DmChatPage {
    pub fn new(peer_id: i64, peer_name: String) -> Self {
        DmChatPage {
            peer_id,
            peer_name,
            status: Fetch::Loading,
            current_before: None,
            before_stack: Vec::new(),
            lines: Vec::new(),
            layout: None,
            local_page: 0,
            confirm_block: false,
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

    fn load(&mut self, cx: &mut Cx<KinNovel>, before: Option<i64>) {
        if cx.app.net().is_none() && !api::fake_mode() {
            self.status = Fetch::Offline;
            return;
        }
        self.status = Fetch::Loading;
        self.current_before = before;
        self.layout = None;
        self.local_page = 0;
        let (net, pid) = (cx.app.net(), self.peer_id);
        cx.spawn_droppable(move || MsgsLoaded(before, api::load_dm_messages(net.as_ref(), pid, before, 30)));
    }
}

impl Page<KinNovel> for DmChatPage {
    fn id(&self) -> PageId {
        PageId(381)
    }

    fn enter(&mut self, cx: &mut Cx<KinNovel>, returning: bool) {
        if !returning || std::mem::take(&mut self.reload_on_return) {
            self.before_stack.clear();
            self.load(cx, None);
        }
    }

    fn on_message(&mut self, cx: &mut Cx<KinNovel>, msg: Box<dyn Any + Send>) {
        let msg = match msg.downcast::<MsgsLoaded>() {
            Ok(l) => {
                if l.0 == self.current_before {
                    match l.1 {
                        Ok(p) => {
                            if !p.peer_name.is_empty() {
                                self.peer_name = p.peer_name.clone();
                            }
                            if self.current_before.is_none() && p.unread_count > 0 {
                                if let Some(last) = p.items.last() {
                                    let (net, pid, lid) = (cx.app.net(), self.peer_id, last.id);
                                    cx.spawn(move || {
                                        let _ = api::mark_dm_read(net.as_ref(), pid, lid);
                                    });
                                    if let Some(info) = &mut cx.app.my_info {
                                        info.unread_direct_messages = (info.unread_direct_messages - p.unread_count).max(0);
                                    }
                                }
                            }
                            self.layout = None;
                            self.status = Fetch::Ready(p);
                        }
                        Err(e) => self.status = Fetch::Error(e),
                    }
                    cx.request_redraw(RefreshHint::Ui);
                }
                return;
            }
            Err(other) => other,
        };
        if let Ok(b) = msg.downcast::<BlockToggled>() {
            self.busy = false;
            match b.0 {
                Ok((blocked, can_send)) => {
                    if let Fetch::Ready(p) = &mut self.status {
                        p.is_blocked_by_me = blocked;
                        p.can_send = can_send;
                    }
                    self.show_toast(cx, if blocked { "已拉黑" } else { "已解除拉黑" });
                }
                Err(e) => self.show_toast(cx, format!("操作失败: {e}")),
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
        let bar = widgets::header(&mut ink, frame, &theme, &m, &self.peer_name, &super::status_text(), true, false);
        cx.hits.add(HIT_BACK, Rect::new(0, 0, bar.h, bar.h)).no_feedback();
        let area = Rect::new(0, bar.bottom(), cx.width, cx.height - bar.h);

        let p = match &self.status {
            Fetch::Loading => {
                widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, area, "加载中…", None);
                return;
            }
            Fetch::Offline => {
                widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, area, "离线，无法加载", Some(("重试", HIT_RETRY)));
                return;
            }
            Fetch::NeedLogin => {
                widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, area, "请先登录", Some(("登录", HIT_LOGIN)));
                return;
            }
            Fetch::Error(e) => {
                let text = format!("加载失败\n{}", ink.fit(e, m.small, (cx.width - 2 * m.margin) as f32));
                widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, area, &text, Some(("重试", HIT_RETRY)));
                return;
            }
            Fetch::Ready(p) => p.clone(),
        };

        let side = m.margin as i32;
        let gap = side / 3;
        let top = bar.bottom() + gap;
        let action_y = cx.height as i32 - m.touch as i32 - gap;
        let list_bottom = action_y - m.pager_h() as i32 - gap / 2;
        let text_w = (cx.width - 2 * m.margin).max(1) as f32;
        let my_id = cx.app.net().map_or(0, |n| n.user_id());

        if p.items.is_empty() {
            let empty_area = Rect::new(0, top, cx.width, (list_bottom - top).max(0) as u32);
            widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, empty_area, "还没有消息记录", None);
        } else {
            let line_h = (m.small * 1.4).ceil() as i32;
            let per = ((list_bottom - top) / line_h).max(1) as usize;
            if self.layout != Some(cx.width) {
                self.lines.clear();
                let max_w = (text_w * 0.85).max(80.0);
                for item in &p.items {
                    let mine = my_id > 0 && item.sender_id == my_id;
                    let who = if mine { "我" } else { &self.peer_name };
                    let head = if item.created_at.is_empty() { who.to_string() } else { format!("{who} · {}", item.created_at) };
                    self.lines.push(MsgLine { text: head, header: true, mine });
                    for t in super::announce::wrap_all(&item.content, &ink, m.small, max_w) {
                        self.lines.push(MsgLine { text: t, header: false, mine });
                    }
                    self.lines.push(MsgLine { text: String::new(), header: false, mine });
                }
                let local_total = self.lines.len().div_ceil(per).max(1);
                if self.current_before.is_none() {
                    self.local_page = local_total - 1;
                }
                self.layout = Some(cx.width);
            }
            let local_total = self.lines.len().div_ceil(per).max(1);
            self.local_page = self.local_page.min(local_total - 1);
            let indent = (text_w * 0.14) as i32;
            for (row, line) in self.lines.iter().skip(self.local_page * per).take(per).enumerate() {
                let x = side + if line.mine { indent } else { 0 };
                let (size, color) = if line.header { (m.tiny, theme.muted) } else { (m.small, theme.foreground) };
                ink.text(frame, x, top + row as i32 * line_h, &line.text, size, color);
            }
            if local_total > 1 || p.has_more || !self.before_stack.is_empty() {
                let label = format!("{} / {}", self.local_page + 1, local_total);
                let pr = Rect::new(0, list_bottom, cx.width, m.pager_h());
                widgets::pager_with_label(
                    &mut ink,
                    frame,
                    cx.hits,
                    &theme,
                    &m,
                    pr,
                    &label,
                    self.local_page > 0 || p.has_more,
                    self.local_page + 1 < local_total || !self.before_stack.is_empty(),
                    HIT_PREV,
                    HIT_NEXT,
                );
            }
        }

        let block_w = (m.touch as f32 * 2.2) as u32;
        let compose_w = cx.width - 2 * m.margin - block_w - gap as u32;
        let compose_rect = Rect::new(side, action_y, compose_w, m.touch);
        let can_send = p.can_send && !p.is_blocked_by_me && !self.busy;
        let send_label = if p.is_blocked_by_me { "已拉黑对方" } else if !p.can_send { "当前无法发送" } else { "发私信" };
        widgets::button(&mut ink, frame, &theme, &m, compose_rect, send_label, if can_send { ButtonStyle::Primary } else { ButtonStyle::Disabled });
        cx.hits.add(HIT_COMPOSE, compose_rect).rounded(m.radius).enabled(can_send);

        let block_rect = Rect::new(compose_rect.right() + gap, action_y, block_w, m.touch);
        let block_label = if p.is_blocked_by_me { "解除拉黑" } else { "拉黑" };
        widgets::button(&mut ink, frame, &theme, &m, block_rect, block_label, if !self.busy { ButtonStyle::Secondary } else { ButtonStyle::Disabled });
        cx.hits.add(HIT_BLOCK, block_rect).rounded(m.radius).enabled(!self.busy);

        if self.confirm_block {
            let blocked = p.is_blocked_by_me;
            let title = if blocked { format!("解除对 {} 的拉黑？", self.peer_name) } else { format!("拉黑 {}？", self.peer_name) };
            let line = if blocked { "解除后可以继续互相发私信" } else { "拉黑后将不再接收或发送私信给对方" };
            widgets::dialog(&mut ink, frame, cx.hits, &theme, &m, &title, &[line], &[("取消", HIT_CANCEL_BLOCK, ButtonStyle::Secondary), ("确认", HIT_CONFIRM_BLOCK, ButtonStyle::Primary)]);
        }
        if let Some(text) = &self.toast {
            widgets::toast(&mut ink, frame, &theme, &m, text, action_y - gap);
        }
    }

    fn on_input(&mut self, cx: &mut Cx<KinNovel>, event: &InputEvent) -> Transition<KinNovel> {
        let InputEvent::Gesture(g) = event else { return Transition::None };
        if self.confirm_block {
            if g.kind == GestureKind::Tap {
                match cx.hits.at(Point { x: g.start.0, y: g.start.1 }) {
                    Some(HIT_CONFIRM_BLOCK) if !self.busy => {
                        self.confirm_block = false;
                        self.busy = true;
                        let blocked = !matches!(&self.status, Fetch::Ready(p) if p.is_blocked_by_me);
                        let (net, pid) = (cx.app.net(), self.peer_id);
                        cx.spawn(move || BlockToggled(api::set_dm_block(net.as_ref(), pid, blocked)));
                        cx.request_ui_redraw(RefreshHint::Clean);
                    }
                    Some(HIT_CANCEL_BLOCK) => {
                        self.confirm_block = false;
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
                self.load(cx, self.current_before);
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
            HIT_BLOCK => {
                self.confirm_block = true;
                cx.request_redraw(RefreshHint::Ui);
                Transition::None
            }
            HIT_COMPOSE => {
                self.reload_on_return = true;
                Transition::Push(Box::new(DmComposePage::new(self.peer_id, self.peer_name.clone())))
            }
            _ => Transition::None,
        }
    }
}

impl DmChatPage {
    fn turn(&mut self, cx: &mut Cx<KinNovel>, delta: i64) {
        let Fetch::Ready(p) = &self.status else { return };
        let m = cx.app.metrics;
        let side = m.margin as i32;
        let gap = side / 3;
        let top = m.header_h() as i32 + gap;
        let action_y = cx.height as i32 - m.touch as i32 - gap;
        let list_bottom = action_y - m.pager_h() as i32 - gap / 2;
        let line_h = (m.small * 1.4).ceil() as i32;
        let per = ((list_bottom - top) / line_h).max(1) as usize;
        let local_total = self.lines.len().div_ceil(per).max(1);
        if delta < 0 {
            if self.local_page > 0 {
                self.local_page -= 1;
                cx.request_redraw(RefreshHint::Ui);
            } else if p.has_more && p.next_before_id > 0 {
                self.before_stack.push(self.current_before);
                let next = p.next_before_id;
                self.load(cx, Some(next));
                cx.request_redraw(RefreshHint::Ui);
            }
        } else if delta > 0 {
            if self.local_page + 1 < local_total {
                self.local_page += 1;
                cx.request_redraw(RefreshHint::Ui);
            } else if let Some(prev) = self.before_stack.pop() {
                self.load(cx, prev);
                cx.request_redraw(RefreshHint::Ui);
            }
        }
    }
}

struct DmComposePage {
    peer_id: i64,
    peer_name: String,
    editor: TextEditor,
    saving: bool,
    error: Option<String>,
    done: bool,
}

impl DmComposePage {
    fn new(peer_id: i64, peer_name: String) -> Self {
        DmComposePage { peer_id, peer_name, editor: TextEditor::new(EDITOR_BASE, ""), saving: false, error: None, done: false }
    }

    fn send(&mut self, cx: &mut Cx<KinNovel>) {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        self.editor.finish();
        let text = self.editor.text().trim().to_string();
        if text.is_empty() {
            self.error = Some("请输入私信内容".into());
            cx.request_redraw(RefreshHint::Ui);
            return;
        }
        self.saving = true;
        self.error = None;
        let client_id = format!("kn-{}-{}-{}", crate::store::unix_now(), std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed));
        let (net, pid) = (cx.app.net(), self.peer_id);
        cx.spawn(move || MessageSent(api::send_dm(net.as_ref(), pid, &client_id, &text)));
        cx.request_redraw(RefreshHint::Ui);
    }
}

impl Page<KinNovel> for DmComposePage {
    fn id(&self) -> PageId {
        PageId(382)
    }

    fn take_transition(&mut self) -> Transition<KinNovel> {
        if std::mem::take(&mut self.done) { Transition::Back } else { Transition::None }
    }

    fn on_message(&mut self, cx: &mut Cx<KinNovel>, msg: Box<dyn Any + Send>) {
        if let Ok(done) = msg.downcast::<MessageSent>() {
            self.saving = false;
            match done.0 {
                Ok(()) => self.done = true,
                Err(e) => {
                    self.error = Some(format!("发送失败: {e}"));
                    cx.request_redraw(RefreshHint::Ui);
                }
            }
        }
    }

    fn render(&mut self, cx: &mut Cx<KinNovel>, frame: &mut Bitmap) {
        let (theme, m) = (cx.theme, cx.app.metrics);
        let chain = cx.app.ui_fonts.clone();
        let mut ink = Ink { fonts: &*cx.fonts, glyphs: &mut *cx.glyphs, chain: &chain };
        let bar = widgets::header(&mut ink, frame, &theme, &m, &format!("发私信给 {}", self.peer_name), &super::status_text(), true, false);
        cx.hits.add(HIT_BACK, Rect::new(0, 0, bar.h, bar.h)).no_feedback();
        let side = m.margin as i32;
        let y = bar.bottom() + side;
        let status = if self.saving { Some("正在发送…".to_string()) } else { self.error.clone() };
        if let Some(text) = status {
            let text = ink.fit(&text, m.body, (cx.width - 2 * m.margin) as f32);
            ink.text(frame, side, y, &text, m.body, theme.foreground);
        }
        let kb_h = TextEditor::height(&m);
        let kb = Rect::new(0, cx.height as i32 - kb_h as i32, cx.width, kb_h);
        self.editor.render(&mut ink, frame, cx.hits, &theme, &m, kb, "输入私信内容", "发送");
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
                EditorEvent::Submit => self.send(cx),
            }
            return Transition::None;
        }
        if g.kind == GestureKind::Tap && hit == Some(HIT_BACK) {
            return Transition::Back;
        }
        Transition::None
    }
}
