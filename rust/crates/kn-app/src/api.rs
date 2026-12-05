//! 发现 / 历史 / 书架 / 书籍详情用到的响应解析与加载函数。
//!
//! 容错解析: 缺字段用默认值, 绝不 panic (字段来自 `serde_json::Value`, 服务器可能变化)。
//! 对照 Python: `bin/src/kinnovel/pages/{shelf,history,browse,rank,book,account}.py`,
//! `bin/src/kinnovel/api.py` 的 `dict_items` / `novel_items` / `_novel_data` 等助手。
//!
//! Fixture 模式: 设置环境变量 `KN_FAKE_DIR` 时, 每个 `load_*` 函数改为读取
//! `<KN_FAKE_DIR>/<name>.json` 而不访问网络 (主机预览、测试用)。

use std::path::PathBuf;

use kn_net::Client;
use serde_json::{json, Value};

fn fake_dir() -> Option<PathBuf> {
    std::env::var_os("KN_FAKE_DIR").map(PathBuf::from)
}

/// 是否处于 fixture 模式 (页面用它判断"离线但有数据可读"与"真离线"的区别)。
pub fn fake_mode() -> bool {
    fake_dir().is_some()
}

/// fixture 模式下的图片: `fixture:<相对路径>` 读 `<KN_FAKE_DIR>/<相对路径>` (封面、漫画页面)。
pub fn fixture_file(url: &str) -> Option<Vec<u8>> {
    let rel = url.strip_prefix("fixture:")?;
    if rel.contains("..") {
        return None;
    }
    std::fs::read(fake_dir()?.join(rel)).ok()
}

fn load_fake(name: &str) -> Result<Value, String> {
    let dir = fake_dir().ok_or_else(|| "fixture 模式未开启".to_string())?;
    let path = dir.join(format!("{name}.json"));
    let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))
}

// ---------------------------------------------------------------------------
// 基础取值助手
// ---------------------------------------------------------------------------

fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.get(key)
}

fn str_of(v: &Value, key: &str) -> String {
    get(v, key).and_then(Value::as_str).unwrap_or("").to_string()
}

fn i64_of(v: &Value, key: &str) -> i64 {
    get(v, key).and_then(|x| x.as_i64().or_else(|| x.as_f64().map(|f| f as i64)).or_else(|| x.as_str().and_then(|s| s.parse().ok()))).unwrap_or(0)
}

fn bool_of(v: &Value, key: &str) -> bool {
    get(v, key).and_then(Value::as_bool).unwrap_or(false)
}

fn obj_of<'a>(v: &'a Value, key: &str) -> &'a Value {
    static NULL: Value = Value::Null;
    get(v, key).unwrap_or(&NULL)
}

/// 书目条目的 `Category: {ShortName, Name, Color}` → 角标文字 (简称优先, 缩略图很窄)。
fn category_label(v: &Value) -> String {
    let c = obj_of(v, "Category");
    let short = str_of(c, "ShortName");
    if short.is_empty() { str_of(c, "Name") } else { short }
}

fn arr_of<'a>(v: &'a Value, key: &str) -> Vec<&'a Value> {
    get(v, key).and_then(Value::as_array).map(|a| a.iter().collect()).unwrap_or_default()
}

/// 把 "2024-01-02T03:04:05" / "2024-01-02 03:04:05" 之类的时间字符串截成 "2024-01-02"
/// 之外的部分一并显示用不到, 列表行里只需要日期。空输入原样返回空串。
fn date_part(s: &str) -> String {
    let s = s.trim();
    match s.get(..10) {
        Some(date) if s.as_bytes()[4] == b'-' => date.to_string(),
        _ => s.to_string(),
    }
}

// ---------------------------------------------------------------------------
// 类型
// ---------------------------------------------------------------------------

/// 书目列表项 (最新/排行/分类/书架/历史都用这个), 对照 `GetBookList` 等接口的条目字段。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BookItem {
    pub id: i64,
    pub title: String,
    pub author: String,
    pub cover: String,
    /// "YYYY-MM-DD" 或原始字符串; 空表示未知
    pub last_update: String,
    pub last_chapter: String,
    pub views: i64,
    pub favorite: i64,
    /// 漫画 (`Type: "Comic"`; 漫画列表接口的条目一律是漫画)
    pub comic: bool,
    /// 漫画列表条目的 `Count` (话数); 其它接口为 0
    pub count: i64,
    /// 封面角标 (网页 BookCard): 分类简称 (`Category.ShortName`, 没有时用 `Name`); 空 = 不显示
    pub category: String,
    /// 阅读等级 `Level` / 书籍内部等级 `InteriorLevel`; 0 = 无
    pub level: i64,
    pub interior_level: i64,
}

impl BookItem {
    pub fn parse(v: &Value) -> BookItem {
        let id = i64_of(v, "Id");
        let title = str_of(v, "Title");
        crate::sleep::note_cover(id, &str_of(v, "Cover"));
        BookItem {
            id,
            title: if title.is_empty() { format!("书籍 #{id}") } else { title },
            author: str_of(v, "UserName"),
            cover: str_of(v, "Cover"),
            last_update: date_part(&str_of(v, "LastUpdatedAt")),
            last_chapter: str_of(v, "LastUpdatedChapter"),
            views: i64_of(v, "Views"),
            favorite: i64_of(v, "Favorite"),
            comic: is_kind(v, "comic"),
            count: i64_of(v, "Count"),
            category: category_label(v),
            level: i64_of(v, "Level"),
            interior_level: i64_of(v, "InteriorLevel"),
        }
    }

    /// 漫画列表条目 (`GetComicList` / `GetBookListByIds{Type: Comic}`):
    /// `{Id, Title, Cover, Count, LastUpdatedAt}`, 按系列聚合, `Id` 是系列里的一本。
    pub fn parse_comic(v: &Value) -> BookItem {
        BookItem { comic: true, ..BookItem::parse(v) }
    }

    /// 书名前的小框: 分类简称 · Level N (网页 BookCard 的封面角标; 有书籍内部等级时显示它, 与网页一致)。
    pub fn badge(&self) -> String {
        let level = if self.interior_level > 0 { self.interior_level } else { self.level };
        match (self.category.is_empty(), level > 0) {
            (false, true) => format!("{} · Level {level}", self.category),
            (false, false) => self.category.clone(),
            (true, true) => format!("Level {level}"),
            (true, false) => String::new(),
        }
    }

    /// 列表行的副标题: 漫画显示话数, 小说显示作者 (没有作者时显示最新章节)。
    pub fn subtitle(&self) -> String {
        if self.comic {
            return if self.count > 0 { format!("漫画 · {} 话", self.count) } else { "漫画".to_string() };
        }
        if self.author.is_empty() { self.last_chapter.clone() } else { self.author.clone() }
    }

    pub fn list_from(items: &[Value]) -> Vec<BookItem> {
        items.iter().map(BookItem::parse).collect()
    }
}

/// 分页列表响应: `{Data, Page, TotalPages}` 或裸数组 (对照 `browse.py` `_response_parts`)。
#[derive(Clone, Debug, Default)]
pub struct ListPage {
    pub items: Vec<BookItem>,
    pub page: i64,
    pub total_pages: i64,
}

fn parse_list_page(v: &Value, requested_page: i64) -> ListPage {
    parse_list_page_with(v, requested_page, BookItem::parse)
}

fn parse_list_page_with(v: &Value, requested_page: i64, parse: fn(&Value) -> BookItem) -> ListPage {
    match v {
        Value::Object(_) => {
            let data = arr_of(v, "Data");
            let data = if data.is_empty() { arr_of(v, "data") } else { data };
            let page = {
                let p = i64_of(v, "Page");
                if p > 0 { p } else { requested_page.max(1) }
            };
            let total = {
                let t = i64_of(v, "TotalPages");
                if t > 0 { t } else { page }
            };
            ListPage { items: data.into_iter().map(parse).collect(), page: page.max(1), total_pages: total.max(1) }
        }
        Value::Array(items) => ListPage { items: items.iter().map(parse).collect(), page: requested_page.max(1), total_pages: requested_page.max(1) },
        _ => ListPage { items: Vec::new(), page: requested_page.max(1), total_pages: requested_page.max(1) },
    }
}

/// 分类 (对照 `GetBookCategories`)。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Category {
    pub id: i64,
    pub name: String,
}

fn parse_categories(v: &Value) -> Vec<Category> {
    let items = match v {
        Value::Object(_) => arr_of(v, "Data"),
        Value::Array(items) => items.iter().collect(),
        _ => Vec::new(),
    };
    items
        .into_iter()
        .map(|c| Category { id: i64_of(c, "Id"), name: { let n = str_of(c, "Name"); if n.is_empty() { "未命名".to_string() } else { n } } })
        .collect()
}

/// 章节目录项 (对照 `(Book).Chapters`)。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChapterRef {
    pub id: i64,
    pub sort_num: i64,
    pub title: String,
    /// 漫画: 本话图片数 (`PageCount`); 小说为 0
    pub page_count: i64,
}

/// 书籍详情 (对照 `GetBookInfo` 的 `Book` + `Series`/`SeriesTitle` + `ReadPosition`)。
#[derive(Clone, Debug, Default)]
pub struct BookInfo {
    pub book: BookItem,
    pub intro: String,
    pub tags: Vec<String>,
    pub series_name: String,
    pub chapters: Vec<ChapterRef>,
    /// 服务器记录的阅读位置所在章节 id (0 = 无)
    pub read_position_chapter_id: i64,
    /// 漫画 (`Book.Type == "Comic"`): 章节是 "话", 用漫画阅读页打开
    pub is_comic: bool,
    /// 同系列的书 (`Series`: `{Id, Title, Cover}`), 漫画详情用它列出其它卷
    pub series_books: Vec<BookItem>,
    pub can_download: bool,
    pub download_cost: i64,
}

impl BookInfo {
    pub fn parse(v: &Value) -> BookInfo {
        let book_v = obj_of(v, "Book");
        let id = i64_of(book_v, "Id");
        let title = str_of(book_v, "Title");
        crate::sleep::note_cover(id, &str_of(book_v, "Cover"));
        let classification = obj_of(obj_of(book_v, "Extra"), "classification");
        let author = {
            let a = str_of(book_v, "Author");
            if !a.is_empty() { a } else { str_of(classification, "author") }
        };
        let book = BookItem {
            id,
            title: if title.is_empty() { format!("书籍 #{id}") } else { title },
            author,
            cover: str_of(book_v, "Cover"),
            last_update: date_part(&str_of(book_v, "LastUpdatedAt")),
            last_chapter: str_of(book_v, "LastUpdatedChapter"),
            views: i64_of(book_v, "Views"),
            favorite: i64_of(book_v, "Favorite"),
            comic: is_kind(book_v, "comic"),
            count: 0,
            category: category_label(book_v),
            level: i64_of(book_v, "Level"),
            interior_level: i64_of(book_v, "InteriorLevel"),
        };
        let tags = arr_of(classification, "tags").into_iter().filter_map(Value::as_str).map(str::to_string).collect();
        let mut series_name = str_of(v, "SeriesTitle");
        if series_name.is_empty() {
            series_name = str_of(classification, "series_name_cn");
        }
        if series_name.is_empty() {
            series_name = str_of(classification, "series_name");
        }
        let chapters = arr_of(book_v, "Chapters")
            .into_iter()
            .enumerate()
            .map(|(i, c)| {
                let sort_num = i64_of(c, "SortNum");
                ChapterRef {
                    id: i64_of(c, "Id"),
                    sort_num: if sort_num > 0 { sort_num } else { i as i64 + 1 },
                    title: str_of(c, "Title"),
                    page_count: i64_of(c, "PageCount"),
                }
            })
            .collect();
        let is_comic = book.comic;
        let series_books = arr_of(v, "Series").into_iter().map(|s| BookItem { comic: is_comic, ..BookItem::parse(s) }).filter(|b| b.id > 0).collect();
        BookInfo {
            book,
            intro: html_to_paragraphs(&str_of(book_v, "Introduction")).join("\n"),
            tags,
            series_name,
            chapters,
            read_position_chapter_id: i64_of(obj_of(v, "ReadPosition"), "ChapterId"),
            is_comic,
            series_books,
            can_download: bool_of(book_v, "CanDownload"),
            download_cost: i64_of(book_v, "DownloadCost").max(0),
        }
    }
}

/// 本地日期 "YYYY-MM-DD" (对照 `pages::relative_time` 的日期计算)。
fn today_date_string() -> String {
    let now = crate::store::unix_now();
    let day = (now + crate::tz::local_utc_offset_secs(now)).div_euclid(86_400);
    let z = day + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}")
}

/// 当前用户 (对照 `GetMyInfo` / `User.Growth`)。
#[derive(Clone, Debug, Default)]
pub struct MyInfo {
    pub user_name: String,
    pub level: i64,
    pub coin: i64,
    pub exp: i64,
    pub comic_quota: i64,
    pub comic_quota_today: i64,
    pub current_level_exp: i64,
    pub next_level_exp: Option<i64>,
    pub sign_streak: i64,
    pub today_signed: bool,
    pub unread_notifications: i64,
    pub unread_direct_messages: i64,
}

impl MyInfo {
    pub fn parse(v: &Value) -> MyInfo {
        let growth = obj_of(v, "Growth");
        let today_signed = bool_of(growth, "TodaySigned")
            || {
                let text = {
                    let a = str_of(growth, "LastSignAt");
                    if !a.is_empty() { a } else { str_of(growth, "LastSignTime") }
                };
                date_part(&text) == today_date_string()
            };
        MyInfo {
            user_name: { let n = str_of(v, "UserName"); if n.is_empty() { "未知用户".to_string() } else { n } },
            level: i64_of(v, "Level"),
            coin: i64_of(growth, "Coin"),
            exp: i64_of(growth, "Exp"),
            comic_quota: i64_of(growth, "ComicQuota"),
            comic_quota_today: i64_of(growth, "ComicQuotaToday"),
            current_level_exp: i64_of(growth, "CurrentLevelExp"),
            next_level_exp: get(growth, "NextLevelExp").and_then(Value::as_i64),
            sign_streak: i64_of(growth, "SignStreak"),
            today_signed,
            unread_notifications: i64_of(v, "UnreadNotificationCount").max(0),
            unread_direct_messages: i64_of(v, "UnreadDirectMessageCount").max(0),
        }
    }
}

// ---------------------------------------------------------------------------
// 书架 (折叠文件夹嵌套: 只取顶层未被折叠的书籍, 对照 `shelf.py` 的 `shelf_book_id` / `is_folder`)
// ---------------------------------------------------------------------------

fn is_kind(item: &Value, kind: &str) -> bool {
    let value = get(item, "type").or_else(|| get(item, "Type"));
    value.and_then(Value::as_str).is_some_and(|s| s.trim().eq_ignore_ascii_case(kind))
}

fn index_key(item: &Value) -> i64 {
    i64_of(item, "index")
}

// ---------------------------------------------------------------------------
// 加载函数 (fixture 优先, 否则走 `net`; `net` 为 None 时离线返回错误)
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// 书架的文件夹层级与写回 (对照 Python `pages/shelf.py` / `pages/book.py::_set_shelf`)
//
// 书架是一张表: 条目 `{id, type: NOVEL|COMIC|FOLDER, index, parents: [文件夹 id...], title?, updateAt?}`,
// 条目所在的文件夹 = parents 的最后一个。`SaveBookShelf` 整表覆盖, 所以每次写之前都重新拉取最新的表,
// 只改目标条目, 其余条目 (含不认识的字段) 原样写回。
// ---------------------------------------------------------------------------

/// 书架筛选 (对照网页版 `pages/MyShelf/List.vue`): 全部 / 只看小说 / 只看漫画。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShelfFilter {
    #[default]
    All,
    Novel,
    Comic,
}

impl ShelfFilter {
    pub const ALL: [ShelfFilter; 3] = [ShelfFilter::All, ShelfFilter::Novel, ShelfFilter::Comic];

    pub fn label(self) -> &'static str {
        match self {
            ShelfFilter::All => "全部",
            ShelfFilter::Novel => "小说",
            ShelfFilter::Comic => "漫画",
        }
    }
}

/// 书架当前层的一项。
#[derive(Clone, Debug, PartialEq)]
pub enum ShelfEntry {
    Folder { id: String, title: String, count: usize },
    Book(BookItem),
}

/// 云端书架: 原始条目 + 书籍元数据。
#[derive(Clone, Debug, Default)]
pub struct ShelfData {
    pub raw: Vec<Value>,
    pub books: std::collections::HashMap<i64, BookItem>,
}

fn shelf_items(envelope: &Value) -> Vec<Value> {
    match envelope {
        Value::Object(_) => {
            let d = arr_of(envelope, "data");
            if d.is_empty() { arr_of(envelope, "Data") } else { d }
        }
        Value::Array(items) => items.iter().collect(),
        _ => Vec::new(),
    }
    .into_iter()
    .cloned()
    .collect()
}

/// 文件夹 id 是 nanoid 字符串 (也容忍数字)。
fn folder_id(item: &Value) -> Option<String> {
    is_kind(item, "folder").then(|| match get(item, "id") {
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
        None => String::new(),
    })
}

fn shelf_book_id(item: &Value) -> Option<i64> {
    if !item.is_object() || is_kind(item, "folder") {
        return None;
    }
    Some(i64_of(item, "id").max(i64_of(item, "Id"))).filter(|&id| id > 0)
}

fn last_parent(item: &Value) -> Option<String> {
    let parents = arr_of(item, "parents");
    parents.last().map(|p| match p {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    })
}

impl ShelfData {
    /// 某一层 (None = 根) 的条目, 按 index 排序; 元数据缺失的书跳过。
    /// 传 `Novel`/`Comic` 时递归隐藏不含该类型书籍的空文件夹, 文件夹计数也只算符合条件的直属项。
    pub fn level(&self, folder: Option<&str>, filter: ShelfFilter) -> Vec<ShelfEntry> {
        let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        let mut active_folders: std::collections::HashSet<String> = std::collections::HashSet::new();
        let matches_book = |it: &Value| -> bool {
            let Some(id) = shelf_book_id(it) else { return false };
            match filter {
                ShelfFilter::All => true,
                ShelfFilter::Novel => self.books.get(&id).is_some_and(|b| !b.comic),
                ShelfFilter::Comic => self.books.get(&id).is_some_and(|b| b.comic),
            }
        };
        if filter == ShelfFilter::All {
            for it in &self.raw {
                if let Some(p) = last_parent(it) {
                    *counts.entry(p).or_default() += 1;
                }
            }
        } else {
            for it in &self.raw {
                if matches_book(it) {
                    let parents = parents_of(it);
                    if let Some(p) = parents.last() {
                        *counts.entry(p.clone()).or_default() += 1;
                    }
                    active_folders.extend(parents);
                }
            }
            for it in &self.raw {
                if let Some(id) = folder_id(it) {
                    if active_folders.contains(&id) {
                        if let Some(p) = last_parent(it) {
                            *counts.entry(p).or_default() += 1;
                        }
                    }
                }
            }
        }
        let mut items: Vec<&Value> = self.raw.iter().filter(|it| it.is_object() && last_parent(it).as_deref() == folder).collect();
        items.sort_by_key(|it| index_key(it));
        let mut seen = std::collections::HashSet::new();
        items
            .into_iter()
            .filter_map(|it| match folder_id(it) {
                Some(id) => {
                    if filter != ShelfFilter::All && !active_folders.contains(&id) {
                        return None;
                    }
                    let count = counts.get(&id).copied().unwrap_or(0);
                    let title = str_of(it, "title");
                    Some(ShelfEntry::Folder { title: if title.is_empty() { "文件夹".into() } else { title }, id, count })
                }
                None => {
                    let id = shelf_book_id(it)?;
                    let book = self.books.get(&id)?;
                    if matches!(filter, ShelfFilter::Novel) && book.comic {
                        return None;
                    }
                    if matches!(filter, ShelfFilter::Comic) && !book.comic {
                        return None;
                    }
                    seen.insert(id).then(|| ShelfEntry::Book(book.clone()))
                }
            })
            .collect()
    }

    pub fn folder_title(&self, id: &str) -> String {
        self.raw
            .iter()
            .find(|it| folder_id(it).as_deref() == Some(id))
            .map(|it| str_of(it, "title"))
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| "文件夹".into())
    }

    pub fn has_folder(&self, id: &str) -> bool {
        self.raw.iter().any(|it| folder_id(it).as_deref() == Some(id))
    }

    /// 全部文件夹, 深度优先 (同层按 index), 选择"移动到"的目标用。
    pub fn folder_tree(&self) -> Vec<FolderNode> {
        fn walk(raw: &[Value], parent: Option<&str>, out: &mut Vec<FolderNode>, depth: usize) {
            let mut level: Vec<&Value> = raw.iter().filter(|it| folder_id(it).is_some() && last_parent(it).as_deref() == parent).collect();
            level.sort_by_key(|it| index_key(it));
            for it in level {
                let id = folder_id(it).unwrap_or_default();
                // 防御性: 数据里的环或过深的层级
                if depth > 16 || out.iter().any(|n| n.id == id) {
                    continue;
                }
                let mut path = parents_of(it);
                path.push(id.clone());
                let title = str_of(it, "title");
                out.push(FolderNode { id: id.clone(), title: if title.is_empty() { "文件夹".into() } else { title }, path });
                walk(raw, Some(&id), out, depth + 1);
            }
        }
        let mut out = Vec::new();
        walk(&self.raw, None, &mut out, 0);
        out
    }

    /// 某一项现在所在的文件夹路径。
    pub fn parents_of(&self, what: &ShelfRef) -> Vec<String> {
        self.raw.iter().find(|it| what.matches(it)).map(parents_of).unwrap_or_default()
    }
}

/// fixture 模式下的书架写回 (只在内存里, 预览用)。
static FAKE_SHELF: std::sync::Mutex<Option<Value>> = std::sync::Mutex::new(None);

fn fetch_shelf(net: Option<&Client>) -> Result<Value, String> {
    if fake_mode() {
        if let Some(v) = FAKE_SHELF.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            return Ok(v);
        }
        return load_fake("book_shelf");
    }
    let net = net.ok_or("离线，无法加载")?;
    crate::net::ensure_login(net)?;
    net.get_book_shelf().map_err(|e| e.to_string())
}

fn edit_shelf(net: Option<&Client>, edit: impl FnOnce(Vec<Value>) -> Result<Vec<Value>, String>) -> Result<(), String> {
    forget_shelf();
    let result = if fake_mode() {
        // fixture 同样覆盖整个读改写, 不能只锁各自的读/写。
        let mut shelf = FAKE_SHELF.lock().unwrap_or_else(|e| e.into_inner());
        let current = shelf.clone().map(Ok).unwrap_or_else(|| load_fake("book_shelf"));
        current.and_then(|current| edit(shelf_items(&current))).map(|items| *shelf = Some(json!({"data": items})))
    } else {
        (|| {
            let net = net.ok_or("离线，无法保存")?;
            crate::net::ensure_login(net)?;
            // 格式版本与 Python 版 / 网页版一致。
            net.update_book_shelf("20260921", |current| edit(shelf_items(&current))
                .map(Value::Array).map_err(kn_net::NetError::protocol)).map_err(|e| e.to_string())
        })()
    };
    forget_shelf();
    result
}

/// 书目元数据缓存多久: 进入书架时只给缓存里没有 (或过期) 的书请求 `GetBookListByIds`。
const BOOK_META_TTL: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// 书架的内存缓存 (进程内, 不落盘)。
#[derive(Default)]
struct ShelfCache {
    /// 书 id → (取到的时间, 元数据; None = 请求过但服务器没返回, 例如已下架)
    books: std::collections::HashMap<i64, (std::time::Instant, Option<BookItem>)>,
    /// 最近一次加载成功的书架与时间 (从别的页面返回书架时短时间内直接复用)
    last: Option<(std::time::Instant, ShelfData)>,
    /// 每次写回 / 换账号加一: 写回之前发出的加载不能再记成「最近一次」
    generation: u64,
}

type CacheLock = std::sync::Mutex<ShelfCache>;

fn shelf_cache() -> &'static CacheLock {
    static CACHE: std::sync::OnceLock<CacheLock> = std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn lock_cache(cache: &CacheLock) -> std::sync::MutexGuard<'_, ShelfCache> {
    cache.lock().unwrap_or_else(|e| e.into_inner())
}

/// 书架改过 (写回、登录、退出登录): 下次进入书架重新拉取。书目元数据不受影响, 照样复用。
pub fn forget_shelf() {
    forget_shelf_in(shelf_cache());
}

fn forget_shelf_in(cache: &CacheLock) {
    let mut c = lock_cache(cache);
    c.last = None;
    c.generation += 1;
}

/// 不到 `max_age` 之前加载过、之后没写回过的书架。
pub fn recent_shelf(max_age: std::time::Duration) -> Option<ShelfData> {
    recent_shelf_in(shelf_cache(), std::time::Instant::now(), max_age)
}

fn recent_shelf_in(cache: &CacheLock, now: std::time::Instant, max_age: std::time::Duration) -> Option<ShelfData> {
    let c = lock_cache(cache);
    c.last.as_ref().filter(|(at, _)| now.saturating_duration_since(*at) < max_age).map(|(_, data)| data.clone())
}

/// 云端书架 (含文件夹)。每次都拉 `GetBookShelf`; 书籍元数据只请求缓存里没有 (或过期) 的。
pub fn load_shelf(net: Option<&Client>) -> Result<ShelfData, String> {
    load_shelf_in(shelf_cache(), std::time::Instant::now(), || fetch_shelf(net), |ids| load_books_by_ids_any(net, ids))
}

/// [`load_shelf`] 的实现 (缓存与两个请求由调用方给出, 测试用)。请求期间不持有锁。
fn load_shelf_in(
    cache: &CacheLock,
    now: std::time::Instant,
    fetch: impl FnOnce() -> Result<Value, String>,
    fetch_books: impl FnOnce(&[i64]) -> Result<Vec<BookItem>, String>,
) -> Result<ShelfData, String> {
    let generation = lock_cache(cache).generation;
    let raw = shelf_items(&fetch()?);
    let ids: Vec<i64> = {
        let mut seen = std::collections::HashSet::new();
        raw.iter().filter_map(shelf_book_id).filter(|id| seen.insert(*id)).collect()
    };
    let fresh = |at: &std::time::Instant| now.saturating_duration_since(*at) < BOOK_META_TTL;
    let missing: Vec<i64> = {
        let c = lock_cache(cache);
        ids.iter().copied().filter(|id| !c.books.get(id).is_some_and(|(at, _)| fresh(at))).collect()
    };
    let fetched = if missing.is_empty() { Vec::new() } else { fetch_books(&missing)? };
    let mut c = lock_cache(cache);
    c.books.retain(|_, (at, _)| fresh(at));
    for id in &missing {
        c.books.insert(*id, (now, None));
    }
    for b in fetched {
        c.books.insert(b.id, (now, Some(b)));
    }
    let mut books = std::collections::HashMap::new();
    for id in &ids {
        if let Some((_, Some(b))) = c.books.get(id) {
            // 缓存里的书这次没有重新解析: 补记封面地址 (休眠封面用, 那边的表会淘汰旧项)
            crate::sleep::note_cover(b.id, &b.cover);
            books.insert(*id, b.clone());
        }
    }
    let data = ShelfData { raw, books };
    if c.generation == generation {
        c.last = Some((now, data.clone()));
    }
    Ok(data)
}

/// "2026-10-11T03:40:00.000Z" (UTC)
fn iso_now() -> String {
    let now = crate::store::unix_now();
    let (y, m, d) = crate::stats::civil_from_days(now.div_euclid(86_400));
    let s = now.rem_euclid(86_400);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.000Z", s / 3600, s / 60 % 60, s % 60)
}

/// 移出一本书 (网页版 removeFromShelf: 之后每层重新编号)。
fn without_book(items: Vec<Value>, book_id: i64) -> Vec<Value> {
    squeezed(items.into_iter().filter(|it| shelf_book_id(it) != Some(book_id)).collect())
}

/// 加入一本书 (网页版 addToShelf: 排在最外层第一个, 最外层其余条目的 index 都加 1)。
fn with_book(mut items: Vec<Value>, book_id: i64, comic: bool, now: &str) -> Vec<Value> {
    if !items.iter().any(|it| shelf_book_id(it) == Some(book_id)) {
        for it in &mut items {
            if parents_of(it).is_empty() {
                let i = index_key(it);
                set_index(it, i + 1);
            }
        }
        let kind = if comic { "COMIC" } else { "NOVEL" };
        items.insert(0, json!({"id": book_id, "type": kind, "parents": [], "index": 0, "updateAt": now}));
    }
    items
}

/// 删除文件夹 (网页版 deleteFolder): 去掉文件夹条目, 并把它从其余条目的 parents 里拿掉;
/// 直接放在里面的条目接到上一层末尾, 更深的层级关系不变; 之后每层重新编号。
fn without_folder(items: Vec<Value>, id: &str) -> Vec<Value> {
    let Some(parent) = items.iter().find(|it| folder_id(it).as_deref() == Some(id)).map(parents_of) else { return items };
    let parent_last = parent.last().cloned();
    let mut next = items.iter().filter(|it| last_parent(it) == parent_last).map(index_key).max().unwrap_or(-1) + 1;
    let mut items: Vec<Value> = items.into_iter().filter(|it| folder_id(it).as_deref() != Some(id)).collect();
    for it in &mut items {
        let parents = parents_of(it);
        let Some(depth) = parents.iter().position(|p| p == id) else { continue };
        let direct = depth == parents.len() - 1;
        let rest: Vec<String> = parents.iter().enumerate().filter(|(i, _)| *i != depth).map(|(_, p)| p.clone()).collect();
        set_parents(it, &rest);
        if direct {
            set_index(it, next);
            next += 1;
        }
    }
    squeezed(items)
}

/// 这本书是否在书架上 (书籍详情页的按钮状态)。
pub fn shelf_contains(net: Option<&Client>, book_id: i64) -> Result<bool, String> {
    Ok(shelf_items(&fetch_shelf(net)?).iter().any(|it| shelf_book_id(it) == Some(book_id)))
}

/// 加入/移出书架 (拉取最新的表、只改这一本、整表写回)。返回操作后是否在书架上。
pub fn shelf_set_book(net: Option<&Client>, book_id: i64, comic: bool, on_shelf: bool) -> Result<bool, String> {
    edit_shelf(net, |items| Ok(if on_shelf { with_book(items, book_id, comic, &iso_now()) } else { without_book(items, book_id) }))?;
    Ok(on_shelf)
}

pub fn shelf_delete_folder(net: Option<&Client>, folder: &str) -> Result<(), String> {
    edit_shelf(net, |items| Ok(without_folder(items, folder)))
}

// 新建 / 重命名文件夹、移动条目: 规则照网页版 `stores/shelf.ts` (createFolder / renameFolder / moveItems),
// 写回前和网页版一样把每层的 index 挤压成 0, 1, 2, ...

/// 书架上的一项 (书的 id 是数字, 文件夹的是字符串)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShelfRef {
    Book(i64),
    Folder(String),
}

impl ShelfRef {
    fn matches(&self, item: &Value) -> bool {
        match self {
            ShelfRef::Book(id) => shelf_book_id(item) == Some(*id),
            ShelfRef::Folder(id) => folder_id(item).as_deref() == Some(id.as_str()),
        }
    }
}

/// 网页版根文件夹的显示名, 不能用作文件夹名。
const ROOT_FOLDER_NAME: &str = "根文件夹";

/// 选择移动目标时列出的一个文件夹。
#[derive(Clone, Debug, PartialEq)]
pub struct FolderNode {
    pub id: String,
    pub title: String,
    /// 从根到它自己的完整路径 (= 移进去之后条目的 parents)
    pub path: Vec<String>,
}

fn parents_of(item: &Value) -> Vec<String> {
    arr_of(item, "parents")
        .into_iter()
        .map(|p| match p {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        })
        .collect()
}

fn set_parents(item: &mut Value, parents: &[String]) {
    if let Some(obj) = item.as_object_mut() {
        obj.insert("parents".into(), json!(parents));
    }
}

fn set_index(item: &mut Value, index: i64) {
    if let Some(obj) = item.as_object_mut() {
        obj.insert("index".into(), json!(index));
    }
}

/// 网页版 `squeezeShelfItemIndex`: 按 (index, 层深) 稳定排序后, 每层从 0 重新编号。
fn squeezed(mut items: Vec<Value>) -> Vec<Value> {
    items.sort_by_key(|it| (index_key(it), parents_of(it).len()));
    let mut next: std::collections::HashMap<Option<String>, i64> = std::collections::HashMap::new();
    for it in &mut items {
        let n = next.entry(last_parent(it)).or_insert(0);
        set_index(it, *n);
        *n += 1;
    }
    items
}

/// 文件夹名的校验: 非空、不是 "根文件夹"、同一层没有同名的 (`except` = 重命名时的它自己)。
fn check_folder_name(items: &[Value], name: &str, parents: &[String], except: Option<&str>) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() || name == ROOT_FOLDER_NAME {
        return Err("这个文件夹名不能用".into());
    }
    let clash = items.iter().any(|it| {
        folder_id(it).is_some_and(|id| Some(id.as_str()) != except) && str_of(it, "title") == name && parents_of(it) == parents
    });
    if clash {
        return Err("这一层已有同名文件夹".into());
    }
    Ok(name.to_string())
}

/// 21 位 nanoid 风格的文件夹 id (字母表同 nanoid)。
fn new_folder_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    const ALPHABET: &[u8] = b"useandom-26T198340PX75pxJACKVERYMINDBUSHWOLF_GQZbfghjklqvwyzrict";
    let state = std::collections::hash_map::RandomState::new();
    let mut seed = 0u64;
    (0..21)
        .map(|i| {
            let mut h = state.build_hasher();
            h.write_u64(seed ^ i);
            h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
            seed = h.finish();
            ALPHABET[(seed % 64) as usize] as char
        })
        .collect()
}

/// 在 `parents` 这一层最前面新建文件夹。
fn with_new_folder(mut items: Vec<Value>, parents: &[String], name: &str, id: &str, now: &str) -> Result<Vec<Value>, String> {
    let name = check_folder_name(&items, name, parents, None)?;
    for it in &mut items {
        if parents_of(it) == parents {
            let i = index_key(it);
            set_index(it, i + 1);
        }
    }
    items.insert(0, json!({"index": 0, "type": "FOLDER", "parents": parents, "id": id, "title": name, "updateAt": now}));
    Ok(squeezed(items))
}

fn renamed_folder(mut items: Vec<Value>, id: &str, name: &str) -> Result<Vec<Value>, String> {
    let target = ShelfRef::Folder(id.to_string());
    let parents = items.iter().find(|it| target.matches(it)).map(parents_of).ok_or("文件夹已不存在")?;
    let name = check_folder_name(&items, name, &parents, Some(id))?;
    if let Some(obj) = items.iter_mut().find(|it| target.matches(it)).and_then(Value::as_object_mut) {
        obj.insert("title".into(), json!(name));
    }
    Ok(items)
}

/// 把一项移到 `to` (目标文件夹的完整路径, 空 = 最外层), 排在那一层最前面;
/// 移动文件夹时, 它下面所有条目的路径前缀一起改写。
fn moved(mut items: Vec<Value>, what: &ShelfRef, to: &[String]) -> Result<Vec<Value>, String> {
    let from = items.iter().find(|it| what.matches(it)).map(parents_of).ok_or("条目已不在书架上")?;
    if from == to {
        return Ok(items);
    }
    if let ShelfRef::Folder(id) = what {
        if to.contains(id) {
            return Err("不能把文件夹移到它自己或它的下级里".into());
        }
    }
    for it in &mut items {
        if what.matches(it) {
            set_parents(it, to);
            set_index(it, -1);
        } else if parents_of(it) == to {
            let i = index_key(it);
            set_index(it, i + 1);
        }
    }
    if let ShelfRef::Folder(id) = what {
        for it in &mut items {
            let parents = parents_of(it);
            if let Some(anchor) = parents.iter().position(|p| p == id) {
                let rewritten: Vec<String> = to.iter().cloned().chain(parents[anchor..].iter().cloned()).collect();
                set_parents(it, &rewritten);
            }
        }
    }
    Ok(squeezed(items))
}

/// 新建文件夹, 返回它的 id。
pub fn shelf_create_folder(net: Option<&Client>, parents: &[String], name: &str) -> Result<String, String> {
    let id = new_folder_id();
    edit_shelf(net, |items| with_new_folder(items, parents, name, &id, &iso_now()))?;
    Ok(id)
}

pub fn shelf_rename_folder(net: Option<&Client>, id: &str, name: &str) -> Result<(), String> {
    edit_shelf(net, |items| renamed_folder(items, id, name))
}

fn pinned_top(mut items: Vec<Value>, what: &ShelfRef) -> Result<Vec<Value>, String> {
    let target = items.iter_mut().find(|it| what.matches(it)).ok_or("条目已不在书架上")?;
    set_index(target, -1);
    Ok(squeezed(items))
}

fn moved_many(mut items: Vec<Value>, targets: &[ShelfRef], to: &[String]) -> Result<Vec<Value>, String> {
    for target in targets.iter().rev() {
        items = moved(items, target, to)?;
    }
    Ok(items)
}

fn removed_many(mut items: Vec<Value>, targets: &[ShelfRef]) -> Vec<Value> {
    let book_ids: std::collections::HashSet<i64> = targets.iter().filter_map(|t| match t {
        ShelfRef::Book(id) => Some(*id),
        ShelfRef::Folder(_) => None,
    }).collect();
    if !book_ids.is_empty() {
        items.retain(|it| shelf_book_id(it).is_none_or(|id| !book_ids.contains(&id)));
    }
    for t in targets {
        if let ShelfRef::Folder(id) = t {
            items = without_folder(items, id);
        }
    }
    squeezed(items)
}

pub fn shelf_pin_top(net: Option<&Client>, what: &ShelfRef) -> Result<(), String> {
    edit_shelf(net, |items| pinned_top(items, what))
}

pub fn shelf_move_many(net: Option<&Client>, targets: &[ShelfRef], to: &[String]) -> Result<(), String> {
    edit_shelf(net, |items| moved_many(items, targets, to))
}

pub fn shelf_remove_many(net: Option<&Client>, targets: &[ShelfRef]) -> Result<(), String> {
    edit_shelf(net, |items| Ok(removed_many(items, targets)))
}

/// 阅读历史的全部 id (最新在前, 对照 `GetReadHistory()`): 小说是书 id, 漫画是分卷 (书) id。
#[derive(Clone, Debug, Default)]
pub struct HistoryIds {
    pub novel: Vec<i64>,
    pub comic: Vec<i64>,
}

pub fn load_history_ids(net: Option<&Client>) -> Result<HistoryIds, String> {
    let envelope = if fake_mode() {
        load_fake("read_history")?
    } else {
        let net = net.ok_or("离线，无法加载")?;
        crate::net::ensure_login(net)?;
        net.get_read_history().map_err(|e| e.to_string())?
    };
    let ids = |key: &str| arr_of(&envelope, key).into_iter().filter_map(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))).collect();
    Ok(HistoryIds { novel: ids("Novel"), comic: ids("Comic") })
}

/// 按 id 批量取元数据 (服务器单次最多 24 本, 由 `kn-net` 分块; fixture 模式下按
/// `books_by_ids.json` 里出现的顺序过滤)。只要小说。
pub fn load_books_by_ids(net: Option<&Client>, ids: &[i64]) -> Result<Vec<BookItem>, String> {
    load_by_ids(net, ids, Some("Novel"))
}

/// 同上, 小说与漫画都要 (书架)。
pub fn load_books_by_ids_any(net: Option<&Client>, ids: &[i64]) -> Result<Vec<BookItem>, String> {
    load_by_ids(net, ids, None)
}

fn load_by_ids(net: Option<&Client>, ids: &[i64], book_type: Option<&str>) -> Result<Vec<BookItem>, String> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    if fake_mode() {
        let all = load_fake("books_by_ids")?;
        let by_id: std::collections::HashMap<i64, BookItem> =
            all.as_array().into_iter().flatten().map(BookItem::parse).filter(|b| book_type.is_none() || !b.comic).map(|b| (b.id, b)).collect();
        return Ok(ids.iter().filter_map(|id| by_id.get(id).cloned()).collect());
    }
    let net = net.ok_or("离线，无法加载")?;
    let values = net.get_book_list_by_ids_chunked(ids, book_type, 24).map_err(|e| e.to_string())?;
    Ok(BookItem::list_from(&values))
}

/// 漫画阅读历史的一页: 分卷 id -> 按系列聚合的条目 (`GetBookListByIds{Type: Comic}`, 与网页版一致)。
/// 同一系列跨页重复出现由调用方去重。
pub fn load_comic_series_by_ids(net: Option<&Client>, ids: &[i64]) -> Result<Vec<BookItem>, String> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let v = if fake_mode() {
        load_fake("comic_series_by_ids")?
    } else {
        let net = net.ok_or("离线，无法加载")?;
        net.get_book_list_by_ids(&ids[..ids.len().min(24)], Some("Comic")).map_err(|e| e.to_string())?
    };
    Ok(parse_list_page_with(&v, 1, BookItem::parse_comic).items)
}

/// 书目过滤 (设置页的 "忽略日文" / "忽略 AI", 对照 Python `browse.py` / `series.py`)。
#[derive(Clone, Copy, Debug, Default)]
pub struct Filters {
    pub ignore_japanese: bool,
    pub ignore_ai: bool,
}

impl Filters {
    pub fn from_config(config: &crate::store::Config) -> Filters {
        Filters { ignore_japanese: config.bool("ignore_japanese", false), ignore_ai: config.bool("ignore_ai", false) }
    }
}

/// 最新/分类书目 (对照 `GetBookList`): `category_id` 为 `None` 时是"发现·小说"。
pub fn load_book_list(net: Option<&Client>, page: i64, size: i64, category_id: Option<i64>, filters: Filters) -> Result<ListPage, String> {
    load_book_list_ordered(net, page, size, category_id, "latest", filters)
}

pub fn load_book_list_ordered(net: Option<&Client>, page: i64, size: i64, category_id: Option<i64>, order: &str, filters: Filters) -> Result<ListPage, String> {
    let name = match category_id {
        Some(id) => format!("category_{id}_p{page}"),
        None if order == "latest" => format!("latest_p{page}"),
        None => format!("latest_{order}_p{page}"),
    };
    let v = if fake_mode() {
        load_fake(&name).or_else(|_| load_fake(&format!("latest_p{page}")))?
    } else {
        let net = net.ok_or("离线，无法加载")?;
        net.get_book_list(page, size, None, order, filters.ignore_japanese, filters.ignore_ai, category_id).map_err(|e| e.to_string())?
    };
    Ok(parse_list_page(&v, page))
}

/// 按系列聚合浏览的小说条目 (`GetSeriesList`)。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SeriesItem {
    pub name: String,
    pub cover: String,
    pub count: i64,
    pub last_update: String,
}

#[derive(Clone, Debug, Default)]
pub struct SeriesListPage {
    pub items: Vec<SeriesItem>,
    pub page: i64,
    pub total_pages: i64,
}

fn parse_series_list(v: &Value, requested_page: i64) -> SeriesListPage {
    let parse = |it: &Value| {
        let name = str_of(it, "Name");
        SeriesItem {
            name: if name.is_empty() { "未命名系列".to_string() } else { name },
            cover: str_of(it, "Cover"),
            count: i64_of(it, "Count"),
            last_update: date_part(&str_of(it, "LastUpdatedAt")),
        }
    };
    match v {
        Value::Object(_) => {
            let data = arr_of(v, "Data");
            let page = { let p = i64_of(v, "Page"); if p > 0 { p } else { requested_page.max(1) } };
            let total = { let t = i64_of(v, "TotalPages"); if t > 0 { t } else { page } };
            SeriesListPage { items: data.into_iter().map(parse).collect(), page: page.max(1), total_pages: total.max(1) }
        }
        Value::Array(items) => SeriesListPage { items: items.iter().map(parse).collect(), page: requested_page.max(1), total_pages: requested_page.max(1) },
        _ => SeriesListPage { items: Vec::new(), page: requested_page.max(1), total_pages: requested_page.max(1) },
    }
}

pub fn load_series_list(net: Option<&Client>, page: i64, size: i64, order: &str, filters: Filters) -> Result<SeriesListPage, String> {
    let v = if fake_mode() {
        load_fake(&format!("series_list_{order}_p{page}")).or_else(|_| load_fake("series_list_p1"))?
    } else {
        let net = net.ok_or("离线，无法加载")?;
        net.get_series_list(page, size, order, filters.ignore_japanese, filters.ignore_ai, None).map_err(|e| e.to_string())?
    };
    Ok(parse_series_list(&v, page))
}

pub fn clear_read_history(net: Option<&Client>) -> Result<(), String> {
    if fake_mode() {
        return Ok(());
    }
    let net = net.ok_or("离线，无法操作")?;
    crate::net::ensure_login(net)?;
    net.clear_read_history().map_err(|e| e.to_string())?;
    Ok(())
}

/// 排行榜 (日/周/月, 对照 `GetRank`; 一次取全部, 翻页在本地做)。
pub fn load_rank(net: Option<&Client>, days: i64) -> Result<Vec<BookItem>, String> {
    let v = if fake_mode() {
        load_fake(&format!("rank_{days}"))?
    } else {
        let net = net.ok_or("离线，无法加载")?;
        net.get_rank(days).map_err(|e| e.to_string())?
    };
    let items: Vec<&Value> = match &v {
        Value::Object(_) => arr_of(&v, "Data"),
        Value::Array(items) => items.iter().collect(),
        _ => Vec::new(),
    };
    Ok(items.into_iter().map(BookItem::parse).collect())
}

/// 分类列表 (对照 `GetBookCategories`)。
pub fn load_categories(net: Option<&Client>) -> Result<Vec<Category>, String> {
    let v = if fake_mode() {
        load_fake("categories")?
    } else {
        let net = net.ok_or("离线，无法加载")?;
        net.get_book_categories("Novel").map_err(|e| e.to_string())?
    };
    Ok(parse_categories(&v))
}

/// 漫画列表 (发现 · 漫画, 对照网页版 `GetComicList`)。`order`: latest | new | view。
pub fn load_comic_list(net: Option<&Client>, page: i64, size: i64, order: &str) -> Result<ListPage, String> {
    let v = if fake_mode() {
        load_fake(&format!("comic_list_{order}_p{page}"))?
    } else {
        let net = net.ok_or("离线，无法加载")?;
        net.get_comic_list(page, size, order).map_err(|e| e.to_string())?
    };
    Ok(parse_list_page_with(&v, page, BookItem::parse_comic))
}

/// 搜索维度, 对照网页版 `services/book/types.ts` 的 `SearchMode` 与 `components/SearchInput.vue` 的菜单。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchMode {
    /// 标题模糊 (默认, `GetBookList`)
    Fuzzy,
    /// 精确 (标题/作者包含, `GetBookList` + 关键词加引号)
    Exact,
    /// 按书名 (卷标题)
    Title,
    Author,
    /// 按作品名/系列名
    Name,
    /// 按标签 (逗号分隔多个, 同时满足)
    Tags,
}

impl SearchMode {
    pub const ALL: [SearchMode; 6] = [SearchMode::Fuzzy, SearchMode::Exact, SearchMode::Title, SearchMode::Author, SearchMode::Name, SearchMode::Tags];

    /// 网页版 URL / `SearchComicSeries.Mode` 用的值
    pub fn key(self) -> &'static str {
        match self {
            SearchMode::Fuzzy => "fuzzy",
            SearchMode::Exact => "exact",
            SearchMode::Title => "title",
            SearchMode::Author => "author",
            SearchMode::Name => "name",
            SearchMode::Tags => "tags",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SearchMode::Fuzzy => "模糊",
            SearchMode::Exact => "精确",
            SearchMode::Title => "书名",
            SearchMode::Author => "作者",
            SearchMode::Name => "系列",
            SearchMode::Tags => "标签",
        }
    }

    /// 小说搜索的接口名与实际发送的关键词
    fn book_request(self, keywords: &str) -> (&'static str, String) {
        match self {
            SearchMode::Fuzzy => ("GetBookList", keywords.to_string()),
            SearchMode::Exact => ("GetBookList", format!("\"{keywords}\"")),
            SearchMode::Title => ("GetBookListByTitle", keywords.to_string()),
            SearchMode::Author => ("GetBookListByAuthor", keywords.to_string()),
            SearchMode::Name => ("GetBookListByName", keywords.to_string()),
            SearchMode::Tags => ("GetBookListByTags", keywords.to_string()),
        }
    }
}

/// fixture 模式: 先找 `<name>_<mode>_p<page>`, 没有就用 `<name>_p<page>` (关键词不参与)。
fn load_fake_search(name: &str, mode: SearchMode, page: i64) -> Result<Value, String> {
    load_fake(&format!("{name}_{}_p{page}", mode.key())).or_else(|_| load_fake(&format!("{name}_p{page}")))
}

/// 搜索小说 (网页版 `pages/Search.vue` 的 Book 标签)。
pub fn search_books(net: Option<&Client>, keywords: &str, mode: SearchMode, page: i64, size: i64, filters: Filters) -> Result<ListPage, String> {
    let v = if fake_mode() {
        load_fake_search("search", mode, page)?
    } else {
        let net = net.ok_or("离线，无法加载")?;
        let (method, keywords) = mode.book_request(keywords);
        net.search_books(method, &keywords, page, size, filters.ignore_japanese, filters.ignore_ai).map_err(|e| e.to_string())?
    };
    Ok(parse_list_page(&v, page))
}

/// 搜索漫画 (`SearchComicSeries`, 按系列聚合, 条目与漫画列表相同)。
pub fn search_comics(net: Option<&Client>, keywords: &str, mode: SearchMode, page: i64, size: i64, filters: Filters) -> Result<ListPage, String> {
    let v = if fake_mode() {
        load_fake_search("search_comic", mode, page)?
    } else {
        let net = net.ok_or("离线，无法加载")?;
        net.search_comic_series(keywords, mode.key(), page, size, filters.ignore_japanese, filters.ignore_ai).map_err(|e| e.to_string())?
    };
    Ok(parse_list_page_with(&v, page, BookItem::parse_comic))
}

/// `GetComicContent` 的一批 (网页版每批 6 页)。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ComicBatch {
    pub chapter_id: i64,
    pub book_id: i64,
    pub book_name: String,
    pub title: String,
    pub sort_num: i64,
    /// 本话总页数 (与 skip/take 无关)
    pub total: usize,
    /// 本批第一张图在整话中的下标 (0 起)
    pub skip: usize,
    pub images: Vec<String>,
    /// 服务器阅读位置 (章节 id, 1 起的页码); 只有 skip = 0 的请求才带
    pub read_position: Option<(i64, usize)>,
}

impl ComicBatch {
    pub fn parse(v: &Value) -> ComicBatch {
        let ch = obj_of(v, "Chapter");
        let images: Vec<String> = arr_of(ch, "Images").into_iter().map(|u| u.as_str().unwrap_or("").to_string()).collect();
        let skip = i64_of(ch, "Skip").max(0) as usize;
        let total = (i64_of(ch, "Total").max(0) as usize).max(skip + images.len());
        let pos = obj_of(v, "ReadPosition");
        let read_position = (i64_of(pos, "ChapterId") > 0).then(|| (i64_of(pos, "ChapterId"), i64_of(pos, "Position").max(1) as usize));
        ComicBatch {
            chapter_id: i64_of(ch, "Id"),
            book_id: i64_of(ch, "BookId"),
            book_name: str_of(ch, "BookName"),
            title: str_of(ch, "Title"),
            sort_num: i64_of(ch, "SortNum"),
            total,
            skip,
            images,
            read_position,
        }
    }
}

/// 漫画一话的一批图片地址 (阻塞, 后台线程用)。fixture: `comic_content_{cid}_{skip}.json`。
pub fn load_comic_content(net: Option<&Client>, chapter_id: i64, skip: usize, take: usize, priority: i32) -> Result<ComicBatch, String> {
    let v = if fake_mode() {
        load_fake(&format!("comic_content_{chapter_id}_{skip}"))?
    } else {
        let net = net.ok_or("离线，无法加载")?;
        net.get_comic_content(chapter_id, skip as i64, take as i64, priority).map_err(|e| e.to_string())?
    };
    let batch = ComicBatch::parse(&v);
    if batch.chapter_id != 0 && batch.chapter_id != chapter_id {
        return Err("漫画数据与请求的章节不符".into());
    }
    Ok(batch)
}

/// 书籍详情 (对照 `GetBookInfo`)。
pub fn load_book_info(net: Option<&Client>, book_id: i64) -> Result<BookInfo, String> {
    let v = if fake_mode() {
        load_fake(&format!("book_info_{book_id}"))?
    } else {
        let net = net.ok_or("离线，无法加载")?;
        net.get_book_info(book_id).map_err(|e| e.to_string())?
    };
    Ok(BookInfo::parse(&v))
}

/// 当前用户信息 (对照 `GetMyInfo`)。
pub fn load_my_info(net: Option<&Client>) -> Result<MyInfo, String> {
    let v = if fake_mode() {
        load_fake("my_info")?
    } else {
        let net = net.ok_or("离线，无法加载")?;
        crate::net::ensure_login(net)?;
        net.get_my_info().map_err(|e| e.to_string())?
    };
    Ok(MyInfo::parse(&v))
}

/// 签到 (对照 `SignIn`); fixture 模式下直接当作成功, 不落盘任何状态。
pub fn sign_in(net: Option<&Client>) -> Result<(), String> {
    if fake_mode() {
        return Ok(());
    }
    let net = net.ok_or("离线，无法签到")?;
    crate::net::ensure_login(net)?;
    net.sign_in().map_err(|e| e.to_string())?;
    Ok(())
}

/// 签到日历的单日记录 (`GetSignInCalendar` 的 `Days[]`)。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SignInDay {
    pub day: u32,
    pub streak: i64,
    pub reward: i64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SignInCalendar {
    pub year: i32,
    pub month: u32,
    pub days: Vec<SignInDay>,
}

fn parse_sign_in_calendar(v: &Value, year: i32, month: u32) -> SignInCalendar {
    let days = arr_of(v, "Days")
        .into_iter()
        .filter_map(|d| {
            let date = str_of(d, "SignDate");
            let day = date.get(8..10).and_then(|s| s.parse::<u32>().ok())?;
            Some(SignInDay { day, streak: i64_of(d, "Streak"), reward: i64_of(d, "Reward") })
        })
        .collect();
    SignInCalendar {
        year: i64_of(v, "Year").try_into().ok().filter(|&y| y > 0).unwrap_or(year),
        month: i64_of(v, "Month").try_into().ok().filter(|&m| (1..=12).contains(&m)).unwrap_or(month),
        days,
    }
}

pub fn load_sign_in_calendar(net: Option<&Client>, year: i32, month: u32) -> Result<SignInCalendar, String> {
    let v = if fake_mode() {
        load_fake(&format!("sign_in_calendar_{year}_{month}")).or_else(|_| load_fake("sign_in_calendar"))?
    } else {
        let net = net.ok_or("离线，无法加载")?;
        crate::net::ensure_login(net)?;
        net.get_sign_in_calendar(year, month).map_err(|e| e.to_string())?
    };
    Ok(parse_sign_in_calendar(&v, year, month))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MakeupResult {
    pub streak: i64,
    pub owned: i64,
}

pub fn use_sign_makeup_card(net: Option<&Client>, date: &str) -> Result<MakeupResult, String> {
    if fake_mode() {
        return Ok(MakeupResult { streak: 3, owned: 0 });
    }
    let net = net.ok_or("离线，无法补签")?;
    crate::net::ensure_login(net)?;
    let v = net.use_sign_makeup_card(date).map_err(|e| e.to_string())?;
    Ok(MakeupResult { streak: i64_of(&v, "Streak"), owned: i64_of(&v, "Owned") })
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LedgerEntry {
    pub source_label: String,
    pub amount: i64,
    pub balance: i64,
    pub occurred_at: String,
}

#[derive(Clone, Debug, Default)]
pub struct LedgerPage {
    pub items: Vec<LedgerEntry>,
    pub page: i64,
    pub total_pages: i64,
}

fn parse_ledger(v: &Value, requested_page: i64) -> LedgerPage {
    let data = arr_of(v, "Data")
        .into_iter()
        .map(|it| {
            let label = str_of(it, "SourceLabel");
            let source = if label.is_empty() { str_of(it, "Source") } else { label };
            LedgerEntry {
                source_label: if source.is_empty() { "变动".to_string() } else { source },
                amount: i64_of(it, "Amount"),
                balance: i64_of(it, "Balance"),
                occurred_at: date_part(&str_of(it, "OccurredAt")),
            }
        })
        .collect();
    let page = { let p = i64_of(v, "Page"); if p > 0 { p } else { requested_page.max(1) } };
    let total = { let t = i64_of(v, "TotalPages"); if t > 0 { t } else { page } };
    LedgerPage { items: data, page: page.max(1), total_pages: total.max(1) }
}

pub fn load_coin_log(net: Option<&Client>, page: i64, size: i64) -> Result<LedgerPage, String> {
    let v = if fake_mode() {
        load_fake(&format!("coin_log_p{page}"))?
    } else {
        let net = net.ok_or("离线，无法加载")?;
        crate::net::ensure_login(net)?;
        net.get_coin_log(page, size).map_err(|e| e.to_string())?
    };
    Ok(parse_ledger(&v, page))
}

pub fn load_point_log(net: Option<&Client>, page: i64, size: i64) -> Result<LedgerPage, String> {
    let v = if fake_mode() {
        load_fake(&format!("point_log_p{page}"))?
    } else {
        let net = net.ok_or("离线，无法加载")?;
        crate::net::ensure_login(net)?;
        net.get_point_log(page, size).map_err(|e| e.to_string())?
    };
    Ok(parse_ledger(&v, page))
}

// ---------------------------------------------------------------------------
// 公告 (对照 Python `announcements.py`)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Announcement {
    pub id: i64,
    pub title: String,
    pub created_at: String,
}

impl Announcement {
    fn parse(v: &Value) -> Announcement {
        let id = i64_of(v, "Id");
        let title = str_of(v, "Title");
        Announcement { id, title: if title.is_empty() { format!("公告 #{id}") } else { title }, created_at: date_part(&str_of(v, "CreatedAt")) }
    }
}

#[derive(Clone, Debug, Default)]
pub struct AnnouncementListPage {
    pub items: Vec<Announcement>,
    pub page: i64,
    pub total_pages: i64,
}

fn parse_announcement_list(v: &Value, requested_page: i64) -> AnnouncementListPage {
    match v {
        Value::Object(_) => {
            let data = arr_of(v, "Data");
            let page = { let p = i64_of(v, "Page"); if p > 0 { p } else { requested_page.max(1) } };
            let total = { let t = i64_of(v, "TotalPages"); if t > 0 { t } else { page } };
            AnnouncementListPage { items: data.into_iter().map(Announcement::parse).collect(), page: page.max(1), total_pages: total.max(1) }
        }
        Value::Array(items) => AnnouncementListPage { items: items.iter().map(Announcement::parse).collect(), page: requested_page.max(1), total_pages: requested_page.max(1) },
        _ => AnnouncementListPage { items: Vec::new(), page: requested_page.max(1), total_pages: requested_page.max(1) },
    }
}

/// 公告列表 (对照 `GetAnnouncementList`), 公开接口不需要登录。
pub fn load_announcement_list(net: Option<&Client>, page: i64, size: i64) -> Result<AnnouncementListPage, String> {
    let v = if fake_mode() {
        load_fake(&format!("announcements_p{page}"))?
    } else {
        let net = net.ok_or("离线，无法加载")?;
        net.get_announcement_list(page, size).map_err(|e| e.to_string())?
    };
    Ok(parse_announcement_list(&v, page))
}

#[derive(Clone, Debug, Default)]
pub struct AnnouncementDetail {
    #[allow(dead_code)]
    pub id: i64,
    pub title: String,
    pub date: String,
    /// HTML 已剥除标签、按段落切分 (空行分段)。
    pub paragraphs: Vec<String>,
}

/// HTML → 纯文本段落 (公告、简介、评论)。块级标签 (`p`/`div`/`h1`–`h6`/`li`/...) 分段,
/// `<br>` 是段内换行 (结果里的 `\n`); 源码里的换行和缩进按 HTML 规则只算空白, 连续空白合并;
/// `<li>` 前加 "• "; 解码常见实体。服务器的公告正文是 `<div>` + `<b>` + `<br />` 排版的。
fn html_to_paragraphs(html: &str) -> Vec<String> {
    const BLOCKS: &[&str] = &[
        "p", "div", "h1", "h2", "h3", "h4", "h5", "h6", "li", "ul", "ol", "blockquote", "tr", "table", "section", "article", "hr", "pre",
    ];
    let mut text = String::with_capacity(html.len());
    let mut in_tag = false;
    let mut tag = String::new();
    for ch in html.chars() {
        match ch {
            '<' => {
                in_tag = true;
                tag.clear();
            }
            '>' if in_tag => {
                in_tag = false;
                let closing = tag.trim_start().starts_with('/');
                let name: String = tag.trim_start().trim_start_matches('/').chars().take_while(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase();
                if name == "br" {
                    text.push('\n');
                } else if BLOCKS.contains(&name.as_str()) {
                    text.push_str("\n\n");
                    if name == "li" && !closing {
                        text.push_str("• ");
                    }
                }
            }
            _ if in_tag => tag.push(ch),
            '\r' | '\n' | '\t' => text.push(' '),
            _ => text.push(ch),
        }
    }
    let decode = |s: &str| {
        s.replace("&nbsp;", " ").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&apos;", "'").replace("&amp;", "&")
    };
    text.split("\n\n")
        .map(|para| {
            para.split('\n')
                .map(|line| decode(&line.split_whitespace().collect::<Vec<_>>().join(" ")))
                .filter(|line| !line.trim().is_empty())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .filter(|p| !p.is_empty())
        .collect()
}

/// 公告详情 (对照 `GetAnnouncementDetail`)。
pub fn load_announcement_detail(net: Option<&Client>, id: i64) -> Result<AnnouncementDetail, String> {
    let v = if fake_mode() {
        load_fake(&format!("announcement_detail_{id}"))?
    } else {
        let net = net.ok_or("离线，无法加载")?;
        net.get_announcement_detail(id).map_err(|e| e.to_string())?
    };
    let title = str_of(&v, "Title");
    Ok(AnnouncementDetail {
        id: { let i = i64_of(&v, "Id"); if i > 0 { i } else { id } },
        title: if title.is_empty() { format!("公告 #{id}") } else { title },
        date: date_part(&str_of(&v, "CreatedAt")),
        paragraphs: html_to_paragraphs(&str_of(&v, "Content")),
    })
}

// ---------------------------------------------------------------------------
// 消息通知 (对照 Python `account.py` `enter_notifications` 一段)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotificationAction {
    OpenBook(i64),
    OpenAnnouncement(i64),
    OpenCommunityThread { thread_id: i64, reply_id: Option<i64> },
    OpenDirectMessage { peer_id: i64, peer_name: String },
}

fn positive_i64(v: &Value, key: &str) -> Option<i64> {
    Some(i64_of(v, key)).filter(|&n| n > 0)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Notification {
    pub id: i64,
    pub title: String,
    pub body: String,
    pub is_read: bool,
    pub created_at: String,
    pub action: Option<NotificationAction>,
}

impl Notification {
    fn parse(v: &Value) -> Notification {
        let title = str_of(v, "Title");
        let action_obj = obj_of(v, "Action");
        let action_data = obj_of(action_obj, "Data");
        let actor = obj_of(v, "Actor");
        let action = match str_of(action_obj, "Type").as_str() {
            "open_book" => positive_i64(action_data, "book_id").map(NotificationAction::OpenBook),
            "open_announcement" => positive_i64(action_data, "announcement_id").map(NotificationAction::OpenAnnouncement),
            "open_community_thread" => positive_i64(action_data, "thread_id").map(|thread_id| NotificationAction::OpenCommunityThread {
                thread_id,
                reply_id: positive_i64(action_data, "reply_id"),
            }),
            "open_direct_message" => positive_i64(action_data, "peer_user_id")
                .or_else(|| positive_i64(action_data, "user_id"))
                .or_else(|| positive_i64(actor, "Id"))
                .map(|peer_id| {
                    let name = str_of(actor, "UserName");
                    NotificationAction::OpenDirectMessage { peer_id, peer_name: if name.is_empty() { format!("用户 #{peer_id}") } else { name } }
                }),
            _ => None,
        };
        Notification {
            id: i64_of(v, "Id"),
            title: if title.is_empty() { "通知".to_string() } else { title },
            body: str_of(v, "Body"),
            is_read: bool_of(v, "IsRead"),
            created_at: date_part(&str_of(v, "CreatedAt")),
            action,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct NotificationListPage {
    pub items: Vec<Notification>,
    pub page: i64,
    pub total_pages: i64,
}

fn parse_notification_list(v: &Value, requested_page: i64) -> NotificationListPage {
    match v {
        Value::Object(_) => {
            let data = arr_of(v, "Data");
            let page = { let p = i64_of(v, "Page"); if p > 0 { p } else { requested_page.max(1) } };
            let total = { let t = i64_of(v, "TotalPages"); if t > 0 { t } else { page } };
            NotificationListPage { items: data.into_iter().map(Notification::parse).collect(), page: page.max(1), total_pages: total.max(1) }
        }
        Value::Array(items) => NotificationListPage { items: items.iter().map(Notification::parse).collect(), page: requested_page.max(1), total_pages: requested_page.max(1) },
        _ => NotificationListPage { items: Vec::new(), page: requested_page.max(1), total_pages: requested_page.max(1) },
    }
}

/// 消息通知列表 (对照 `GetNotifications`); 需要登录。
pub fn load_notifications(net: Option<&Client>, page: i64, size: i64) -> Result<NotificationListPage, String> {
    let v = if fake_mode() {
        load_fake(&format!("notifications_p{page}"))?
    } else {
        let net = net.ok_or("离线，无法加载")?;
        crate::net::ensure_login(net)?;
        net.get_notifications(page, size).map_err(|e| e.to_string())?
    };
    Ok(parse_notification_list(&v, page))
}

/// 标记通知已读 (对照 `MarkNotifications`); 需要登录。fixture 模式下直接当作成功。
pub fn mark_notifications(net: Option<&Client>, ids: &[i64]) -> Result<(), String> {
    if ids.is_empty() {
        return Ok(());
    }
    if fake_mode() {
        return Ok(());
    }
    let net = net.ok_or("离线，无法操作")?;
    crate::net::ensure_login(net)?;
    net.mark_notifications(ids).map_err(|e| e.to_string())?;
    Ok(())
}

/// 标记全部未读通知已读 (`MarkNotifications { All: true }`), 覆盖未翻到的页。
pub fn mark_all_notifications(net: Option<&Client>) -> Result<(), String> {
    if fake_mode() {
        return Ok(());
    }
    let net = net.ok_or("离线，无法操作")?;
    crate::net::ensure_login(net)?;
    net.mark_all_notifications().map_err(|e| e.to_string())?;
    Ok(())
}

// ---------------------------------------------------------------------------
// 积分商城与我的道具 (对照网页版 `services/shop`)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShopItem {
    pub key: String,
    pub name: String,
    pub description: String,
    pub price: i64,
    pub owned: i64,
}

impl ShopItem {
    fn parse(v: &Value) -> ShopItem {
        let name = str_of(v, "Name");
        let key = str_of(v, "Key");
        ShopItem {
            key: key.clone(),
            name: if name.is_empty() { key } else { name },
            description: str_of(v, "Description"),
            price: i64_of(v, "Price"),
            owned: i64_of(v, "Owned"),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct OwnedItem {
    pub key: String,
    pub name: String,
    pub description: String,
    pub quantity: i64,
    pub usable: bool,
}

impl OwnedItem {
    fn parse(v: &Value) -> OwnedItem {
        let name = str_of(v, "Name");
        let key = str_of(v, "Key");
        OwnedItem {
            key: key.clone(),
            name: if name.is_empty() { key } else { name },
            description: str_of(v, "Description"),
            quantity: i64_of(v, "Quantity"),
            usable: v.get("Usable").and_then(Value::as_bool).unwrap_or(false),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct UseItemResult {
    pub owned: i64,
    pub message: String,
}

#[derive(Clone, Debug, Default)]
pub struct Shop {
    pub coin: i64,
    pub items: Vec<ShopItem>,
}

/// `GetShop` 的响应把 `Items`/`Coin` 放在顶层 (不是 `Data`), 兼容裸数组。
fn parse_shop(v: &Value) -> Shop {
    match v {
        Value::Object(_) => {
            let items = { let a = arr_of(v, "Items"); if a.is_empty() { arr_of(v, "Data") } else { a } };
            Shop { coin: i64_of(v, "Coin"), items: items.into_iter().map(ShopItem::parse).collect() }
        }
        Value::Array(items) => Shop { coin: 0, items: items.iter().map(ShopItem::parse).collect() },
        _ => Shop::default(),
    }
}

fn parse_owned_items(v: &Value) -> Vec<OwnedItem> {
    let items = match v {
        Value::Object(_) => {
            let a = arr_of(v, "Data");
            if a.is_empty() { arr_of(v, "Items") } else { a }
        }
        Value::Array(items) => items.iter().collect(),
        _ => Vec::new(),
    };
    items.into_iter().map(OwnedItem::parse).filter(|it| it.quantity > 0).collect()
}

/// 商城商品 + 当前金币 (对照 `GetShop`); 需要登录。
pub fn load_shop(net: Option<&Client>) -> Result<Shop, String> {
    let v = if fake_mode() {
        load_fake("shop")?
    } else {
        let net = net.ok_or("离线，无法加载")?;
        crate::net::ensure_login(net)?;
        net.get_shop().map_err(|e| e.to_string())?
    };
    Ok(parse_shop(&v))
}

/// 购买商品 (对照 `BuyShopItem`); 需要登录。
pub fn buy_shop_item(net: Option<&Client>, key: &str) -> Result<(), String> {
    if fake_mode() {
        return Ok(());
    }
    let net = net.ok_or("离线，无法购买")?;
    crate::net::ensure_login(net)?;
    net.buy_shop_item(key, 1).map_err(|e| e.to_string())?;
    Ok(())
}

/// 持有的道具 (`GetMyItems`); 需要登录。
pub fn load_my_items(net: Option<&Client>) -> Result<Vec<OwnedItem>, String> {
    let v = if fake_mode() {
        load_fake("my_items")?
    } else {
        let net = net.ok_or("离线，无法加载")?;
        crate::net::ensure_login(net)?;
        net.get_my_items().map_err(|e| e.to_string())?
    };
    Ok(parse_owned_items(&v))
}

/// 使用无需额外参数的道具 (`UseShopItem`); 需要登录。
pub fn use_shop_item(net: Option<&Client>, key: &str) -> Result<UseItemResult, String> {
    if fake_mode() {
        return Ok(UseItemResult { owned: 0, message: "已使用道具".to_string() });
    }
    let net = net.ok_or("离线，无法操作")?;
    crate::net::ensure_login(net)?;
    let v = net.use_shop_item(key).map_err(|e| e.to_string())?;
    Ok(UseItemResult { owned: i64_of(&v, "Owned"), message: str_of(&v, "Message") })
}

/// 使用改名卡 (`UseRenameCard`); 需要登录。
pub fn use_rename_card(net: Option<&Client>, user_name: &str) -> Result<String, String> {
    if fake_mode() {
        return Ok(user_name.to_string());
    }
    let net = net.ok_or("离线，无法操作")?;
    crate::net::ensure_login(net)?;
    let v = net.use_rename_card(user_name).map_err(|e| e.to_string())?;
    let name = str_of(&v, "UserName");
    Ok(if name.is_empty() { user_name.to_string() } else { name })
}

// ---------------------------------------------------------------------------
// 评论 (对照 Python `announcements.py` `render_comments`: `{Users, Commentaries, Data}`)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Comment {
    pub id: i64,
    pub parent_id: i64,
    pub user_id: i64,
    pub user_name: String,
    pub reply_to_name: String,
    pub content: String,
    pub created_at: String,
    pub can_delete: bool,
    pub replies: Vec<Comment>,
}

#[derive(Clone, Debug, Default)]
pub struct CommentsPage {
    pub items: Vec<Comment>,
    pub page: i64,
    pub total_pages: i64,
}

fn parse_comments(v: &Value, requested_page: i64, current_user_id: i64) -> CommentsPage {
    let users = obj_of(v, "Users");
    let commentaries = obj_of(v, "Commentaries");
    let rows = arr_of(v, "Data");
    let items = rows
        .into_iter()
        .filter_map(|row| {
            let id = i64_of(row, "Id");
            let commentary = commentaries.get(id.to_string().as_str()).unwrap_or(row);
            // 每条顶层评论一个 seen 集合: 网页端把回复放在 Data[].Reply, 旧数据在 Commentaries[].Replies, 两者都读并用 seen 去重。
            let mut seen = std::collections::HashSet::from([id]);
            let row_reply_ids = arr_of(row, "Reply");
            let mut c = comment_from_commentary_full(id, id, commentary, users, commentaries, current_user_id, 0, &mut seen);
            for rid in row_reply_ids {
                let Some(rid) = rid.as_i64().or_else(|| rid.as_str().and_then(|s| s.parse().ok())) else { continue };
                let Some(rc) = commentaries.get(rid.to_string().as_str()) else { continue };
                if seen.insert(rid) {
                    c.replies.push(comment_from_commentary_full(rid, id, rc, users, commentaries, current_user_id, 1, &mut seen));
                }
            }
            Some(c)
        })
        .collect();
    let page = { let p = i64_of(v, "Page"); if p > 0 { p } else { requested_page.max(1) } };
    let total = { let t = i64_of(v, "TotalPages"); if t > 0 { t } else { page } };
    CommentsPage { items, page: page.max(1), total_pages: total.max(1) }
}

/// 回复的最大嵌套层数 (界面只画一层回复; 防止服务器数据里极深的回复链撑爆工作线程栈)。
const MAX_REPLY_DEPTH: usize = 8;

fn comment_from_commentary_full(
    id: i64,
    parent_id: i64,
    commentary: &Value,
    users: &Value,
    commentaries: &Value,
    current_user_id: i64,
    depth: usize,
    seen: &mut std::collections::HashSet<i64>,
) -> Comment {
    let user_id = i64_of(commentary, "UserId");
    let user = users.get(user_id.to_string().as_str());
    let user_name = user.map(|u| str_of(u, "UserName")).filter(|s| !s.is_empty()).unwrap_or_else(|| "用户".to_string());
    let reply_to_name = positive_i64(commentary, "ReplyId")
        .and_then(|rid| commentaries.get(rid.to_string().as_str()))
        .and_then(|target| positive_i64(target, "UserId"))
        .and_then(|uid| users.get(uid.to_string().as_str()))
        .map(|u| str_of(u, "UserName"))
        .filter(|s| !s.is_empty())
        .unwrap_or_default();
    let mut replies = Vec::new();
    if depth < MAX_REPLY_DEPTH {
        for rid in arr_of(commentary, "Replies") {
            let Some(rid) = rid.as_i64().or_else(|| rid.as_str().and_then(|s| s.parse().ok())) else { continue };
            let Some(rc) = commentaries.get(rid.to_string().as_str()) else { continue };
            if seen.insert(rid) {
                replies.push(comment_from_commentary_full(rid, parent_id, rc, users, commentaries, current_user_id, depth + 1, seen));
            }
        }
    }
    let can_delete = bool_of(commentary, "CanEdit") || (current_user_id > 0 && user_id == current_user_id);
    Comment {
        id,
        parent_id,
        user_id,
        user_name,
        reply_to_name,
        content: html_to_paragraphs(&str_of(commentary, "Content")).join("\n"),
        created_at: date_part(&str_of(commentary, "CreatedAt")),
        can_delete,
        replies,
    }
}

/// 评论列表 (对照 `GetComments`); Python 在跳转前要求已登录, 这里同样要求。
pub fn load_comments(net: Option<&Client>, comment_type: &str, target_id: i64, page: i64) -> Result<CommentsPage, String> {
    let current_user_id = net.map(Client::user_id).unwrap_or(0);
    let v = if fake_mode() {
        load_fake(&format!("comments_{}_{}_p{}", comment_type.to_ascii_lowercase(), target_id, page))?
    } else {
        let net = net.ok_or("离线，无法加载")?;
        crate::net::ensure_login(net)?;
        net.get_comments(comment_type, target_id, page).map_err(|e| e.to_string())?
    };
    Ok(parse_comments(&v, page, current_user_id))
}

pub fn post_comment(net: Option<&Client>, comment_type: &str, target_id: i64, content: &str) -> Result<(), String> {
    if fake_mode() {
        return Ok(());
    }
    let net = net.ok_or("离线，无法发送")?;
    crate::net::ensure_login(net)?;
    net.post_comment(comment_type, target_id, content).map_err(|e| e.to_string())?;
    Ok(())
}

pub fn reply_comment(net: Option<&Client>, comment_type: &str, target_id: i64, content: &str, parent_id: i64, reply_id: Option<i64>) -> Result<(), String> {
    if fake_mode() {
        return Ok(());
    }
    let net = net.ok_or("离线，无法回复")?;
    crate::net::ensure_login(net)?;
    net.reply_comment(comment_type, target_id, content, parent_id, reply_id).map_err(|e| e.to_string())?;
    Ok(())
}

pub fn delete_comment(net: Option<&Client>, id: i64) -> Result<(), String> {
    if fake_mode() {
        return Ok(());
    }
    let net = net.ok_or("离线，无法删除")?;
    crate::net::ensure_login(net)?;
    net.delete_comment(id).map_err(|e| e.to_string())?;
    Ok(())
}

// ---------------------------------------------------------------------------
// 系列 (对照 Python `series.py` 的接口分页分支)
// ---------------------------------------------------------------------------

/// 系列内的其它书籍 (对照 `GetBooksBySeries`)。
pub fn load_books_by_series(net: Option<&Client>, series_name: &str, page: i64, size: i64, filters: Filters) -> Result<ListPage, String> {
    let safe_name: String = series_name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    let v = if fake_mode() {
        load_fake(&format!("series_{safe_name}_p{page}"))?
    } else {
        let net = net.ok_or("离线，无法加载")?;
        net.get_books_by_series(series_name, page, size, "latest", filters.ignore_japanese, filters.ignore_ai).map_err(|e| e.to_string())?
    };
    Ok(parse_list_page(&v, page))
}

// ---------------------------------------------------------------------------
// 社区论坛 (对照网页版 `services/forum/community.ts`)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ForumBoard {
    pub key: String,
    pub title: String,
    pub today_posts: i64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ForumThreadItem {
    pub id: i64,
    pub board_key: String,
    pub board_name: String,
    pub title: String,
    pub excerpt: String,
    pub author_name: String,
    pub published_at: String,
    pub replies: i64,
    pub views: i64,
    pub likes: i64,
    pub featured: bool,
    pub pinned: bool,
    pub locked: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ForumFeedPage {
    pub boards: Vec<ForumBoard>,
    pub items: Vec<ForumThreadItem>,
    pub page: i64,
    pub total_pages: i64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ForumReply {
    pub id: i64,
    pub author_id: i64,
    pub author_name: String,
    pub reply_to_name: String,
    pub content: String,
    pub published_at: String,
    pub likes: i64,
    pub can_delete: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ForumDetail {
    pub board_name: String,
    pub title: String,
    pub author_name: String,
    pub published_at: String,
    pub paragraphs: Vec<String>,
    pub likes: i64,
    pub liked: bool,
    pub favorites: i64,
    pub favorited: bool,
    pub replies_count: i64,
    pub views: i64,
    pub locked: bool,
    pub replies: Vec<ForumReply>,
    pub reply_page: i64,
    pub reply_total_pages: i64,
}

impl ForumThreadItem {
    fn parse(v: &Value) -> ForumThreadItem {
        let title = str_of(v, "Title");
        let id = i64_of(v, "Id");
        let author = str_of(v, "AuthorName");
        ForumThreadItem {
            id,
            board_key: str_of(v, "BoardKey"),
            board_name: str_of(v, "BoardName"),
            title: if title.is_empty() { format!("帖子 #{id}") } else { title },
            excerpt: str_of(v, "Excerpt"),
            author_name: if author.is_empty() || bool_of(v, "AuthorIsDeleted") { "已注销用户".to_string() } else { author },
            published_at: date_part(&str_of(v, "PublishedAt")),
            replies: i64_of(v, "Replies"),
            views: i64_of(v, "Views"),
            likes: i64_of(v, "Likes"),
            featured: bool_of(v, "Featured"),
            pinned: bool_of(v, "Pinned"),
            locked: bool_of(v, "Locked"),
        }
    }
}

fn parse_forum_reply(v: &Value, current_user_id: i64, out: &mut Vec<ForumReply>) {
    let id = i64_of(v, "Id");
    let author_id = i64_of(v, "AuthorId");
    let author = str_of(v, "AuthorName");
    let reply_to = obj_of(v, "ReplyTo");
    let reply_to_name = if reply_to.is_object() {
        let n = str_of(reply_to, "AuthorName");
        if n.is_empty() || bool_of(reply_to, "AuthorIsDeleted") { "原用户".to_string() } else { n }
    } else {
        String::new()
    };
    let can_delete = bool_of(v, "CanDelete") || (current_user_id > 0 && author_id == current_user_id);
    out.push(ForumReply {
        id,
        author_id,
        author_name: if author.is_empty() || bool_of(v, "AuthorIsDeleted") { "已注销用户".to_string() } else { author },
        reply_to_name,
        content: html_to_paragraphs(&str_of(v, "Content")).join("\n"),
        published_at: date_part(&str_of(v, "PublishedAt")),
        likes: i64_of(v, "Likes"),
        can_delete,
    });
    for child in arr_of(v, "ChildReplies") {
        parse_forum_reply(child, current_user_id, out);
    }
}

fn parse_forum_feed(v: &Value, requested_page: i64) -> ForumFeedPage {
    let boards = arr_of(v, "Boards")
        .into_iter()
        .map(|b| ForumBoard { key: str_of(b, "Key"), title: str_of(b, "Title"), today_posts: i64_of(b, "TodayPosts") })
        .filter(|b| !b.key.is_empty() && b.key != "all")
        .collect();
    let page_obj = obj_of(v, "FeedPage");
    let page = { let p = i64_of(page_obj, "Page"); if p > 0 { p } else { requested_page.max(1) } };
    let total = { let t = i64_of(page_obj, "TotalPages"); if t > 0 { t } else { page } };
    let items = arr_of(v, "Feed").into_iter().map(ForumThreadItem::parse).collect();
    ForumFeedPage { boards, items, page: page.max(1), total_pages: total.max(1) }
}

fn parse_forum_detail(v: &Value, requested_reply_page: i64, current_user_id: i64) -> ForumDetail {
    let head = ForumThreadItem::parse(v);
    let page_obj = obj_of(v, "RepliesPage");
    let reply_page = { let p = i64_of(page_obj, "Page"); if p > 0 { p } else { requested_reply_page.max(1) } };
    let reply_total = { let t = i64_of(page_obj, "TotalPages"); if t > 0 { t } else { reply_page } };
    let mut replies = Vec::new();
    for r in arr_of(v, "ReplyItems") {
        parse_forum_reply(r, current_user_id, &mut replies);
    }
    ForumDetail {
        board_name: head.board_name,
        title: head.title,
        author_name: head.author_name,
        published_at: head.published_at,
        paragraphs: html_to_paragraphs(&str_of(v, "Content")),
        likes: head.likes,
        liked: bool_of(v, "Liked"),
        favorites: i64_of(v, "Favorites"),
        favorited: bool_of(v, "Favorited"),
        replies_count: head.replies,
        views: head.views,
        locked: head.locked,
        replies,
        reply_page: reply_page.max(1),
        reply_total_pages: reply_total.max(1),
    }
}

pub fn plain_to_html(text: &str) -> String {
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| format!("<p>{}</p>", esc(l)))
        .collect::<String>()
}

pub fn load_community_home(net: Option<&Client>, board_key: &str, order: &str, page: i64, size: i64) -> Result<ForumFeedPage, String> {
    let v = if fake_mode() {
        load_fake(&format!("community_home_{board_key}_{order}_p{page}")).or_else(|_| load_fake("community_home"))?
    } else {
        let net = net.ok_or("离线，无法加载")?;
        net.get_community_home(board_key, order, page, size).map_err(|e| e.to_string())?
    };
    Ok(parse_forum_feed(&v, page))
}

pub fn load_community_feed(net: Option<&Client>, board_key: &str, order: &str, page: i64, size: i64) -> Result<ForumFeedPage, String> {
    let v = if fake_mode() {
        load_fake(&format!("community_feed_{board_key}_{order}_p{page}")).or_else(|_| load_fake("community_home"))?
    } else {
        let net = net.ok_or("离线，无法加载")?;
        net.get_community_feed(board_key, order, page, size).map_err(|e| e.to_string())?
    };
    Ok(parse_forum_feed(&v, page))
}

pub fn load_community_thread(net: Option<&Client>, thread_id: i64, reply_page: i64, reply_size: i64, focus_reply_id: Option<i64>) -> Result<ForumDetail, String> {
    let current_user_id = net.map(Client::user_id).unwrap_or(0);
    let v = if fake_mode() {
        load_fake(&format!("community_thread_{thread_id}_p{reply_page}")).or_else(|_| load_fake("community_thread"))?
    } else {
        let net = net.ok_or("离线，无法加载")?;
        net.get_community_thread(thread_id, reply_page, reply_size, reply_page == 1, focus_reply_id).map_err(|e| e.to_string())?
    };
    Ok(parse_forum_detail(&v, reply_page, current_user_id))
}

pub fn create_community_thread(net: Option<&Client>, board_key: &str, title: &str, body_plain: &str) -> Result<i64, String> {
    if fake_mode() {
        return Ok(1);
    }
    let net = net.ok_or("离线，无法发帖")?;
    crate::net::ensure_login(net)?;
    let v = net.create_community_thread(board_key, title, &plain_to_html(body_plain)).map_err(|e| e.to_string())?;
    Ok(i64_of(&v, "Id"))
}

pub fn create_community_reply(net: Option<&Client>, thread_id: i64, content: &str, reply_to_id: Option<i64>) -> Result<(), String> {
    if fake_mode() {
        return Ok(());
    }
    let net = net.ok_or("离线，无法回复")?;
    crate::net::ensure_login(net)?;
    net.create_community_reply(thread_id, content, reply_to_id).map_err(|e| e.to_string())?;
    Ok(())
}

pub fn delete_community_reply(net: Option<&Client>, reply_id: i64) -> Result<(), String> {
    if fake_mode() {
        return Ok(());
    }
    let net = net.ok_or("离线，无法删除")?;
    crate::net::ensure_login(net)?;
    net.delete_community_reply(reply_id).map_err(|e| e.to_string())?;
    Ok(())
}

pub fn toggle_community_like(net: Option<&Client>, thread_id: i64) -> Result<(bool, i64), String> {
    if fake_mode() {
        return Ok((true, 1));
    }
    let net = net.ok_or("离线，无法操作")?;
    crate::net::ensure_login(net)?;
    let v = net.toggle_community_thread_like(thread_id).map_err(|e| e.to_string())?;
    Ok((bool_of(&v, "Liked"), i64_of(&v, "Likes")))
}

pub fn toggle_community_favorite(net: Option<&Client>, thread_id: i64) -> Result<(bool, i64), String> {
    if fake_mode() {
        return Ok((true, 1));
    }
    let net = net.ok_or("离线，无法操作")?;
    crate::net::ensure_login(net)?;
    let v = net.toggle_community_thread_favorite(thread_id).map_err(|e| e.to_string())?;
    Ok((bool_of(&v, "Favorited"), i64_of(&v, "Favorites")))
}

// ---------------------------------------------------------------------------
// 站内私信 (对照网页版 `services/direct-message`)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DmConversation {
    pub peer_id: i64,
    pub peer_name: String,
    pub peer_deleted: bool,
    pub last_message_id: i64,
    pub last_content: String,
    pub last_at: String,
    pub unread_count: i64,
    pub is_blocked_by_me: bool,
    pub can_send: bool,
}

#[derive(Clone, Debug, Default)]
pub struct DmConversationsPage {
    pub items: Vec<DmConversation>,
    pub has_more: bool,
    pub next_before_id: i64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DmMessage {
    pub id: i64,
    pub sender_id: i64,
    pub content: String,
    pub created_at: String,
}

#[derive(Clone, Debug, Default)]
pub struct DmMessagesPage {
    pub peer_name: String,
    pub items: Vec<DmMessage>,
    pub has_more: bool,
    pub next_before_id: i64,
    pub unread_count: i64,
    pub is_blocked_by_me: bool,
    pub can_send: bool,
}

fn parse_dm_conversations(v: &Value) -> DmConversationsPage {
    let items = arr_of(v, "Items")
        .into_iter()
        .map(|it| {
            let peer = obj_of(it, "Peer");
            let last = obj_of(it, "LastMessage");
            let pid = i64_of(peer, "Id");
            let pname = str_of(peer, "UserName");
            let deleted = bool_of(peer, "IsDeleted");
            DmConversation {
                peer_id: pid,
                peer_name: if deleted || pname.is_empty() { format!("用户 #{pid}") } else { pname },
                peer_deleted: deleted,
                last_message_id: i64_of(last, "Id"),
                last_content: str_of(last, "Content"),
                last_at: date_part(&str_of(last, "CreatedAt")),
                unread_count: i64_of(it, "UnreadCount").max(0),
                is_blocked_by_me: bool_of(it, "IsBlockedByMe"),
                can_send: get(it, "CanSend").and_then(Value::as_bool).unwrap_or(true),
            }
        })
        .collect();
    DmConversationsPage { items, has_more: bool_of(v, "HasMore"), next_before_id: i64_of(v, "NextBeforeMessageId") }
}

fn parse_dm_messages(v: &Value, peer_id: i64) -> DmMessagesPage {
    let peer = obj_of(v, "Peer");
    let pid = positive_i64(peer, "Id").unwrap_or(peer_id);
    let pname = str_of(peer, "UserName");
    let items = arr_of(v, "Items")
        .into_iter()
        .map(|m| DmMessage {
            id: i64_of(m, "Id"),
            sender_id: i64_of(m, "SenderId"),
            content: str_of(m, "Content"),
            created_at: date_part(&str_of(m, "CreatedAt")),
        })
        .collect();
    DmMessagesPage {
        peer_name: if bool_of(peer, "IsDeleted") || pname.is_empty() { format!("用户 #{pid}") } else { pname },
        items,
        has_more: bool_of(v, "HasMore"),
        next_before_id: i64_of(v, "NextBeforeMessageId"),
        unread_count: i64_of(v, "UnreadCount").max(0),
        is_blocked_by_me: bool_of(v, "IsBlockedByMe"),
        can_send: get(v, "CanSend").and_then(Value::as_bool).unwrap_or(true),
    }
}

pub fn load_dm_conversations(net: Option<&Client>, before_id: Option<i64>, size: i64) -> Result<DmConversationsPage, String> {
    let v = if fake_mode() {
        load_fake("dm_conversations")?
    } else {
        let net = net.ok_or("离线，无法加载")?;
        crate::net::ensure_login(net)?;
        net.get_direct_conversations(before_id, size).map_err(|e| e.to_string())?
    };
    Ok(parse_dm_conversations(&v))
}

pub fn load_dm_messages(net: Option<&Client>, peer_id: i64, before_id: Option<i64>, size: i64) -> Result<DmMessagesPage, String> {
    let v = if fake_mode() {
        load_fake(&format!("dm_messages_{peer_id}")).or_else(|_| load_fake("dm_messages"))?
    } else {
        let net = net.ok_or("离线，无法加载")?;
        crate::net::ensure_login(net)?;
        net.get_direct_messages(peer_id, before_id, size).map_err(|e| e.to_string())?
    };
    Ok(parse_dm_messages(&v, peer_id))
}

pub fn send_dm(net: Option<&Client>, peer_id: i64, client_msg_id: &str, content: &str) -> Result<(), String> {
    if fake_mode() {
        return Ok(());
    }
    let net = net.ok_or("离线，无法发送")?;
    crate::net::ensure_login(net)?;
    net.send_direct_message(peer_id, client_msg_id, content).map_err(|e| e.to_string())?;
    Ok(())
}

pub fn mark_dm_read(net: Option<&Client>, peer_id: i64, through_id: i64) -> Result<(), String> {
    if fake_mode() || through_id <= 0 {
        return Ok(());
    }
    let net = net.ok_or("离线")?;
    crate::net::ensure_login(net)?;
    net.mark_direct_messages_read(peer_id, through_id).map_err(|e| e.to_string())?;
    Ok(())
}

pub fn set_dm_block(net: Option<&Client>, peer_id: i64, blocked: bool) -> Result<(bool, bool), String> {
    if fake_mode() {
        return Ok((blocked, !blocked));
    }
    let net = net.ok_or("离线，无法操作")?;
    crate::net::ensure_login(net)?;
    let v = net.set_direct_message_block(peer_id, blocked).map_err(|e| e.to_string())?;
    Ok((bool_of(&v, "IsBlockedByMe"), get(&v, "CanSend").and_then(Value::as_bool).unwrap_or(!blocked)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn search_modes_follow_web_client() {
        assert_eq!(SearchMode::Exact.book_request("魔法"), ("GetBookList", "\"魔法\"".to_string()));
        assert_eq!(SearchMode::Fuzzy.book_request("魔法").0, "GetBookList");
        assert_eq!(SearchMode::Tags.book_request("百合,校园"), ("GetBookListByTags", "百合,校园".to_string()));
        assert_eq!(SearchMode::ALL.map(SearchMode::key), ["fuzzy", "exact", "title", "author", "name", "tags"]);
    }

    #[test]
    fn book_item_defaults_title_from_id() {
        let b = BookItem::parse(&json!({"Id": 7}));
        assert_eq!(b.title, "书籍 #7");
        assert_eq!(b.author, "");
        assert_eq!(b.views, 0);
    }

    #[test]
    fn book_item_reads_known_fields() {
        let b = BookItem::parse(&json!({
            "Id": 20644, "Title": "测试小说", "UserName": "某作者",
            "Cover": "https://x/a.jpg", "LastUpdatedAt": "2024-05-01T12:00:00",
            "LastUpdatedChapter": "第十章", "Views": 100, "Favorite": 5,
        }));
        assert_eq!(b.id, 20644);
        assert_eq!(b.title, "测试小说");
        assert_eq!(b.last_update, "2024-05-01");
        assert_eq!(b.last_chapter, "第十章");
        assert_eq!(b.views, 100);
    }

    #[test]
    fn list_page_parses_envelope_and_bare_array() {
        let envelope = json!({"Data": [{"Id": 1}, {"Id": 2}], "Page": 2, "TotalPages": 5});
        let p = parse_list_page(&envelope, 1);
        assert_eq!(p.items.len(), 2);
        assert_eq!(p.page, 2);
        assert_eq!(p.total_pages, 5);

        let bare = json!([{"Id": 1}]);
        let p2 = parse_list_page(&bare, 3);
        assert_eq!(p2.items.len(), 1);
        assert_eq!(p2.page, 3);
    }

    #[test]
    fn book_item_badges() {
        let v = json!({"Id": 1, "Title": "t", "Level": 2, "InteriorLevel": 0,
            "Category": {"ShortName": "轻小说", "Name": "轻小说文库", "Color": "#fff"}});
        let b = BookItem::parse(&v);
        assert_eq!((b.category.as_str(), b.level, b.interior_level), ("轻小说", 2, 0));
        let b = BookItem::parse(&json!({"Id": 2, "Category": {"Name": "原创"}}));
        assert_eq!(b.category, "原创");
        assert_eq!(BookItem::parse(&json!({"Id": 3})).category, "");
        assert_eq!(BookItem::parse(&v).badge(), "轻小说 · Level 2");
        assert_eq!(BookItem::parse(&json!({"Id": 4, "Level": 1, "InteriorLevel": 5})).badge(), "Level 5");
        assert_eq!(BookItem::parse(&json!({"Id": 3})).badge(), "");
    }

    #[test]
    fn categories_parse_both_shapes() {
        let envelope = json!({"Data": [{"Id": 1, "Name": "玄幻"}]});
        assert_eq!(parse_categories(&envelope), vec![Category { id: 1, name: "玄幻".into() }]);
        let bare = json!([{"Id": 2, "Name": "都市"}]);
        assert_eq!(parse_categories(&bare), vec![Category { id: 2, name: "都市".into() }]);
    }

    fn shelf_fixture() -> ShelfData {
        let v = json!({"data": [
            {"id": 3, "type": "NOVEL", "index": 2, "parents": []},
            {"id": "f1", "type": "FOLDER", "index": 0, "parents": [], "title": "存档"},
            {"id": 5, "type": "COMIC", "index": 1, "parents": []},
            {"id": 9, "type": "NOVEL", "index": 0, "parents": ["f1"], "extra": "keep"},
            {"id": 7, "type": "NOVEL", "index": 3, "parents": []},
        ]});
        let book = |id: i64| (id, BookItem { id, title: format!("b{id}"), ..Default::default() });
        // 7 没有元数据 (例如已下架): 不显示, 但写回时保留
        ShelfData { raw: shelf_items(&v), books: [book(3), book(5), book(9)].into_iter().collect() }
    }

    #[test]
    fn shelf_levels_follow_last_parent_and_index() {
        let s = shelf_fixture();
        let root = s.level(None, ShelfFilter::All);
        assert_eq!(root.len(), 3);
        assert!(matches!(&root[0], ShelfEntry::Folder { id, title, count: 1 } if id == "f1" && title == "存档"));
        assert!(matches!(&root[1], ShelfEntry::Book(b) if b.id == 5));
        assert!(matches!(&root[2], ShelfEntry::Book(b) if b.id == 3));
        let inner = s.level(Some("f1"), ShelfFilter::All);
        assert!(matches!(inner.as_slice(), [ShelfEntry::Book(b)] if b.id == 9));
        assert_eq!(s.folder_title("f1"), "存档");
    }

    /// 嵌套文件夹的计数只算直接装着的项 (一遍计数与以前逐个扫描的结果一致)。
    #[test]
    fn shelf_folder_counts_are_direct_children() {
        let v = json!({"data": [
            {"id": "a", "type": "FOLDER", "index": 0, "parents": []},
            {"id": "b", "type": "FOLDER", "index": 0, "parents": ["a"]},
            {"id": 1, "type": "NOVEL", "index": 1, "parents": ["a"]},
            {"id": 2, "type": "NOVEL", "index": 0, "parents": ["a", "b"]},
            {"id": 3, "type": "NOVEL", "index": 1, "parents": ["a", "b"]},
            {"id": "c", "type": "FOLDER", "index": 1, "parents": []},
        ]});
        let s = ShelfData { raw: shelf_items(&v), books: Default::default() };
        let counts = |level: Vec<ShelfEntry>| level.into_iter().filter_map(|e| if let ShelfEntry::Folder { id, count, .. } = e { Some((id, count)) } else { None }).collect::<Vec<_>>();
        assert_eq!(counts(s.level(None, ShelfFilter::All)), vec![("a".to_string(), 2), ("c".to_string(), 0)]);
        assert_eq!(counts(s.level(Some("a"), ShelfFilter::All)), vec![("b".to_string(), 2)]);
    }

    #[test]
    fn shelf_filter_recursively_hides_empty_folders() {
        let v = json!({"data": [
            {"id": "a", "type": "FOLDER", "index": 0, "parents": [], "title": "大夹"},
            {"id": "b", "type": "FOLDER", "index": 0, "parents": ["a"], "title": "子夹"},
            {"id": 1, "type": "NOVEL", "index": 1, "parents": ["a"]},
            {"id": 2, "type": "COMIC", "index": 0, "parents": ["a", "b"]},
            {"id": 3, "type": "NOVEL", "index": 1, "parents": ["a", "b"]},
            {"id": "c", "type": "FOLDER", "index": 1, "parents": [], "title": "纯小说"},
            {"id": 4, "type": "NOVEL", "index": 0, "parents": ["c"]},
        ]});
        let book = |id: i64, comic: bool| (id, BookItem { id, title: format!("b{id}"), comic, ..Default::default() });
        let s = ShelfData { raw: shelf_items(&v), books: [book(1, false), book(2, true), book(3, false), book(4, false)].into_iter().collect() };
        // 只看漫画: c 没有漫画被隐藏, a 计数只含子夹 b (不含小说 1), b 计数只含漫画 2
        let root_comic = s.level(None, ShelfFilter::Comic);
        assert!(matches!(root_comic.as_slice(), [ShelfEntry::Folder { id, count: 1, .. }] if id == "a"));
        let a_comic = s.level(Some("a"), ShelfFilter::Comic);
        assert!(matches!(a_comic.as_slice(), [ShelfEntry::Folder { id, count: 1, .. }] if id == "b"));
        let b_comic = s.level(Some("b"), ShelfFilter::Comic);
        assert!(matches!(b_comic.as_slice(), [ShelfEntry::Book(b)] if b.id == 2));
        // 只看小说: a 和 c 都含小说
        let root_novel = s.level(None, ShelfFilter::Novel);
        assert_eq!(root_novel.len(), 2);
    }

    /// 书目元数据按 id 缓存: 第二次进入书架只给新出现的书请求; 过期后重新请求; 写回后不再复用整张书架。
    #[test]
    fn shelf_metadata_is_cached_by_id() {
        use std::cell::RefCell;
        use std::time::{Duration, Instant};
        let cache = CacheLock::default();
        let t0 = Instant::now();
        let shelf = |ids: &[i64]| json!({"data": ids.iter().enumerate().map(|(i, id)| json!({"id": id, "type": "NOVEL", "index": i, "parents": []})).collect::<Vec<_>>()});
        let requested: RefCell<Vec<Vec<i64>>> = RefCell::new(Vec::new());
        // 服务器: 99 已下架 (不返回)
        let books = |ids: &[i64]| {
            requested.borrow_mut().push(ids.to_vec());
            Ok(ids.iter().filter(|&&id| id != 99).map(|&id| BookItem { id, title: format!("b{id}"), ..Default::default() }).collect())
        };
        let titles = |d: &ShelfData| d.level(None, ShelfFilter::All).into_iter().map(|e| if let ShelfEntry::Book(b) = e { b.title } else { String::new() }).collect::<Vec<_>>();

        let d = load_shelf_in(&cache, t0, || Ok(shelf(&[1, 2, 99])), books).unwrap();
        assert_eq!(titles(&d), ["b1", "b2"]);
        assert!(recent_shelf_in(&cache, t0 + Duration::from_secs(30), Duration::from_secs(60)).is_some());
        assert!(recent_shelf_in(&cache, t0 + Duration::from_secs(61), Duration::from_secs(60)).is_none());

        // 一分钟后: 新加了 3, 只请求 3 (99 记着没有, 不再请求)
        let d = load_shelf_in(&cache, t0 + Duration::from_secs(60), || Ok(shelf(&[3, 1, 2, 99])), books).unwrap();
        assert_eq!(titles(&d), ["b3", "b1", "b2"]);
        // 全都在缓存里: 不请求元数据
        load_shelf_in(&cache, t0 + Duration::from_secs(90), || Ok(shelf(&[3, 1])), books).unwrap();
        assert_eq!(*requested.borrow(), vec![vec![1, 2, 99], vec![3]]);

        // 过期: 1、2、99 重新请求, 3 还新鲜
        load_shelf_in(&cache, t0 + BOOK_META_TTL + Duration::from_secs(1), || Ok(shelf(&[1, 2, 3, 99])), books).unwrap();
        assert_eq!(requested.borrow().last().unwrap(), &vec![1, 2, 99]);

        // 写回之后: 不复用整张书架; 写回前发出、之后才完成的加载也不算数
        forget_shelf_in(&cache);
        assert!(recent_shelf_in(&cache, t0 + BOOK_META_TTL + Duration::from_secs(2), Duration::from_secs(60)).is_none());
        let now = t0 + BOOK_META_TTL + Duration::from_secs(3);
        load_shelf_in(&cache, now, || {
            forget_shelf_in(&cache);
            Ok(shelf(&[1]))
        }, books)
        .unwrap();
        assert!(recent_shelf_in(&cache, now, Duration::from_secs(60)).is_none());

        // 元数据请求失败: 整个加载失败 (与以前一样), 缓存不变
        let n = requested.borrow().len();
        assert!(load_shelf_in(&cache, now, || Ok(shelf(&[1, 4])), |_| Err("断网".to_string())).is_err());
        assert_eq!(requested.borrow().len(), n);
        assert!(load_shelf_in(&cache, now, || Err("断网".to_string()), books).is_err());
    }

    #[test]
    fn shelf_writes_touch_only_the_target() {
        let raw = shelf_fixture().raw;
        let removed = without_book(raw.clone(), 9);
        assert_eq!(removed.len(), 4);
        assert!(removed.iter().any(|it| it["id"] == 7));
        let added = with_book(removed.clone(), 11, true, "T");
        assert_eq!(added[0], json!({"id": 11, "type": "COMIC", "parents": [], "index": 0, "updateAt": "T"}));
        // 最外层其余条目往后挪一位, 文件夹里的不动
        let root_index = |v: &[Value], id: Value| v.iter().find(|it| it["id"] == id).unwrap()["index"].as_i64().unwrap();
        assert_eq!(root_index(&added, json!("f1")), root_index(&removed, json!("f1")) + 1);
        assert_eq!(with_book(raw.clone(), 9, false, "T"), raw);
        // 加入再移出: 每层编号回到 0..n
        let back = without_book(added, 11);
        assert_eq!(back.iter().filter(|it| parents_of(it).is_empty()).map(index_key).collect::<Vec<_>>(), vec![0, 1, 2, 3]);
        let unfoldered = without_folder(raw, "f1");
        assert_eq!(unfoldered.len(), 4);
        let nine = unfoldered.iter().find(|it| it["id"] == 9).unwrap();
        assert_eq!(nine["parents"], json!([]));
        assert_eq!(nine["extra"], "keep");
        // 文件夹里的书接到上一层末尾
        assert_eq!(nine["index"], 3);
        assert!(iso_now().ends_with(".000Z") && iso_now().len() == 24);
    }

    #[test]
    fn shelf_folder_create_rename_move_follow_the_web_client() {
        let raw = shelf_fixture().raw;
        let p = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // 新建: 排在这一层最前, 其余挤后; 同层重名 / 根文件夹 被拒绝
        let created = with_new_folder(raw.clone(), &[], "新的", "f2", "T").unwrap();
        let root: Vec<_> = created.iter().filter(|it| parents_of(it).is_empty()).map(|it| (it["id"].clone(), it["index"].as_i64().unwrap())).collect();
        assert_eq!(root[0], (json!("f2"), 0));
        assert_eq!(root.iter().map(|r| r.1).collect::<Vec<_>>(), vec![0, 1, 2, 3, 4]);
        assert!(with_new_folder(raw.clone(), &[], " 存档 ", "x", "T").is_err());
        assert!(with_new_folder(raw.clone(), &[], "根文件夹", "x", "T").is_err());
        assert!(with_new_folder(raw.clone(), &p(&["f1"]), "存档", "x", "T").is_ok());
        // 重命名
        let renamed = renamed_folder(raw.clone(), "f1", "旧书").unwrap();
        assert_eq!(renamed.iter().find(|it| it["id"] == "f1").unwrap()["title"], "旧书");
        assert!(renamed_folder(raw.clone(), "f1", "存档").is_ok());
        // 移动书: 进入文件夹排第一, 原来的挤后
        let moved_book = moved(raw.clone(), &ShelfRef::Book(3), &p(&["f1"])).unwrap();
        let three = moved_book.iter().find(|it| it["id"] == 3).unwrap();
        assert_eq!((parents_of(three), three["index"].as_i64()), (p(&["f1"]), Some(0)));
        assert_eq!(moved_book.iter().find(|it| it["id"] == 9).unwrap()["index"], 1);
        // 移动文件夹: 下级路径一起改写; 不能移进自己
        let nested = with_new_folder(raw.clone(), &[], "外层", "f0", "T").unwrap();
        let moved_folder = moved(nested.clone(), &ShelfRef::Folder("f1".into()), &p(&["f0"])).unwrap();
        assert_eq!(parents_of(moved_folder.iter().find(|it| it["id"] == "f1").unwrap()), p(&["f0"]));
        assert_eq!(parents_of(moved_folder.iter().find(|it| it["id"] == 9).unwrap()), p(&["f0", "f1"]));
        assert!(moved(moved_folder.clone(), &ShelfRef::Folder("f0".into()), &p(&["f0", "f1"])).is_err());
        let data = ShelfData { raw: moved_folder, books: Default::default() };
        let tree: Vec<_> = data.folder_tree().into_iter().map(|n| n.path).collect();
        assert_eq!(tree, vec![p(&["f0"]), p(&["f0", "f1"])]);
        assert_eq!(data.parents_of(&ShelfRef::Book(9)), p(&["f0", "f1"]));
        // 不认识的字段原样保留
        assert_eq!(data.raw.iter().find(|it| it["id"] == 9).unwrap()["extra"], "keep");
        let id = new_folder_id();
        assert_eq!(id.len(), 21);
        assert_ne!(id, new_folder_id());
    }

    #[test]
    fn comic_list_and_content_parse() {
        let list = json!({"Data": [{"Id": 40001, "Title": "漫画甲", "Cover": "c", "Count": 12, "LastUpdatedAt": "2026-10-01T08:00:00"}], "TotalPages": 3});
        let page = parse_list_page_with(&list, 1, BookItem::parse_comic);
        assert_eq!(page.total_pages, 3);
        let item = &page.items[0];
        assert!(item.comic && item.count == 12 && item.last_update == "2026-10-01");
        assert_eq!(item.subtitle(), "漫画 · 12 话");

        let content = json!({
            "Chapter": {"Id": 7, "BookId": 40001, "BookName": "漫画甲 1", "Title": "第1话", "SortNum": 1, "Total": 9, "Skip": 6, "Images": ["a", "b", "c"]},
            "ReadPosition": {"ChapterId": 7, "Position": "4"}
        });
        let b = ComicBatch::parse(&content);
        assert_eq!((b.chapter_id, b.book_id, b.total, b.skip, b.images.len()), (7, 40001, 9, 6, 3));
        assert_eq!(b.read_position, Some((7, 4)));
        // 没有阅读位置; Total 缺失时至少覆盖本批
        let b = ComicBatch::parse(&json!({"Chapter": {"Id": 7, "Skip": 0, "Images": ["a", "b"]}, "ReadPosition": null}));
        assert_eq!((b.total, b.read_position), (2, None));
    }

    #[test]
    fn comic_book_info_parses_type_page_counts_and_series() {
        let v = json!({
            "SeriesTitle": "系列",
            "Series": [{"Id": 40001, "Title": "卷一", "Cover": "c1"}, {"Id": 40002, "Title": "卷二", "Cover": "c2"}],
            "Book": {"Id": 40001, "Type": "Comic", "Title": "卷一", "Chapters": [{"Id": 7, "SortNum": 1, "Title": "第1话", "PageCount": 9}]},
            "ReadPosition": {"ChapterId": 7, "Position": "3"}
        });
        let info = BookInfo::parse(&v);
        assert!(info.is_comic && info.book.comic);
        assert_eq!(info.chapters[0].page_count, 9);
        assert_eq!(info.series_books.len(), 2);
        assert!(info.series_books.iter().all(|b| b.comic));
        assert_eq!(info.read_position_chapter_id, 7);
        assert!(!BookInfo::parse(&json!({"Book": {"Id": 1, "Type": "Novel"}})).is_comic);
    }

    #[test]
    fn book_info_parses_book_series_and_chapters() {
        let v = json!({
            "Book": {
                "Id": 1, "Title": "书名", "Author": "作者甲",
                "Introduction": "<p>简介&nbsp;正文</p>",
                "Extra": {"classification": {"tags": ["玄幻", "热血"], "series_name_cn": "系列名"}},
                "Chapters": [{"Id": 11, "Title": "第一章", "SortNum": 1}, {"Id": 12, "Title": "第二章", "SortNum": 0}],
            },
            "SeriesTitle": "",
            "ReadPosition": {"ChapterId": 11},
        });
        let info = BookInfo::parse(&v);
        assert_eq!(info.book.title, "书名");
        assert_eq!(info.book.author, "作者甲");
        assert_eq!(info.intro, "简介 正文");
        assert_eq!(info.tags, vec!["玄幻".to_string(), "热血".to_string()]);
        assert_eq!(info.series_name, "系列名");
        assert_eq!(info.chapters.len(), 2);
        assert_eq!(info.chapters[1].sort_num, 2); // 缺 SortNum 时退回序号
        assert_eq!(info.read_position_chapter_id, 11);
    }

    #[test]
    fn my_info_parses_growth() {
        let v = json!({"UserName": "小明", "Level": 3, "UnreadNotificationCount": 4, "Growth": {"Coin": 10, "SignStreak": 2, "TodaySigned": true}});
        let m = MyInfo::parse(&v);
        assert_eq!(m.user_name, "小明");
        assert_eq!(m.level, 3);
        assert_eq!(m.coin, 10);
        assert!(m.today_signed);
        assert_eq!(m.unread_notifications, 4);
    }

    #[test]
    fn announcement_list_parses_envelope() {
        let v = json!({"Data": [{"Id": 1, "Title": "公告甲", "CreatedAt": "2024-05-01T00:00:00"}], "Page": 1, "TotalPages": 3});
        let p = parse_announcement_list(&v, 1);
        assert_eq!(p.items.len(), 1);
        assert_eq!(p.items[0].title, "公告甲");
        assert_eq!(p.items[0].created_at, "2024-05-01");
        assert_eq!(p.total_pages, 3);
    }

    #[test]
    fn html_to_paragraphs_splits_on_br_and_p() {
        let html = "<p>第一段 &nbsp;文字</p><p>第二段<br/>换行</p>";
        let paras = html_to_paragraphs(html);
        assert_eq!(paras, vec!["第一段  文字".to_string(), "第二段\n换行".to_string()]);
    }

    /// 真实公告正文的结构 (2026-10): `<div>` 分块, `<b>` 小标题 + `<br />`, 源码带缩进换行。
    #[test]
    fn html_to_paragraphs_handles_div_blocks() {
        let html = "<div style=\"gap: 12px\">\r\n  <div>开头说明。</div>\r\n\r\n  <div>\r\n    <b>小标题</b><br />\r\n    正文第一行，\r\n    接着写。<br />\r\n    第二行 &amp; 更多\r\n  </div>\r\n<ul><li>甲</li><li>乙</li></ul></div>";
        assert_eq!(
            html_to_paragraphs(html),
            vec!["开头说明。", "小标题\n正文第一行， 接着写。\n第二行 & 更多", "• 甲", "• 乙"].into_iter().map(String::from).collect::<Vec<_>>()
        );
    }

    #[test]
    fn notification_parses_is_read() {
        let v = json!({"Id": 5, "Title": "标题", "Body": "正文", "IsRead": false, "CreatedAt": "2024-01-02"});
        let n = Notification::parse(&v);
        assert_eq!(n.id, 5);
        assert!(!n.is_read);
        assert_eq!(n.body, "正文");
    }

    #[test]
    fn shop_parses_items_and_coin_at_top_level() {
        let v = json!({"Coin": 42, "Items": [{"Key": "k1", "Name": "道具甲", "Description": "说明", "Price": 10, "Owned": 1}]});
        let shop = parse_shop(&v);
        assert_eq!(shop.coin, 42);
        assert_eq!(shop.items.len(), 1);
        assert_eq!(shop.items[0].name, "道具甲");
        assert_eq!(shop.items[0].description, "说明");
    }

    #[test]
    fn owned_items_default_usable_to_false_and_skip_zero_quantity() {
        let v = json!({"Data": [
            {"Key": "comic_quota_50", "Name": "漫画额度卡", "Description": "+50", "Quantity": 2, "Usable": true},
            {"Key": "rename_card", "Name": "改名卡", "Description": "改一次名字", "Quantity": 1},
            {"Key": "empty", "Name": "已用完", "Quantity": 0, "Usable": true}
        ]});
        let items = parse_owned_items(&v);
        assert_eq!(items.len(), 2);
        assert!(items[0].usable);
        assert!(!items[1].usable);
        assert_eq!(items[1].key, "rename_card");
    }

    #[test]
    fn comments_resolve_user_names_and_nested_replies() {
        let v = json!({
            "Users": {"9": {"UserName": "甲"}, "10": {"UserName": "乙"}},
            "Commentaries": {
                "1": {"UserId": 9, "Content": "<p>评论内容</p>", "CreatedAt": "2024-01-01", "Replies": [2]},
                "2": {"UserId": 10, "Content": "回复内容", "CreatedAt": "2024-01-02"},
            },
            "Data": [{"Id": 1}],
        });
        let page = parse_comments(&v, 1, 0);
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].user_name, "甲");
        assert_eq!(page.items[0].content, "评论内容");
        assert_eq!(page.items[0].replies.len(), 1);
        assert_eq!(page.items[0].replies[0].user_name, "乙");
    }

    #[test]
    fn comments_reply_to_itself_is_skipped() {
        let v = json!({
            "Users": {},
            "Commentaries": {"1": {"UserId": 1, "Content": "x", "Replies": [1, 2]}, "2": {"UserId": 1, "Content": "y", "Replies": ["2"]}},
            "Data": [{"Id": 1}],
        });
        let page = parse_comments(&v, 1, 0);
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].replies.len(), 1);
        assert_eq!(page.items[0].replies[0].id, 2);
        assert!(page.items[0].replies[0].replies.is_empty());
    }

    #[test]
    fn comments_reply_cycle_terminates() {
        // A -> B -> A 互相引用: 每棵树里每条只出现一次
        let v = json!({
            "Users": {},
            "Commentaries": {"1": {"UserId": 1, "Content": "a", "Replies": [2]}, "2": {"UserId": 1, "Content": "b", "Replies": [1]}},
            "Data": [{"Id": 1}, {"Id": 2}],
        });
        let page = parse_comments(&v, 1, 0);
        assert_eq!(page.items.len(), 2);
        assert_eq!(page.items[0].replies.len(), 1);
        assert!(page.items[0].replies[0].replies.is_empty());
        assert_eq!(page.items[1].id, 2);
        assert_eq!(page.items[1].replies[0].id, 1);
        assert!(page.items[1].replies[0].replies.is_empty());
    }

    #[test]
    fn comments_fallback_user_name_when_missing() {
        let v = json!({"Users": {}, "Commentaries": {"1": {"UserId": 1, "Content": "x"}}, "Data": [{"Id": 1}]});
        let page = parse_comments(&v, 1, 0);
        assert_eq!(page.items[0].user_name, "用户");
    }

    #[test]
    fn comments_parse_upstream_data_reply_and_can_delete() {
        let v = json!({
            "Users": {"9": {"UserName": "甲"}, "10": {"UserName": "乙"}},
            "Commentaries": {
                "1": {"UserId": 9, "Content": "主评", "CreatedAt": "2026-10-01", "CanEdit": false},
                "2": {"UserId": 10, "Content": "回复", "CreatedAt": "2026-10-02", "ReplyId": 1, "CanEdit": true}
            },
            "Data": [{"Id": 1, "Reply": [2]}]
        });
        let page = parse_comments(&v, 1, 9);
        assert!(page.items[0].can_delete);
        assert_eq!(page.items[0].replies.len(), 1);
        assert_eq!(page.items[0].replies[0].reply_to_name, "甲");
        assert!(page.items[0].replies[0].can_delete);
    }

    #[test]
    fn book_info_and_my_info_parse_new_fields() {
        let info = BookInfo::parse(&json!({
            "Book": {"Id": 5, "Title": "卷一", "CanDownload": true, "DownloadCost": 15}
        }));
        assert!(info.can_download);
        assert_eq!(info.download_cost, 15);

        let me = MyInfo::parse(&json!({
            "UserName": "u", "Level": 4, "UnreadDirectMessageCount": 3,
            "Growth": {"Coin": 9, "Exp": 120, "ComicQuota": 50, "ComicQuotaToday": 12, "CurrentLevelExp": 100, "NextLevelExp": 250}
        }));
        assert_eq!((me.exp, me.comic_quota, me.comic_quota_today, me.current_level_exp, me.next_level_exp, me.unread_direct_messages), (120, 50, 12, 100, Some(250), 3));
    }

    #[test]
    fn notification_parses_action_targets() {
        let book = Notification::parse(&json!({"Id": 1, "Action": {"Type": "open_book", "Data": {"book_id": 42}}}));
        assert_eq!(book.action, Some(NotificationAction::OpenBook(42)));
        let ann = Notification::parse(&json!({"Id": 2, "Action": {"Type": "open_announcement", "Data": {"announcement_id": 8}}}));
        assert_eq!(ann.action, Some(NotificationAction::OpenAnnouncement(8)));
        let thread = Notification::parse(&json!({"Id": 3, "Action": {"Type": "open_community_thread", "Data": {"thread_id": 9, "reply_id": 77}}}));
        assert_eq!(thread.action, Some(NotificationAction::OpenCommunityThread { thread_id: 9, reply_id: Some(77) }));
        let unknown = Notification::parse(&json!({"Id": 4, "Action": {"Type": "other", "Data": {}}}));
        assert_eq!(unknown.action, None);
    }

    #[test]
    fn shelf_pin_top_and_batch_ops_preserve_invariants() {
        let raw = shelf_fixture().raw;
        let pinned = pinned_top(raw.clone(), &ShelfRef::Book(3)).unwrap();
        assert_eq!(pinned.iter().find(|it| it["id"] == 3).unwrap()["index"], 0);
        let p: Vec<String> = vec!["f1".into()];
        let batch_moved = moved_many(raw.clone(), &[ShelfRef::Book(5), ShelfRef::Book(3)], &p).unwrap();
        assert_eq!(batch_moved.iter().find(|it| it["id"] == 5).unwrap()["index"], 0);
        assert_eq!(batch_moved.iter().find(|it| it["id"] == 3).unwrap()["index"], 1);
        let removed = removed_many(raw, &[ShelfRef::Book(5), ShelfRef::Folder("f1".into())]);
        assert!(!removed.iter().any(|it| it["id"] == 5 || it["id"] == "f1"));
        assert!(removed.iter().any(|it| it["id"] == 9));
    }

    #[test]
    fn series_calendar_ledger_forum_and_dm_parse() {
        let sl = parse_series_list(&json!({"Data": [{"Name": "物语", "Count": 6, "LastUpdatedAt": "2026-10-10"}], "Page": 1, "TotalPages": 2}), 1);
        assert_eq!((sl.items[0].name.as_str(), sl.items[0].count, sl.total_pages), ("物语", 6, 2));

        let cal = parse_sign_in_calendar(&json!({"Year": 2026, "Month": 12, "Days": [{"SignDate": "2026-12-03T00:00:00Z", "Streak": 2, "Reward": 5}]}), 2026, 12);
        assert_eq!((cal.days.len(), cal.days[0].day, cal.days[0].streak), (1, 3, 2));

        let ledger = parse_ledger(&json!({"Page": 1, "TotalPages": 1, "Data": [{"SourceLabel": "下载消费", "Amount": -10, "Balance": 30, "OccurredAt": "2026-12-01"}]}), 1);
        assert_eq!((ledger.items[0].amount, ledger.items[0].balance), (-10, 30));

        assert_eq!(plain_to_html("第一行\n\n<script>"), "<p>第一行</p><p>&lt;script&gt;</p>");
        let feed = parse_forum_feed(&json!({
            "Boards": [{"Key": "all", "Title": "全部"}, {"Key": "chat", "Title": "杂谈", "TodayPosts": 2}],
            "Feed": [{"Id": 7, "BoardKey": "chat", "BoardName": "杂谈", "Title": "测试帖", "AuthorName": "某人", "Replies": 1, "Pinned": true}],
            "FeedPage": {"Page": 1, "TotalPages": 1}
        }), 1);
        assert_eq!((feed.boards.len(), feed.items[0].pinned, feed.items[0].replies), (1, true, 1));

        let detail = parse_forum_detail(&json!({
            "Id": 7, "BoardName": "杂谈", "Title": "测试帖", "AuthorName": "某人", "Content": "<p>正文</p>",
            "Liked": true, "Likes": 3, "RepliesPage": {"Page": 1, "TotalPages": 1},
            "ReplyItems": [{"Id": 10, "AuthorId": 2, "AuthorName": "乙", "Content": "顶", "ChildReplies": [
                {"Id": 11, "AuthorId": 3, "AuthorName": "丙", "Content": "同意", "ReplyTo": {"Id": 10, "AuthorName": "乙"}}
            ]}]
        }), 1, 3);
        assert_eq!(detail.replies.len(), 2);
        assert!(!detail.replies[0].can_delete && detail.replies[1].can_delete);
        assert_eq!(detail.replies[1].reply_to_name, "乙");

        let convs = parse_dm_conversations(&json!({"Items": [{"Peer": {"Id": 5, "UserName": "对方"}, "LastMessage": {"Id": 99, "Content": "你好"}, "UnreadCount": 2, "CanSend": true}], "HasMore": false}));
        assert_eq!((convs.items[0].peer_id, convs.items[0].unread_count), (5, 2));
        let msgs = parse_dm_messages(&json!({"Peer": {"Id": 5, "UserName": "对方"}, "Items": [{"Id": 99, "SenderId": 5, "Content": "你好"}], "HasMore": false, "CanSend": true}), 5);
        assert_eq!(msgs.items[0].content, "你好");
    }
}
