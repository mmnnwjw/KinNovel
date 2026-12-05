//! 评论: 列表 + 发表评论 / 回复 / 删除自己评论, 对照网页版 `components/Comment.vue`。
//! 压栈页面, 有返回箭头, 没有标签栏。

use std::any::Any;

use kn_platform::{GestureKind, InputEvent};
use kn_render::{Bitmap, Point, Rect};
use kn_ui::keyboard::{EditorEvent, TextEditor};
use kn_ui::widgets::{self, ButtonStyle, Ink};
use kn_ui::{Cx, HitId, Page, PageId, RefreshHint, Transition};

use crate::api::{self, CommentsPage as CommentsData};
use crate::KinNovel;

const HIT_BACK: HitId = HitId(1);
const HIT_PREV: HitId = HitId(2);
const HIT_NEXT: HitId = HitId(3);
const HIT_RETRY: HitId = HitId(4);
const HIT_WRITE: HitId = HitId(5);
const HIT_ACT_REPLY: HitId = HitId(6);
const HIT_ACT_DELETE: HitId = HitId(7);
const HIT_ACT_CLOSE: HitId = HitId(8);
const HIT_DEL_CONFIRM: HitId = HitId(9);
const HIT_DEL_CANCEL: HitId = HitId(10);
const HIT_LOGIN: HitId = HitId(40);
const COMMENT_BASE: u32 = 1000;
const EDITOR_BASE: u32 = 5000;
const TOAST_TOKEN: u32 = 1;

enum Status {
    Loading,
    Offline,
    NeedLogin,
    Error(String),
    Ready(CommentsData),
}

struct Loaded(i64, Result<CommentsData, String>);
struct Deleted(Result<(), String>);
struct CommentPosted(Result<(), String>);

#[derive(Clone)]
struct CommentMeta {
    id: i64,
    parent_id: i64,
    user_name: String,
    excerpt: String,
    is_reply: bool,
    can_delete: bool,
}

struct CommentLine {
    indent: u32,
    header: bool,
    text: String,
    meta_idx: Option<usize>,
}

enum Dialog {
    Actions(CommentMeta),
    ConfirmDelete(CommentMeta),
}

pub struct CommentsPage {
    comment_type: &'static str,
    target_id: i64,
    status: Status,
    page: i64,
    local_page: usize,
    lines: Vec<CommentLine>,
    metas: Vec<CommentMeta>,
    layout: Option<(u32, u32)>,
    local_total: usize,
    open_last: bool,
    dialog: Option<Dialog>,
    deleting: bool,
    toast: Option<String>,
    reload_on_return: bool,
}

fn list_top(cx: &Cx<KinNovel>) -> i32 {
    let m = cx.app.metrics;
    m.header_h() as i32 + m.touch as i32 + m.margin as i32 / 3
}

impl CommentsPage {
    /// `comment_type` 对照服务端的 `Type` 参数 (`"Announcement"` / `"Book"`)。
    pub fn new(comment_type: &'static str, target_id: i64) -> Self {
        CommentsPage {
            comment_type,
            target_id,
            status: Status::Loading,
            page: 1,
            local_page: 0,
            lines: Vec::new(),
            metas: Vec::new(),
            layout: None,
            local_total: 1,
            open_last: false,
            dialog: None,
            deleting: false,
            toast: None,
            reload_on_return: false,
        }
    }

    fn show_toast(&mut self, cx: &mut Cx<KinNovel>, text: impl Into<String>) {
        self.toast = Some(text.into());
        cx.after(std::time::Duration::from_secs(2), TOAST_TOKEN);
        cx.request_redraw(RefreshHint::Ui);
    }

    fn turn(&mut self, cx: &mut Cx<KinNovel>, forward: bool) {
        let Status::Ready(data) = &self.status else { return };
        if forward && self.local_page + 1 < self.local_total {
            self.local_page += 1;
        } else if !forward && self.local_page > 0 {
            self.local_page -= 1;
        } else if forward && self.page < data.total_pages {
            self.open_last = false;
            self.load(cx, self.page + 1);
        } else if !forward && self.page > 1 {
            self.open_last = true;
            self.load(cx, self.page - 1);
        }
        cx.request_redraw(RefreshHint::Ui);
    }

    fn load(&mut self, cx: &mut Cx<KinNovel>, page: i64) {
        if cx.app.net().is_none() && !api::fake_mode() {
            self.status = Status::Offline;
            return;
        }
        if !cx.app.signed_in() {
            self.status = Status::NeedLogin;
            return;
        }
        self.status = Status::Loading;
        self.page = page;
        self.local_page = 0;
        self.layout = None;
        let net = cx.app.net();
        let comment_type = self.comment_type;
        let target_id = self.target_id;
        cx.spawn_droppable(move || Loaded(page, api::load_comments(net.as_ref(), comment_type, target_id, page)));
    }
}

impl Page<KinNovel> for CommentsPage {
    fn id(&self) -> PageId {
        PageId(310)
    }

    fn enter(&mut self, cx: &mut Cx<KinNovel>, returning: bool) {
        if !returning || matches!(self.status, Status::NeedLogin) || std::mem::take(&mut self.reload_on_return) {
            self.load(cx, if returning { self.page.max(1) } else { 1 });
        }
    }

    fn on_message(&mut self, cx: &mut Cx<KinNovel>, msg: Box<dyn Any + Send>) {
        let msg = match msg.downcast::<Loaded>() {
            Ok(l) => {
                if l.0 == self.page {
                    self.status = match l.1 {
                        Ok(data) => Status::Ready(data),
                        Err(e) => Status::Error(e),
                    };
                    cx.request_redraw(RefreshHint::Ui);
                }
                return;
            }
            Err(other) => other,
        };
        if let Ok(d) = msg.downcast::<Deleted>() {
            self.deleting = false;
            match d.0 {
                Ok(()) => {
                    self.show_toast(cx, "已删除评论");
                    self.load(cx, self.page);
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
        let theme = cx.theme;
        let m = cx.app.metrics;
        let top = list_top(cx);
        let chain = cx.app.ui_fonts.clone();
        let mut ink = Ink { fonts: &*cx.fonts, glyphs: &mut *cx.glyphs, chain: &chain };
        let bar = widgets::header(&mut ink, frame, &theme, &m, "评论", &super::status_text(), true, false);
        cx.hits.add(HIT_BACK, Rect::new(0, 0, bar.h, bar.h)).no_feedback();
        let area = Rect::new(0, bar.bottom(), cx.width, cx.height - bar.h);

        let data = match &self.status {
            Status::Loading => {
                widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, area, "加载中…", None);
                return;
            }
            Status::Offline => {
                widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, area, "离线，无法加载", Some(("重试", HIT_RETRY)));
                return;
            }
            Status::NeedLogin => {
                widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, area, "登录后可以查看评论", Some(("登录", HIT_LOGIN)));
                return;
            }
            Status::Error(e) => {
                let text = format!("加载失败\n{}", ink.fit(e, m.small, (cx.width - 2 * m.margin) as f32));
                widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, area, &text, Some(("重试", HIT_RETRY)));
                return;
            }
            Status::Ready(d) => d,
        };

        let side = m.margin as i32;
        let btn_w = (m.touch as f32 * 2.1) as u32;
        let write_rect = Rect::new(cx.width as i32 - side - btn_w as i32, bar.bottom(), btn_w, m.touch);
        ink.text(frame, side, bar.bottom() + (m.touch as i32 - (m.small * 1.25) as i32) / 2, "点评论可回复", m.small, theme.muted);
        widgets::button(&mut ink, frame, &theme, &m, write_rect, "写评论", ButtonStyle::Secondary);
        cx.hits.add(HIT_WRITE, write_rect).rounded(m.radius);

        let list_bottom = cx.height as i32 - m.pager_h() as i32;
        if data.items.is_empty() {
            let empty_area = Rect::new(0, top, cx.width, (list_bottom - top).max(0) as u32);
            widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, empty_area, "暂无评论", None);
        } else {
            let line_h = (m.small * 1.4).ceil() as i32;
            let per = ((list_bottom - top) / line_h).max(1) as usize;
            if self.layout != Some((cx.width, cx.height)) {
                self.lines.clear();
                self.metas.clear();
                let mut pending: Vec<_> = data.items.iter().rev().map(|c| (c, 0)).collect();
                while let Some((comment, depth)) = pending.pop() {
                    let meta_idx = self.metas.len();
                    self.metas.push(CommentMeta {
                        id: comment.id,
                        parent_id: comment.parent_id,
                        user_name: comment.user_name.clone(),
                        excerpt: comment.content.chars().take(40).collect(),
                        is_reply: depth > 0,
                        can_delete: comment.can_delete,
                    });
                    let indent = depth.min(2) * (m.margin / 2 + m.touch / 3);
                    let width = cx.width.saturating_sub(2 * m.margin + indent).max(1) as f32;
                    let author = if comment.reply_to_name.is_empty() {
                        comment.user_name.clone()
                    } else {
                        format!("{} 回复 {}", comment.user_name, comment.reply_to_name)
                    };
                    let header = if comment.created_at.is_empty() { author } else { format!("{author} · {}", comment.created_at) };
                    for text in super::announce::wrap_all(&header, &ink, m.small, width) {
                        self.lines.push(CommentLine { indent, header: true, text, meta_idx: Some(meta_idx) });
                    }
                    for text in super::announce::wrap_all(&comment.content, &ink, m.tiny, width) {
                        self.lines.push(CommentLine { indent, header: false, text, meta_idx: Some(meta_idx) });
                    }
                    self.lines.push(CommentLine { indent, header: false, text: String::new(), meta_idx: None });
                    pending.extend(comment.replies.iter().rev().map(|c| (c, depth + 1)));
                }
                self.local_total = self.lines.len().div_ceil(per).max(1);
                self.local_page = if self.open_last {
                    self.local_total - 1
                } else {
                    self.local_page.min(self.local_total - 1)
                };
                self.open_last = false;
                self.layout = Some((cx.width, cx.height));
            }
            for (row, line) in self.lines.iter().skip(self.local_page * per).take(per).enumerate() {
                let (size, color) = if line.header { (m.small, theme.foreground) } else { (m.tiny, theme.muted) };
                let y = top + row as i32 * line_h;
                ink.text(frame, side + line.indent as i32, y, &line.text, size, color);
                if let Some(idx) = line.meta_idx {
                    cx.hits.add(HitId(COMMENT_BASE + idx as u32), Rect::new(0, y, cx.width, line_h as u32)).no_feedback();
                }
            }
            let pr = Rect::new(0, list_bottom, cx.width, m.pager_h());
            if data.total_pages > 1 || self.local_total > 1 {
                let label = if data.total_pages > 1 {
                    format!("{} / {} · {}屏", data.page, data.total_pages, self.local_page + 1)
                } else {
                    format!("{} / {}", self.local_page + 1, self.local_total)
                };
                widgets::pager_with_label(
                    &mut ink,
                    frame,
                    cx.hits,
                    &theme,
                    &m,
                    pr,
                    &label,
                    self.local_page > 0 || self.page > 1,
                    self.local_page + 1 < self.local_total || self.page < data.total_pages,
                    HIT_PREV,
                    HIT_NEXT,
                );
            }
        }

        match &self.dialog {
            Some(Dialog::Actions(meta)) => {
                let title = format!("{} 的评论", meta.user_name);
                let mut btns = vec![("取消", HIT_ACT_CLOSE, ButtonStyle::Secondary)];
                if meta.can_delete {
                    btns.push(("删除", HIT_ACT_DELETE, ButtonStyle::Secondary));
                }
                btns.push(("回复", HIT_ACT_REPLY, ButtonStyle::Primary));
                widgets::dialog(&mut ink, frame, cx.hits, &theme, &m, &title, &[&meta.excerpt], &btns);
            }
            Some(Dialog::ConfirmDelete(meta)) => {
                widgets::dialog(
                    &mut ink,
                    frame,
                    cx.hits,
                    &theme,
                    &m,
                    "删除这条评论？",
                    &[&meta.excerpt],
                    &[("取消", HIT_DEL_CANCEL, ButtonStyle::Secondary), ("删除", HIT_DEL_CONFIRM, ButtonStyle::Primary)],
                );
            }
            None => {}
        }

        if let Some(text) = &self.toast {
            widgets::toast(&mut ink, frame, &theme, &m, text, list_bottom - side / 2);
        }
    }

    fn on_input(&mut self, cx: &mut Cx<KinNovel>, event: &InputEvent) -> Transition<KinNovel> {
        let InputEvent::Gesture(g) = event else { return Transition::None };
        if self.dialog.is_some() {
            if g.kind != GestureKind::Tap {
                return Transition::None;
            }
            let Some(hit) = cx.hits.at(Point { x: g.start.0, y: g.start.1 }) else { return Transition::None };
            match (&self.dialog, hit) {
                (Some(Dialog::Actions(meta)), HIT_ACT_REPLY) => {
                    let meta = meta.clone();
                    self.dialog = None;
                    self.reload_on_return = true;
                    let reply_id = meta.is_reply.then_some(meta.id);
                    return Transition::Push(Box::new(CommentEditorPage::reply(
                        self.comment_type,
                        self.target_id,
                        meta.parent_id,
                        reply_id,
                        meta.user_name,
                    )));
                }
                (Some(Dialog::Actions(meta)), HIT_ACT_DELETE) => {
                    self.dialog = Some(Dialog::ConfirmDelete(meta.clone()));
                    cx.request_redraw(RefreshHint::Ui);
                }
                (Some(Dialog::ConfirmDelete(meta)), HIT_DEL_CONFIRM) if !self.deleting => {
                    let id = meta.id;
                    self.dialog = None;
                    self.deleting = true;
                    let net = cx.app.net();
                    cx.spawn(move || Deleted(api::delete_comment(net.as_ref(), id)));
                    cx.request_ui_redraw(RefreshHint::Clean);
                }
                (_, HIT_ACT_CLOSE | HIT_DEL_CANCEL) => {
                    self.dialog = None;
                    cx.request_ui_redraw(RefreshHint::Clean);
                }
                _ => {}
            }
            return Transition::None;
        }
        match g.kind {
            GestureKind::SwipeUp | GestureKind::SwipeLeft => {
                self.turn(cx, true);
                return Transition::None;
            }
            GestureKind::SwipeDown | GestureKind::SwipeRight => {
                self.turn(cx, false);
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
                self.load(cx, self.page);
                cx.request_redraw(RefreshHint::Ui);
                Transition::None
            }
            HIT_WRITE => {
                self.reload_on_return = true;
                Transition::Push(Box::new(CommentEditorPage::post(self.comment_type, self.target_id)))
            }
            HIT_PREV => {
                self.turn(cx, false);
                Transition::None
            }
            HIT_NEXT => {
                self.turn(cx, true);
                Transition::None
            }
            HitId(id) if id >= COMMENT_BASE => {
                if let Some(meta) = self.metas.get((id - COMMENT_BASE) as usize).cloned() {
                    self.dialog = Some(Dialog::Actions(meta));
                    cx.request_redraw(RefreshHint::Ui);
                }
                Transition::None
            }
            _ => Transition::None,
        }
    }
}

struct CommentEditorPage {
    comment_type: &'static str,
    target_id: i64,
    reply: Option<(i64, Option<i64>, String)>,
    editor: TextEditor,
    saving: bool,
    error: Option<String>,
    done: bool,
}

impl CommentEditorPage {
    fn post(comment_type: &'static str, target_id: i64) -> Self {
        CommentEditorPage { comment_type, target_id, reply: None, editor: TextEditor::new(EDITOR_BASE, ""), saving: false, error: None, done: false }
    }

    fn reply(comment_type: &'static str, target_id: i64, parent_id: i64, reply_id: Option<i64>, to_name: String) -> Self {
        CommentEditorPage { comment_type, target_id, reply: Some((parent_id, reply_id, to_name)), editor: TextEditor::new(EDITOR_BASE, ""), saving: false, error: None, done: false }
    }

    fn submit(&mut self, cx: &mut Cx<KinNovel>) {
        self.editor.finish();
        let text = self.editor.text().trim().to_string();
        if text.is_empty() {
            self.error = Some("请输入评论内容".into());
            cx.request_redraw(RefreshHint::Ui);
            return;
        }
        self.saving = true;
        self.error = None;
        let net = cx.app.net();
        let kind = self.comment_type;
        let id = self.target_id;
        let reply = self.reply.clone();
        cx.spawn(move || {
            CommentPosted(match reply {
                Some((parent_id, reply_id, _)) => api::reply_comment(net.as_ref(), kind, id, &text, parent_id, reply_id),
                None => api::post_comment(net.as_ref(), kind, id, &text),
            })
        });
        cx.request_redraw(RefreshHint::Ui);
    }
}

impl Page<KinNovel> for CommentEditorPage {
    fn id(&self) -> PageId {
        PageId(311)
    }

    fn take_transition(&mut self) -> Transition<KinNovel> {
        if std::mem::take(&mut self.done) { Transition::Back } else { Transition::None }
    }

    fn on_message(&mut self, cx: &mut Cx<KinNovel>, msg: Box<dyn Any + Send>) {
        if let Ok(done) = msg.downcast::<CommentPosted>() {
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
        let title = match &self.reply {
            Some((_, _, name)) => format!("回复 {name}"),
            None => "写评论".to_string(),
        };
        let bar = widgets::header(&mut ink, frame, &theme, &m, &title, &super::status_text(), true, false);
        cx.hits.add(HIT_BACK, Rect::new(0, 0, bar.h, bar.h)).no_feedback();
        let side = m.margin as i32;
        let mut y = bar.bottom() + side;
        let status = if self.saving { Some("正在发送…".to_string()) } else { self.error.clone() };
        if let Some(text) = status {
            let text = ink.fit(&text, m.body, (cx.width - 2 * m.margin) as f32);
            ink.text(frame, side, y, &text, m.body, theme.foreground);
        }
        y += (m.body * 1.6) as i32;
        let _ = y;
        let kb_h = TextEditor::height(&m);
        let kb = Rect::new(0, cx.height as i32 - kb_h as i32, cx.width, kb_h);
        self.editor.render(&mut ink, frame, cx.hits, &theme, &m, kb, "输入评论内容", "发送");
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
        if g.kind == GestureKind::Tap && hit == Some(HIT_BACK) {
            return Transition::Back;
        }
        Transition::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::Comment;

    #[test]
    fn local_pages_reach_every_comment_and_nested_reply() {
        crate::test_support::with_cx(|cx, frame| {
            let mut page = CommentsPage::new("Book", 1);
            let content = "long comment ".repeat(120);
            let data = CommentsData {
                page: 1,
                total_pages: 1,
                items: vec![
                    Comment {
                        user_name: "first".into(),
                        content: content.clone(),
                        replies: vec![Comment {
                            user_name: "reply".into(),
                            content: "reply body".into(),
                            replies: vec![Comment { user_name: "nested".into(), content: "nested tail".into(), ..Default::default() }],
                            ..Default::default()
                        }],
                        ..Default::default()
                    },
                    Comment { user_name: "last".into(), content: "last comment".into(), ..Default::default() },
                ],
            };
            page.status = Status::Ready(data);
            page.render(cx, frame);
            assert!(page.local_total > 1);
            let mut reached = String::new();
            let m = cx.app.metrics;
            let top = list_top(cx);
            let per = ((cx.height as i32 - m.pager_h() as i32 - top) / (m.small * 1.4).ceil() as i32).max(1) as usize;
            for expected in 0..page.local_total {
                assert_eq!(page.local_page, expected);
                for line in page.lines.iter().skip(page.local_page * per).take(per) {
                    reached.push_str(&line.text);
                }
                page.turn(cx, true);
            }
            assert!(reached.contains("nested tail") && reached.contains("last comment"));
            assert!(reached.contains(&content));
            assert_eq!(page.page, 1, "本地翻页不请求服务器下一页");
            page.turn(cx, false);
            assert_eq!(page.local_page, page.local_total - 2);
        });
    }
}
