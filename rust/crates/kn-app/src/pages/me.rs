//! "我的": 账号卡片 (登录/签到/退出登录) + 入口列表 (设置、存储空间、关于、退出), 对照 Python `account.py`。
//! 设置项在二级页 [`super::settings::SettingsPage`]。有新版本时「关于」一行提示, 关于对话框里可手动检查更新。

use std::any::Any;
use std::time::Duration;

use kn_platform::{GestureKind, InputEvent};
use kn_render::{Bitmap, Point, Rect};
use kn_ui::widgets::{self, ButtonStyle, Ink};
use kn_ui::{Cx, HitId, Page, PageId, RefreshHint, Transition};

use super::Tab;
use crate::api::{self, MyInfo};
use crate::KinNovel;

const ROW_BASE: u32 = 100;
const HIT_DIALOG_CLOSE: HitId = HitId(60);
const HIT_DIALOG_EXIT: HitId = HitId(61);
const HIT_SIGN_IN: HitId = HitId(70);
const HIT_RETRY: HitId = HitId(71);
const HIT_CHECK_UPDATE: HitId = HitId(72);
const HIT_LOGIN: HitId = HitId(73);
const HIT_LOGOUT: HitId = HitId(74);
const HIT_ACCOUNT_DETAIL: HitId = HitId(75);
const HIT_PREV: HitId = HitId(76);
const HIT_NEXT: HitId = HitId(77);
const HIT_DIALOG_LOGOUT: HitId = HitId(62);
const HIT_OPEN_UPDATE: HitId = HitId(63);
const TOAST_TOKEN: u32 = 1;

/// 入口列表的行
#[derive(Clone, Copy, PartialEq, Eq)]
enum Row {
    Notifications,
    DirectMessages,
    Forum,
    Announcements,
    Shop,
    Stats,
    Settings,
    Storage,
    About,
    Exit,
}

impl Row {
    fn label(self) -> &'static str {
        match self {
            Row::Notifications => "消息通知",
            Row::DirectMessages => "站内私信",
            Row::Forum => "社区论坛",
            Row::Announcements => "公告",
            Row::Shop => "积分商城",
            Row::Stats => "阅读统计",
            Row::Settings => "设置",
            Row::Storage => "存储空间",
            Row::About => "关于 KinNovel",
            Row::Exit => "退出",
        }
    }
}

fn rows(logged_in: bool) -> Vec<Row> {
    let mut rows = Vec::new();
    if logged_in {
        rows.extend([Row::Notifications, Row::DirectMessages, Row::Shop]);
    }
    rows.extend([Row::Forum, Row::Announcements, Row::Stats, Row::Settings, Row::Storage, Row::About, Row::Exit]);
    rows
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Dialog {
    About,
    Exit,
    Logout,
}

struct InfoLoaded(Result<MyInfo, String>);
struct SignInDone(Result<(), String>);
struct UpdateChecked(Result<String, String>);

#[derive(Default)]
pub struct MePage {
    dialog: Option<Dialog>,
    info: Option<Result<MyInfo, String>>,
    info_loading: bool,
    signing_in: bool,
    list_page: usize,
    toast: Option<String>,
    /// 关于对话框里的手动检查: None = 没查过, Some(None) = 进行中, Some(Some(结果))
    update_check: Option<Option<Result<String, String>>>,
}

fn logged_in(cx: &Cx<KinNovel>) -> bool {
    cx.app.signed_in()
}

impl MePage {
    fn load_info(&mut self, cx: &mut Cx<KinNovel>) {
        self.info_loading = true;
        let net = cx.app.net();
        cx.spawn_droppable(move || InfoLoaded(api::load_my_info(net.as_ref())));
    }

    fn show_toast(&mut self, cx: &mut Cx<KinNovel>, text: impl Into<String>) {
        self.toast = Some(text.into());
        cx.after(Duration::from_secs(2), TOAST_TOKEN);
        cx.request_redraw(RefreshHint::Ui);
    }
}

impl Page<KinNovel> for MePage {
    fn id(&self) -> PageId {
        PageId(130)
    }

    fn render(&mut self, cx: &mut Cx<KinNovel>, frame: &mut Bitmap) {
        let theme = cx.theme;
        let m = cx.app.metrics;
        let tabs_top = super::draw_tabs(cx, frame, Tab::Me);
        let logged_in = logged_in(cx);
        let chain = cx.app.ui_fonts.clone();
        let mut ink = Ink { fonts: &*cx.fonts, glyphs: &mut *cx.glyphs, chain: &chain };
        let bar = widgets::header(&mut ink, frame, &theme, &m, "我的", &super::status_text(), false, false);
        let side = m.margin as i32;
        let row_h = (m.touch as f32 * 1.15) as i32;
        let mut y = bar.bottom() + m.margin as i32 / 3;

        // 账号卡片。登录后卡片固定两行高 (加载中/失败时按钮位置不变),
        // 否则信息到达时下面的列表整体下移, 刚要点的行会错位 (点「退出」点成「关于」)。
        let card_h = if logged_in { row_h + m.touch as i32 + m.margin as i32 / 3 } else { row_h };
        let card = Rect::new(side, y, cx.width - 2 * m.margin, card_h as u32);
        widgets::card(frame, &theme, &m, card);
        let pad = m.margin as i32 / 2;
        if !logged_in {
            let offline = cx.app.net().is_none();
            ink.text(frame, side + pad, card.y + (row_h - (m.body * 1.25) as i32) / 2, if offline { "离线模式" } else { "未登录" }, m.body, theme.foreground);
            if offline {
                let note = "联网功能已关闭";
                let nw = ink.width(note, m.small).ceil() as i32;
                ink.text(frame, card.right() - pad - nw, card.y + (row_h - (m.small * 1.25) as i32) / 2, note, m.small, theme.muted);
            } else {
                let w = (m.touch as f32 * 1.6) as i32;
                let r = Rect::new(card.right() - pad - w, card.y + (row_h - m.touch as i32) / 2, w as u32, m.touch);
                widgets::button(&mut ink, frame, &theme, &m, r, "登录", ButtonStyle::Primary);
                cx.hits.add(HIT_LOGIN, r).rounded(m.radius);
            }
        } else {
            // 第二行: 签到 (大) + 退出登录, 任何状态下都在同一位置
            let out_w = (m.touch as f32 * 2.0) as i32;
            let gap = m.margin as i32 / 3;
            let out = Rect::new(card.right() - pad - out_w, card.y + row_h, out_w as u32, m.touch);
            widgets::button(&mut ink, frame, &theme, &m, out, "退出登录", ButtonStyle::Secondary);
            cx.hits.add(HIT_LOGOUT, out).rounded(m.radius);
            let left = Rect::new(card.x + pad, card.y + row_h, (out.x - gap - card.x - pad).max(0) as u32, m.touch);
            match &self.info {
                Some(Ok(info)) => {
                    let meta = format!("金币 {} · 连续签到 {} 天 ›", info.coin, info.sign_streak);
                    let nw = ink.width(&meta, m.small).ceil() as i32;
                    ink.text(frame, card.right() - pad - nw, card.y + (row_h - (m.small * 1.25) as i32) / 2, &meta, m.small, theme.muted);
                    let title_max = (card.w as i32 - 2 * pad - nw - gap).max(0) as f32;
                    let title = ink.fit(&format!("{} · Lv.{}", info.user_name, info.level), m.body, title_max);
                    ink.text(frame, side + pad, card.y + (row_h - (m.body * 1.25) as i32) / 2, &title, m.body, theme.foreground);
                    cx.hits.add(HIT_ACCOUNT_DETAIL, Rect::new(card.x, card.y, card.w, row_h as u32)).no_feedback();
                    let label = if info.today_signed { "签到日历" } else if self.signing_in { "签到中…" } else { "每日签到" };
                    let style = if self.signing_in { ButtonStyle::Disabled } else if info.today_signed { ButtonStyle::Secondary } else { ButtonStyle::Primary };
                    widgets::button(&mut ink, frame, &theme, &m, left, label, style);
                    cx.hits.add(HIT_SIGN_IN, left).rounded(m.radius).enabled(!self.signing_in);
                }
                Some(Err(e)) if !self.info_loading => {
                    let text = ink.fit(&format!("获取账号信息失败: {e}"), m.small, (card.w as i32 - 2 * pad) as f32);
                    ink.text(frame, side + pad, card.y + (row_h - (m.small * 1.25) as i32) / 2, &text, m.small, theme.muted);
                    widgets::button(&mut ink, frame, &theme, &m, left, "重试", ButtonStyle::Secondary);
                    cx.hits.add(HIT_RETRY, left).rounded(m.radius);
                }
                _ => {
                    ink.text(frame, side + pad, card.y + (row_h - (m.body * 1.25) as i32) / 2, "正在获取账号信息…", m.body, theme.muted);
                    widgets::button(&mut ink, frame, &theme, &m, left, "每日签到", ButtonStyle::Disabled);
                }
            }
        }
        y = card.bottom() + m.margin as i32 / 3;

        // 入口列表: 自适应压缩行高 (不低于 touch), 仍放不下时带分页确保「退出」可见
        let all_rows = rows(logged_in);
        let avail = (tabs_top - y).max(1);
        let fits_without_pager = all_rows.len() as i32 * m.touch as i32 <= avail;
        let (list_bottom, entry_h, per_page, pages) = if fits_without_pager {
            let eh = (avail / all_rows.len() as i32).min((m.touch as f32 * 1.12) as i32).max(m.touch as i32);
            (tabs_top, eh, all_rows.len(), 1usize)
        } else {
            let lb = tabs_top - m.pager_h() as i32;
            let eh = (m.touch as f32 * 1.05) as i32;
            let per = ((lb - y) / eh).max(1) as usize;
            (lb, eh, per, all_rows.len().div_ceil(per).max(1))
        };
        self.list_page = self.list_page.min(pages - 1);
        let (unread, unread_dm) = self.info.as_ref().and_then(|r| r.as_ref().ok()).map_or((0, 0), |i| (i.unread_notifications, i.unread_direct_messages));
        for (row_idx, (i, row)) in all_rows.iter().copied().enumerate().skip(self.list_page * per_page).take(per_page).enumerate() {
            if y + entry_h > list_bottom {
                break;
            }
            let meta = match (row, crate::update::available()) {
                (Row::Notifications, _) if unread > 0 => format!("{unread} 条未读"),
                (Row::DirectMessages, _) if unread_dm > 0 => format!("{unread_dm} 条未读"),
                (Row::About, Some(v)) => format!("有新版本 {v}"),
                (Row::About, None) => env!("CARGO_PKG_VERSION").to_string(),
                _ => String::new(),
            };
            let _ = row_idx;
            let r = Rect::new(0, y, cx.width, entry_h as u32);
            widgets::list_row(&mut ink, frame, &theme, &m, r, row.label(), "", &meta);
            cx.hits.add(HitId(ROW_BASE + i as u32), r);
            y += entry_h;
        }
        if pages > 1 {
            let pr = Rect::new(0, list_bottom, cx.width, m.pager_h());
            widgets::pager(&mut ink, frame, cx.hits, &theme, &m, pr, self.list_page, pages, HIT_PREV, HIT_NEXT);
        }

        match self.dialog {
            Some(Dialog::About) => {
                let version = format!("KinNovel {} (Rust)", env!("CARGO_PKG_VERSION"));
                let update = match (&self.update_check, crate::update::available()) {
                    (Some(None), _) => Some("正在检查更新…".to_string()),
                    (_, Some(v)) => Some(format!("有新版本 {v}")),
                    (Some(Some(Err(e))), None) => Some(format!("检查失败: {e}")),
                    (Some(Some(Ok(_))), None) => Some("已是最新版本".to_string()),
                    (None, None) => None,
                };
                let mut lines = vec![version.as_str(), "轻书架 Kindle 客户端", "显示: FBInk (GPL-3.0)", crate::update::PROJECT_PAGE];
                lines.extend(update.as_deref());
                let checking = matches!(self.update_check, Some(None));
                let buttons: &[(&str, HitId, ButtonStyle)] = if cx.app.net().is_some() && crate::update::available().is_some() {
                    // 有新版本: 进更新页下载安装
                    &[("好", HIT_DIALOG_CLOSE, ButtonStyle::Secondary), ("更新", HIT_OPEN_UPDATE, ButtonStyle::Primary)]
                } else if cx.app.net().is_some() {
                    &[("检查更新", HIT_CHECK_UPDATE, if checking { ButtonStyle::Disabled } else { ButtonStyle::Secondary }), ("好", HIT_DIALOG_CLOSE, ButtonStyle::Primary)]
                } else {
                    &[("好", HIT_DIALOG_CLOSE, ButtonStyle::Primary)]
                };
                widgets::dialog(&mut ink, frame, cx.hits, &theme, &m, "关于", &lines, buttons);
            }
            Some(Dialog::Logout) => {
                widgets::dialog(
                    &mut ink,
                    frame,
                    cx.hits,
                    &theme,
                    &m,
                    "退出登录？",
                    &["本机保存的账号会被删除", "书架和阅读进度仍保存在服务器上"],
                    &[("取消", HIT_DIALOG_CLOSE, ButtonStyle::Secondary), ("退出登录", HIT_DIALOG_LOGOUT, ButtonStyle::Primary)],
                );
            }
            Some(Dialog::Exit) => {
                widgets::dialog(&mut ink, frame, cx.hits, &theme, &m, "退出 KinNovel？", &["阅读进度已保存"], &[("取消", HIT_DIALOG_CLOSE, ButtonStyle::Secondary), ("退出", HIT_DIALOG_EXIT, ButtonStyle::Primary)]);
            }
            None => {}
        }

        if let Some(text) = &self.toast {
            widgets::toast(&mut ink, frame, &theme, &m, text, tabs_top - m.margin as i32 / 2);
        }
    }

    fn enter(&mut self, cx: &mut Cx<KinNovel>, returning: bool) {
        if !logged_in(cx) {
            return;
        }
        if returning {
            if let Some(info) = &cx.app.my_info {
                self.info = Some(Ok(info.clone()));
            } else {
                self.info = None;
            }
        }
        if self.info.is_none() && !self.info_loading {
            // 先显示上次的信息 (切换标签页时不再闪一下「正在获取」), 后台刷新
            self.info = cx.app.my_info.clone().map(Ok);
            self.load_info(cx);
        }
    }

    fn on_message(&mut self, cx: &mut Cx<KinNovel>, msg: Box<dyn Any + Send>) {
        let msg = match msg.downcast::<InfoLoaded>() {
            Ok(loaded) => {
                self.info_loading = false;
                match loaded.0 {
                    Ok(info) => {
                        cx.app.my_info = Some(info.clone());
                        self.info = Some(Ok(info));
                    }
                    // 刷新失败但有旧信息: 继续显示旧的
                    Err(_) if self.info.as_ref().is_some_and(|i| i.is_ok()) => {}
                    Err(e) => self.info = Some(Err(e)),
                }
                cx.request_redraw(RefreshHint::Ui);
                return;
            }
            Err(other) => other,
        };
        let msg = match msg.downcast::<UpdateChecked>() {
            Ok(done) => {
                self.update_check = Some(Some(done.0));
                cx.request_redraw(RefreshHint::Ui);
                return;
            }
            Err(other) => other,
        };
        if let Ok(done) = msg.downcast::<SignInDone>() {
            self.signing_in = false;
            match done.0 {
                Ok(()) => {
                    self.show_toast(cx, "签到成功");
                    self.load_info(cx);
                }
                Err(e) => self.show_toast(cx, format!("签到失败: {e}")),
            }
            cx.request_redraw(RefreshHint::Ui);
        }
    }

    fn on_timer(&mut self, cx: &mut Cx<KinNovel>, token: u32) {
        if token == TOAST_TOKEN && self.toast.take().is_some() {
            cx.request_redraw(RefreshHint::Ui);
        }
    }

    fn on_input(&mut self, cx: &mut Cx<KinNovel>, event: &InputEvent) -> Transition<KinNovel> {
        let InputEvent::Gesture(g) = event else { return Transition::None };
        if g.kind != GestureKind::Tap {
            return Transition::None;
        }
        let Some(hit) = cx.hits.at(Point { x: g.start.0, y: g.start.1 }) else { return Transition::None };
        if self.dialog.is_some() {
            match hit {
                HIT_DIALOG_EXIT => return Transition::Exit,
                HIT_DIALOG_LOGOUT => {
                    cx.app.forget_account();
                    self.dialog = None;
                    self.info = None;
                    self.show_toast(cx, "已退出登录");
                    cx.request_ui_redraw(RefreshHint::Clean);
                }
                HIT_CHECK_UPDATE if !matches!(self.update_check, Some(None)) => {
                    self.update_check = Some(None);
                    let (paths, net) = (cx.app.paths.clone(), cx.app.net());
                    cx.spawn(move || UpdateChecked(crate::update::check_now(&paths, net.as_ref())));
                    cx.request_redraw(RefreshHint::Ui);
                }
                HIT_OPEN_UPDATE => {
                    self.dialog = None;
                    return Transition::Push(Box::new(super::update::UpdatePage::new(super::update::Origin::App)));
                }
                HIT_DIALOG_CLOSE => {
                    self.dialog = None;
                    // 普通 UI 恢复弹窗下的内容。
                    cx.request_ui_redraw(RefreshHint::Clean);
                }
                _ => {}
            }
            return Transition::None;
        }
        if let Some(t) = super::tab_transition(hit, Tab::Me) {
            return t;
        }
        match hit {
            HitId(id) if id >= ROW_BASE => match rows(logged_in(cx)).get((id - ROW_BASE) as usize) {
                Some(Row::Settings) => return Transition::Push(Box::new(super::settings::SettingsPage::default())),
                Some(Row::Stats) => return Transition::Push(Box::new(super::stats::StatsPage::default())),
                Some(Row::Storage) => return Transition::Push(Box::new(super::storage::StoragePage::default())),
                Some(Row::Notifications) => return Transition::Push(Box::new(super::notify::NotificationsPage::new())),
                Some(Row::DirectMessages) => return Transition::Push(Box::new(super::dm::DmListPage::new())),
                Some(Row::Forum) => return Transition::Push(Box::new(super::forum::ForumPage::new())),
                Some(Row::Announcements) => return Transition::Push(Box::new(super::announce::AnnouncementsPage::new())),
                Some(Row::Shop) => return Transition::Push(Box::new(super::shop::ShopPage::new())),
                Some(&row @ (Row::About | Row::Exit)) => {
                    self.dialog = Some(if row == Row::About { Dialog::About } else { Dialog::Exit });
                    cx.request_redraw(RefreshHint::Ui);
                }
                None => {}
            },
            HIT_PREV => {
                self.list_page = self.list_page.saturating_sub(1);
                cx.request_redraw(RefreshHint::Ui);
            }
            HIT_NEXT => {
                self.list_page += 1;
                cx.request_redraw(RefreshHint::Ui);
            }
            HIT_ACCOUNT_DETAIL => return Transition::Push(Box::new(super::checkin::CheckInPage::new())),
            HIT_LOGIN => return Transition::Push(Box::new(super::login::LoginPage::new())),
            HIT_LOGOUT => {
                self.dialog = Some(Dialog::Logout);
                cx.request_redraw(RefreshHint::Ui);
            }
            HIT_RETRY => {
                self.load_info(cx);
                cx.request_redraw(RefreshHint::Ui);
            }
            HIT_SIGN_IN => {
                if matches!(&self.info, Some(Ok(info)) if info.today_signed) {
                    return Transition::Push(Box::new(super::checkin::CheckInPage::new()));
                }
                if !self.signing_in {
                    self.signing_in = true;
                    let net = cx.app.net();
                    cx.spawn(move || SignInDone(api::sign_in(net.as_ref())));
                    cx.request_redraw(RefreshHint::Ui);
                }
            }
            _ => {}
        }
        Transition::None
    }
}
