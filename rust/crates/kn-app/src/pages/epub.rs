//! 官方 EPUB 整本下载: 目录选择器 + 确认扣费 + 流式写入 `作者-书名（含卷数）.epub`。
//! 从书籍详情页压栈进入 (`BookDetailPage`)。

use std::any::Any;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use kn_platform::{GestureKind, InputEvent};
use kn_render::{Bitmap, Point, Rect};
use kn_ui::keyboard::{EditorEvent, TextEditor};
use kn_ui::widgets::{self, ButtonStyle, Ink};
use kn_ui::{Cx, HitId, Page, PageId, RefreshHint, Transition};

use crate::api::{self, MyInfo};
use crate::KinNovel;

const HIT_BACK: HitId = HitId(1);
const HIT_PREV: HitId = HitId(2);
const HIT_NEXT: HitId = HitId(3);
const HIT_UP_DIR: HitId = HitId(4);
const HIT_DEFAULT_DIR: HitId = HitId(5);
const HIT_STORAGE_ROOT: HitId = HitId(6);
const HIT_NEW_DIR: HitId = HitId(7);
const HIT_DOWNLOAD: HitId = HitId(8);
const HIT_CONFIRM_DL: HitId = HitId(9);
const HIT_CANCEL_DIALOG: HitId = HitId(10);
const HIT_CANCEL_TRANSFER: HitId = HitId(11);
const HIT_DONE_BACK: HitId = HitId(12);
const DIR_BASE: u32 = 1000;
const EDITOR_BASE: u32 = 5000;
const TOAST_TOKEN: u32 = 1;
const KINDLE_DOCS: &str = "/mnt/us/documents";
const KINDLE_ROOT: &str = "/mnt/us";

enum DlState {
    Idle,
    Confirm,
    InsufficientCoin(i64),
    Downloading { received: usize, total: Option<usize>, cancel: Arc<AtomicBool> },
    Done(PathBuf),
    Error(String),
}

struct Progress(usize, Option<usize>);
struct Finished(Result<PathBuf, String>);
struct BalanceLoaded(Result<MyInfo, String>);

/// 清理文件名成分 (作者 / 书名): 去掉控制字符、路径分隔与文件系统非法字符、首尾空白与末尾点号。
fn sanitize_component(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .filter(|&c| !c.is_control())
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            _ => c,
        })
        .collect();
    cleaned.trim().trim_end_matches(['.', ' ']).to_string()
}

/// 生成「作者-书名（含卷数）.epub」文件名; `Book.Title` 已含卷数。
pub fn epub_filename(author: &str, title: &str) -> String {
    let author = sanitize_component(author);
    let title = sanitize_component(title);
    let mut stem = match (author.is_empty(), title.is_empty()) {
        (false, false) => format!("{author}-{title}"),
        (true, false) => title,
        (false, true) => author,
        (true, true) => "book".to_string(),
    };
    if stem.len() > 180 {
        let mut end = 180;
        while !stem.is_char_boundary(end) {
            end -= 1;
        }
        stem.truncate(end);
        stem = stem.trim_end_matches(['.', ' ', '-']).to_string();
        if stem.is_empty() {
            stem = "book".to_string();
        }
    }
    format!("{stem}.epub")
}

fn default_dir(config: &crate::store::Config, paths: &crate::store::Paths) -> PathBuf {
    let saved = config.string("epub_dir", "");
    if !saved.is_empty() && Path::new(&saved).is_dir() {
        return PathBuf::from(saved);
    }
    if Path::new(KINDLE_DOCS).is_dir() {
        return PathBuf::from(KINDLE_DOCS);
    }
    paths.app_dir.join("downloads")
}

fn list_subdirs(dir: &Path) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = rd
        .flatten()
        .filter_map(|e| {
            let ft = e.file_type().ok()?;
            if !ft.is_dir() {
                return None;
            }
            let name = e.file_name().to_str()?.to_string();
            if name.starts_with('.') {
                return None;
            }
            Some(name)
        })
        .collect();
    names.sort_by_key(|a| a.to_lowercase());
    names
}

pub struct EpubDownloadPage {
    book_id: i64,
    cost: i64,
    filename: String,
    dir: PathBuf,
    subdirs: Vec<String>,
    page: usize,
    state: DlState,
    balance: Option<i64>,
    toast: Option<String>,
}

impl EpubDownloadPage {
    pub fn new(book_id: i64, author: String, title: String, cost: i64) -> Self {
        EpubDownloadPage {
            book_id,
            cost,
            filename: epub_filename(&author, &title),
            dir: PathBuf::new(),
            subdirs: Vec::new(),
            page: 0,
            state: DlState::Idle,
            balance: None,
            toast: None,
        }
    }

    fn reload_dir(&mut self, dir: PathBuf) {
        self.dir = dir;
        self.subdirs = list_subdirs(&self.dir);
        self.page = 0;
    }

    fn show_toast(&mut self, cx: &mut Cx<KinNovel>, text: impl Into<String>) {
        self.toast = Some(text.into());
        cx.after(std::time::Duration::from_secs(2), TOAST_TOKEN);
        cx.request_redraw(RefreshHint::Ui);
    }

    fn dest_path(&self) -> PathBuf {
        self.dir.join(&self.filename)
    }

    fn start_download(&mut self, cx: &mut Cx<KinNovel>) {
        if api::fake_mode() {
            let dest = self.dest_path();
            self.state = DlState::Done(dest);
            cx.request_ui_redraw(RefreshHint::Clean);
            return;
        }
        let Some(net) = cx.app.net() else {
            self.state = DlState::Error("离线模式无法下载".into());
            cx.request_ui_redraw(RefreshHint::Clean);
            return;
        };
        let dest = self.dest_path();
        cx.app.config.set("epub_dir", serde_json::Value::String(self.dir.display().to_string()));
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_bg = cancel.clone();
        let poster = cx.page_poster();
        let book_id = self.book_id;
        let cost = self.cost;
        self.state = DlState::Downloading { received: 0, total: None, cancel };
        let spawned = std::thread::Builder::new().name("kn-epub".into()).spawn(move || {
            let mut last_post = Instant::now();
            let result = net.download_book_epub(book_id, &dest, &mut |received, total| {
                if cancel_bg.load(Ordering::Relaxed) {
                    return false;
                }
                if last_post.elapsed().as_millis() >= 350 {
                    last_post = Instant::now();
                    poster.post(Progress(received, total));
                }
                true
            });
            match result {
                Ok(()) => {
                    if cost > 0 {
                        let _ = net.refresh_user();
                    }
                    poster.post(Finished(Ok(dest)));
                }
                Err(e) => poster.post(Finished(Err(e.to_string()))),
            }
        });
        if let Err(e) = spawned {
            self.state = DlState::Error(format!("无法启动下载: {e}"));
        }
        cx.request_ui_redraw(RefreshHint::Clean);
    }
}

impl Page<KinNovel> for EpubDownloadPage {
    fn id(&self) -> PageId {
        PageId(202)
    }

    fn enter(&mut self, cx: &mut Cx<KinNovel>, returning: bool) {
        if !returning || self.dir.as_os_str().is_empty() {
            let dir = default_dir(&cx.app.config, &cx.app.paths);
            if !dir.exists() {
                let _ = std::fs::create_dir_all(&dir);
            }
            self.reload_dir(dir);
        } else {
            self.subdirs = list_subdirs(&self.dir);
        }
        if let Some(info) = &cx.app.my_info {
            self.balance = Some(info.coin);
        } else if self.cost > 0 {
            let net = cx.app.net();
            cx.spawn_droppable(move || BalanceLoaded(api::load_my_info(net.as_ref())));
        }
    }

    fn on_message(&mut self, cx: &mut Cx<KinNovel>, msg: Box<dyn Any + Send>) {
        let msg = match msg.downcast::<BalanceLoaded>() {
            Ok(b) => {
                if let Ok(info) = b.0 {
                    self.balance = Some(info.coin);
                    cx.app.my_info = Some(info);
                    cx.request_redraw(RefreshHint::Ui);
                }
                return;
            }
            Err(other) => other,
        };
        let msg = match msg.downcast::<Progress>() {
            Ok(p) => {
                if let DlState::Downloading { received, total, .. } = &mut self.state {
                    *received = p.0;
                    *total = p.1;
                    cx.request_redraw(RefreshHint::Ui);
                }
                return;
            }
            Err(other) => other,
        };
        if let Ok(done) = msg.downcast::<Finished>() {
            match done.0 {
                Ok(path) => {
                    if self.cost > 0 {
                        cx.app.my_info = None;
                    }
                    self.state = DlState::Done(path);
                }
                Err(e) => self.state = DlState::Error(e),
            }
            cx.request_ui_redraw(RefreshHint::Clean);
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
        let bar = widgets::header(&mut ink, frame, &theme, &m, "下载 EPUB", &super::status_text(), true, false);
        cx.hits.add(HIT_BACK, Rect::new(0, 0, bar.h, bar.h)).no_feedback();

        let side = m.margin as i32;
        let gap = side / 3;
        let card_top = bar.bottom() + gap;
        let line_h = (m.small * 1.45) as i32;
        let card_h = (line_h * 3 + side) as u32;
        let card = Rect::new(side, card_top, cx.width - 2 * m.margin, card_h);
        widgets::card(frame, &theme, &m, card);

        let pad = side / 2;
        let tw = (card.w as i32 - 2 * pad) as f32;
        let mut cy = card.y + pad;
        let f_line = ink.fit(&format!("文件: {}", self.filename), m.small, tw);
        ink.text(frame, card.x + pad, cy, &f_line, m.small, theme.foreground);
        cy += line_h;
        let d_line = ink.fit(&format!("目录: {}", self.dir.display()), m.small, tw);
        ink.text(frame, card.x + pad, cy, &d_line, m.small, theme.muted);
        cy += line_h;
        let cost_line = match (self.cost, self.balance) {
            (0, _) => "免费下载".to_string(),
            (c, Some(b)) if b < c => format!("需要 {c} 金币 · 当前余额 {b}（余额不足）"),
            (c, Some(b)) => format!("消耗 {c} 金币 · 当前余额 {b}（2 小时内重复下载不再扣费）"),
            (c, None) => format!("消耗 {c} 金币（2 小时内重复下载不再扣费）"),
        };
        let cost_fit = ink.fit(&cost_line, m.tiny, tw);
        ink.text(frame, card.x + pad, cy, &cost_fit, m.tiny, theme.muted);

        // 目录工具栏
        let tools_y = card.bottom() + gap;
        let has_kindle = Path::new(KINDLE_ROOT).is_dir();
        let cols = if has_kindle { 4 } else { 3 };
        let col_w = ((cx.width as i32 - 2 * side - gap * (cols - 1)) / cols) as u32;
        let mut bx = side;
        let up_rect = Rect::new(bx, tools_y, col_w, m.touch);
        let can_up = self.dir.parent().is_some();
        widgets::button(&mut ink, frame, &theme, &m, up_rect, "↑ 上一级", if can_up { ButtonStyle::Secondary } else { ButtonStyle::Disabled });
        cx.hits.add(HIT_UP_DIR, up_rect).rounded(m.radius).enabled(can_up);
        bx += col_w as i32 + gap;

        let def_label = if Path::new(KINDLE_DOCS).is_dir() { "documents" } else { "默认目录" };
        let def_rect = Rect::new(bx, tools_y, col_w, m.touch);
        widgets::button(&mut ink, frame, &theme, &m, def_rect, def_label, ButtonStyle::Secondary);
        cx.hits.add(HIT_DEFAULT_DIR, def_rect).rounded(m.radius);
        bx += col_w as i32 + gap;

        if has_kindle {
            let root_rect = Rect::new(bx, tools_y, col_w, m.touch);
            widgets::button(&mut ink, frame, &theme, &m, root_rect, "存储根", ButtonStyle::Secondary);
            cx.hits.add(HIT_STORAGE_ROOT, root_rect).rounded(m.radius);
            bx += col_w as i32 + gap;
        }
        let new_rect = Rect::new(bx, tools_y, col_w, m.touch);
        widgets::button(&mut ink, frame, &theme, &m, new_rect, "＋ 新建", ButtonStyle::Secondary);
        cx.hits.add(HIT_NEW_DIR, new_rect).rounded(m.radius);

        let list_top = tools_y + m.touch as i32 + gap;
        let btn_y = cx.height as i32 - m.touch as i32 - side / 2;
        let dl_rect = Rect::new(side, btn_y, cx.width - 2 * m.margin, m.touch);
        let dl_label = if self.cost > 0 { format!("下载到当前目录 · {} 金币", self.cost) } else { "下载到当前目录".to_string() };
        let idle = matches!(self.state, DlState::Idle);
        widgets::button(&mut ink, frame, &theme, &m, dl_rect, &dl_label, if idle { ButtonStyle::Primary } else { ButtonStyle::Disabled });
        cx.hits.add(HIT_DOWNLOAD, dl_rect).rounded(m.radius).enabled(idle);

        let list_bottom = btn_y - m.pager_h() as i32 - gap / 2;
        let row_h = m.row_h();
        frame.fill_rect(Rect::new(side, list_top, cx.width - 2 * m.margin, 1), theme.mid);
        if self.subdirs.is_empty() {
            let area = Rect::new(0, list_top, cx.width, (list_bottom - list_top).max(0) as u32);
            widgets::state_message(&mut ink, frame, cx.hits, &theme, &m, area, "当前目录下没有子文件夹", None);
        } else {
            let per = ((list_bottom - list_top) / row_h as i32).max(1) as usize;
            let pages = self.subdirs.len().div_ceil(per).max(1);
            self.page = self.page.min(pages - 1);
            for (row, name) in self.subdirs.iter().skip(self.page * per).take(per).enumerate() {
                let r = Rect::new(0, list_top + row as i32 * row_h as i32, cx.width, row_h);
                widgets::list_row(&mut ink, frame, &theme, &m, r, &format!("📁 {name}"), "", "进入 ›");
                cx.hits.add(HitId(DIR_BASE + (self.page * per + row) as u32), r);
            }
            if pages > 1 {
                let pr = Rect::new(0, list_bottom, cx.width, m.pager_h());
                widgets::pager(&mut ink, frame, cx.hits, &theme, &m, pr, self.page, pages, HIT_PREV, HIT_NEXT);
            }
        }

        match &self.state {
            DlState::Idle => {}
            DlState::Confirm => {
                let exists = self.dest_path().exists();
                let c_line = if self.cost > 0 {
                    format!("将消耗 {} 金币（2 小时内重复下载不再扣费）", self.cost)
                } else {
                    "免费下载整本 EPUB".to_string()
                };
                let f_line = format!("文件: {}", self.filename);
                let mut lines: Vec<&str> = vec![&f_line, &c_line];
                if exists {
                    lines.push("目标目录已有同名文件，继续将覆盖");
                }
                widgets::dialog(&mut ink, frame, cx.hits, &theme, &m, "确认下载 EPUB？", &lines, &[("取消", HIT_CANCEL_DIALOG, ButtonStyle::Secondary), ("确认下载", HIT_CONFIRM_DL, ButtonStyle::Primary)]);
            }
            DlState::InsufficientCoin(bal) => {
                let msg = format!("需要 {} 金币，当前余额 {bal} 枚。", self.cost);
                widgets::dialog(&mut ink, frame, cx.hits, &theme, &m, "金币不足", &[&msg], &[("好", HIT_CANCEL_DIALOG, ButtonStyle::Primary)]);
            }
            DlState::Downloading { received, total, .. } => {
                let size_mb = format!("{:.2} MB", *received as f64 / 1048576.0);
                let line = match total {
                    Some(t) if *t > 0 => format!("已下载 {size_mb} / {:.2} MB", *t as f64 / 1048576.0),
                    _ => format!("已下载 {size_mb}…"),
                };
                widgets::dialog(&mut ink, frame, cx.hits, &theme, &m, "正在下载 EPUB", &[&self.filename, &line], &[("取消", HIT_CANCEL_TRANSFER, ButtonStyle::Secondary)]);
            }
            DlState::Done(path) => {
                let p_line = path.display().to_string();
                widgets::dialog(&mut ink, frame, cx.hits, &theme, &m, "下载完成", &[&p_line], &[("留在此页", HIT_CANCEL_DIALOG, ButtonStyle::Secondary), ("完成", HIT_DONE_BACK, ButtonStyle::Primary)]);
            }
            DlState::Error(e) => {
                widgets::dialog(&mut ink, frame, cx.hits, &theme, &m, "下载失败", &[e.as_str()], &[("确定", HIT_CANCEL_DIALOG, ButtonStyle::Primary)]);
            }
        }

        if let Some(text) = &self.toast {
            widgets::toast(&mut ink, frame, &theme, &m, text, btn_y - side / 2);
        }
    }

    fn on_input(&mut self, cx: &mut Cx<KinNovel>, event: &InputEvent) -> Transition<KinNovel> {
        let InputEvent::Gesture(g) = event else { return Transition::None };
        if !matches!(self.state, DlState::Idle) {
            if g.kind != GestureKind::Tap {
                return Transition::None;
            }
            let Some(hit) = cx.hits.at(Point { x: g.start.0, y: g.start.1 }) else { return Transition::None };
            match (&self.state, hit) {
                (DlState::Confirm, HIT_CONFIRM_DL) => self.start_download(cx),
                (DlState::Downloading { cancel, .. }, HIT_CANCEL_TRANSFER) => {
                    cancel.store(true, Ordering::Relaxed);
                    self.state = DlState::Idle;
                    cx.request_ui_redraw(RefreshHint::Clean);
                }
                (DlState::Done(_), HIT_DONE_BACK) => return Transition::Back,
                (_, HIT_CANCEL_DIALOG) => {
                    self.state = DlState::Idle;
                    cx.request_ui_redraw(RefreshHint::Clean);
                }
                _ => {}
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
            HIT_UP_DIR => {
                if let Some(parent) = self.dir.parent().map(Path::to_path_buf) {
                    self.reload_dir(parent);
                    cx.request_redraw(RefreshHint::Ui);
                }
                Transition::None
            }
            HIT_DEFAULT_DIR => {
                let dir = if Path::new(KINDLE_DOCS).is_dir() { PathBuf::from(KINDLE_DOCS) } else { cx.app.paths.app_dir.join("downloads") };
                let _ = std::fs::create_dir_all(&dir);
                self.reload_dir(dir);
                cx.request_redraw(RefreshHint::Ui);
                Transition::None
            }
            HIT_STORAGE_ROOT => {
                self.reload_dir(PathBuf::from(KINDLE_ROOT));
                cx.request_redraw(RefreshHint::Ui);
                Transition::None
            }
            HIT_NEW_DIR => Transition::Push(Box::new(NewDirPage::new(self.dir.clone()))),
            HIT_PREV => {
                self.turn(cx, -1);
                Transition::None
            }
            HIT_NEXT => {
                self.turn(cx, 1);
                Transition::None
            }
            HIT_DOWNLOAD => {
                if self.cost > 0 {
                    if let Some(bal) = self.balance.filter(|&b| b < self.cost) {
                        self.state = DlState::InsufficientCoin(bal);
                        cx.request_redraw(RefreshHint::Ui);
                        return Transition::None;
                    }
                }
                if self.cost > 0 || self.dest_path().exists() {
                    self.state = DlState::Confirm;
                    cx.request_redraw(RefreshHint::Ui);
                } else {
                    self.start_download(cx);
                }
                Transition::None
            }
            HitId(id) if id >= DIR_BASE => {
                let idx = (id - DIR_BASE) as usize;
                if let Some(name) = self.subdirs.get(idx).cloned() {
                    let next = self.dir.join(name);
                    self.reload_dir(next);
                    cx.request_redraw(RefreshHint::Ui);
                } else {
                    self.show_toast(cx, "目录无效");
                }
                Transition::None
            }
            _ => Transition::None,
        }
    }
}

impl EpubDownloadPage {
    fn turn(&mut self, cx: &mut Cx<KinNovel>, delta: isize) {
        let m = cx.app.metrics;
        let side = m.margin as i32;
        let gap = side / 3;
        let line_h = (m.small * 1.45) as i32;
        let card_bottom = m.header_h() as i32 + gap + line_h * 3 + side;
        let list_top = card_bottom + gap + m.touch as i32 + gap;
        let list_bottom = cx.height as i32 - m.touch as i32 - side / 2 - m.pager_h() as i32 - gap / 2;
        let per = ((list_bottom - list_top) / m.row_h() as i32).max(1) as usize;
        let pages = self.subdirs.len().div_ceil(per).max(1);
        let next = (self.page as isize + delta).clamp(0, pages as isize - 1) as usize;
        if next != self.page {
            self.page = next;
            cx.request_redraw(RefreshHint::Ui);
        }
    }
}

struct NewDirPage {
    parent: PathBuf,
    editor: TextEditor,
    error: Option<String>,
    done: bool,
}

impl NewDirPage {
    fn new(parent: PathBuf) -> Self {
        NewDirPage { parent, editor: TextEditor::new(EDITOR_BASE, ""), error: None, done: false }
    }

    fn create(&mut self, cx: &mut Cx<KinNovel>) {
        self.editor.finish();
        let name = sanitize_component(&self.editor.text());
        if name.is_empty() || name.starts_with('.') {
            self.error = Some("请输入有效的文件夹名称".into());
            cx.request_redraw(RefreshHint::Ui);
            return;
        }
        let target = self.parent.join(&name);
        if let Err(e) = std::fs::create_dir_all(&target) {
            self.error = Some(format!("创建失败: {e}"));
            cx.request_redraw(RefreshHint::Ui);
            return;
        }
        self.done = true;
    }
}

impl Page<KinNovel> for NewDirPage {
    fn id(&self) -> PageId {
        PageId(203)
    }

    fn take_transition(&mut self) -> Transition<KinNovel> {
        if std::mem::take(&mut self.done) { Transition::Back } else { Transition::None }
    }

    fn render(&mut self, cx: &mut Cx<KinNovel>, frame: &mut Bitmap) {
        let (theme, m) = (cx.theme, cx.app.metrics);
        let chain = cx.app.ui_fonts.clone();
        let mut ink = Ink { fonts: &*cx.fonts, glyphs: &mut *cx.glyphs, chain: &chain };
        let bar = widgets::header(&mut ink, frame, &theme, &m, "新建保存目录", &super::status_text(), true, false);
        cx.hits.add(HIT_BACK, Rect::new(0, 0, bar.h, bar.h)).no_feedback();
        let side = m.margin as i32;
        let mut y = bar.bottom() + side;
        let parent_line = ink.fit(&format!("位置: {}", self.parent.display()), m.body, (cx.width - 2 * m.margin) as f32);
        ink.text(frame, side, y, &parent_line, m.body, theme.muted);
        y += (m.body * 1.8) as i32;
        if let Some(err) = &self.error {
            let err = ink.fit(err, m.body, (cx.width - 2 * m.margin) as f32);
            ink.text(frame, side, y, &err, m.body, theme.foreground);
        }
        let kb_h = TextEditor::height(&m);
        let kb = Rect::new(0, cx.height as i32 - kb_h as i32, cx.width, kb_h);
        self.editor.render(&mut ink, frame, cx.hits, &theme, &m, kb, "文件夹名称", "创建");
    }

    fn on_input(&mut self, cx: &mut Cx<KinNovel>, event: &InputEvent) -> Transition<KinNovel> {
        let InputEvent::Gesture(g) = event else { return Transition::None };
        if g.kind == GestureKind::Down {
            return Transition::None;
        }
        let hit = cx.hits.at(Point { x: g.start.0, y: g.start.1 });
        if let Some(hit) = hit.filter(|h| self.editor.owns(*h)) {
            match self.editor.on_gesture(hit, g.kind) {
                EditorEvent::None => {}
                EditorEvent::Edited => cx.request_redraw(RefreshHint::Ui),
                EditorEvent::Submit => self.create(cx),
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

    #[test]
    fn epub_filename_formats_author_and_title_safely() {
        assert_eq!(epub_filename("渡航", "我的青春恋爱物语果然有问题 14"), "渡航-我的青春恋爱物语果然有问题 14.epub");
        assert_eq!(epub_filename("", "未名小说 第1卷"), "未名小说 第1卷.epub");
        assert_eq!(epub_filename("A/B:C*?", "Vol<1>|\"2\""), "A_B_C__-Vol_1___2_.epub");
        assert_eq!(epub_filename("作.", "书名... "), "作-书名.epub");
        let long = epub_filename("作者", &"字".repeat(120));
        assert!(long.ends_with(".epub") && long.len() <= 185);
    }

    #[test]
    fn list_subdirs_skips_hidden_and_files() {
        let root = std::env::temp_dir().join(format!("kn_epub_dir_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Beta")).unwrap();
        std::fs::create_dir_all(root.join("alpha")).unwrap();
        std::fs::create_dir_all(root.join(".hidden")).unwrap();
        std::fs::write(root.join("a.epub"), b"x").unwrap();
        assert_eq!(list_subdirs(&root), vec!["alpha".to_string(), "Beta".to_string()]);
        let _ = std::fs::remove_dir_all(&root);
    }
}
