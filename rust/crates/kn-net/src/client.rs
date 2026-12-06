//! Port of `bin/src/kinnovel/api.py`'s `ApiClient`: login/refresh-token over
//! plain HTTP, a response cache + in-flight request de-duplication layered
//! on top of `transport::SignalRClient`, and the typed-ish public methods
//! (`get_book_list`, `get_novel_content`, ...) the UI pages call.
//!
//! `Client` is cheap to clone (an `Arc` around the real state) and
//! `Send + Sync`; every method blocks the calling thread. The intended
//! caller is a `kn-ui` worker-pool thread, never the UI/render thread.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::error::NetError;
use crate::health::ServerHealth;
use crate::helpers::{self, dict_items, int_items};
use crate::http;
use crate::session::SessionStore;
use crate::stream;
use crate::transport::{SignalRClient, SignalRConfig};

/// Methods that are not safe to blindly retry/coalesce: replaying them on a
/// transport error could double-apply a side effect (buy an item twice,
/// post a comment twice, ...). Exact set ported from `api.py`'s
/// `NON_IDEMPOTENT_METHODS`.
const NON_IDEMPOTENT_METHODS: &[&str] = &[
    "BuyShopItem",
    "SignIn",
    "SaveBookShelf",
    "SaveReadPosition", // 位置快照不自动重试, 免得旧快照覆盖后续位置。
    "MarkNotifications",
    "ClearReadHistory",
    "PostComment",
    "ReplyComment",
    "DeleteComment",
    "SendDirectMessage",
    "UseSignMakeupCard",
    "UseShopItem",
    "UseRenameCard",
    "CreateCommunityThread",
    "CreateCommunityReply",
    "DeleteCommunityReply",
    "ToggleCommunityThreadLike",
    "ToggleCommunityThreadFavorite",
    "MarkDirectMessagesRead",
    "SetDirectMessageBlock",
];

fn is_non_idempotent(method: &str) -> bool {
    NON_IDEMPOTENT_METHODS.contains(&method)
}

fn now_epoch_secs() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs_f64()
}

#[derive(Clone)]
pub struct ClientConfig {
    pub server: String,
    pub strict_tls: bool,
    pub request_limit: u32,
    pub request_window: Duration,
    pub timeout: Duration,
    pub session_path: PathBuf,
    pub visitor_id: Option<String>,
}

impl Default for ClientConfig {
    fn default() -> Self {
        ClientConfig {
            server: "https://api.lightnovel.life".to_string(),
            strict_tls: true,
            request_limit: 9,
            request_window: Duration::from_millis(5500),
            timeout: Duration::from_secs(30),
            session_path: PathBuf::from("cache/session.json"),
            visitor_id: None,
        }
    }
}

enum InflightState {
    Pending,
    Done(Result<Value, NetError>),
}

struct Inflight {
    state: Mutex<InflightState>,
    cv: Condvar,
}

struct CacheEntry {
    expires: Instant,
    value: Value,
}

/// Re-login with the configured account after the refresh token died:
/// at most once every 10 minutes after a success, and only every 30 minutes
/// after a failure (a wrong password must not hammer the login endpoint --
/// the site bans accounts that send too many requests).
const RELOGIN_AFTER_OK: Duration = Duration::from_secs(10 * 60);
const RELOGIN_AFTER_FAIL: Duration = Duration::from_secs(30 * 60);

#[derive(Default)]
struct Relogin {
    generation: u64,
    last: Option<Instant>,
    ok: bool,
}

struct PositionUpdate {
    generation: u64,
    book_id: i64,
    chapter_id: i64,
    xpath: String,
    priority: i32,
}

#[derive(Default)]
struct PositionQueue {
    pending: VecDeque<PositionUpdate>,
    last: Option<(u64, i64, i64, String)>,
    running: bool,
}

/// The real client state, always reached through `Client`'s `Arc`. Split
/// out so `self_weak` can hand a `TokenProvider` closure a way to call back
/// into `get_access_token` without `Client::new` needing the hub before the
/// client exists (classic `Arc::new_cyclic` use).
struct Inner {
    strict_tls: bool,
    timeout: Duration,
    visitor_id: String,
    session: SessionStore,
    hub: Arc<SignalRClient>,
    refresh_lock: Mutex<()>,
    session_lock: Mutex<()>,
    generation: AtomicU64,
    positions: Mutex<PositionQueue>,
    shelf_lock: Mutex<()>,
    flight: Mutex<HashMap<String, Arc<Inflight>>>,
    cache: Mutex<HashMap<String, CacheEntry>>,
    health: ServerHealth,
    /// (email, SHA-256 hex of the password) saved by the app; used to log in
    /// again when both the access token and the refresh token are rejected.
    account: Mutex<Option<(String, String)>>,
    relogin: Mutex<Relogin>,
    /// The saved account was rejected by the login endpoint (see
    /// [`Client::take_account_rejected`]).
    account_rejected: AtomicBool,
}

/// Blocking, thread-safe API client. Cheap to `clone()` (shares one `Arc`),
/// `Send + Sync`. Mirrors `api.py`'s `ApiClient`.
#[derive(Clone)]
pub struct Client(Arc<Inner>);

impl Client {
    pub fn new(config: ClientConfig) -> Self {
        let session = SessionStore::load(config.session_path);
        let visitor_id = config.visitor_id.unwrap_or_else(crate::transport::random_hex_id);
        let server = config.server.clone();
        let strict_tls = config.strict_tls;
        let timeout = config.timeout;

        let inner = Arc::new_cyclic(|weak: &Weak<Inner>| {
            let weak_for_provider = weak.clone();
            let token_provider: crate::transport::TokenProvider = Arc::new(move || {
                match weak_for_provider.upgrade() {
                    Some(inner) => get_access_token(&inner),
                    None => Ok(None),
                }
            });
            let hub_config = SignalRConfig {
                server,
                strict_tls,
                request_limit: config.request_limit,
                request_window: config.request_window,
                timeout,
                visitor_id: visitor_id.clone(),
                ..SignalRConfig::default()
            };
            Inner {
                strict_tls,
                timeout,
                visitor_id,
                session,
                hub: SignalRClient::new(hub_config, Some(token_provider)),
                refresh_lock: Mutex::new(()),
                session_lock: Mutex::new(()),
                generation: AtomicU64::new(0),
                positions: Mutex::new(PositionQueue::default()),
                shelf_lock: Mutex::new(()),
                flight: Mutex::new(HashMap::new()),
                cache: Mutex::new(HashMap::new()),
                health: ServerHealth::default(),
                account: Mutex::new(None),
                relogin: Mutex::new(Relogin::default()),
                account_rejected: AtomicBool::new(false),
            }
        });
        Client(inner)
    }

    /// 下载任意 http(s) 资源 (字体、封面、插图), 使用与 API 相同的 TLS 设置。不经过限频
    /// (CDN 与 API 不同主机), 调用方自行控制并发。
    pub fn download(&self, url: &str, limit: usize) -> Result<Vec<u8>, NetError> {
        crate::http::download(url, limit, self.0.timeout, crate::stream::tls_config(self.0.strict_tls))
    }

    /// 同 [`Client::download`], 带进度回调 (`progress(已收到, 总长)` 返回 false 时放弃)。
    pub fn download_with(&self, url: &str, limit: usize, progress: &mut dyn FnMut(usize, Option<usize>) -> bool) -> Result<Vec<u8>, NetError> {
        crate::http::download_with(url, limit, self.0.timeout, crate::stream::tls_config(self.0.strict_tls), progress)
    }

    /// 官方 EPUB 下载 (`GET /api/book/download?bid=<book_id>`) 流式写入 `dest`。
    /// 401 时刷新/重登重试一次; 其它错误 (含扣费后中断) 绝不重试。
    pub fn download_book_epub(&self, book_id: i64, dest: &std::path::Path, progress: &mut dyn FnMut(usize, Option<usize>) -> bool) -> Result<(), NetError> {
        const EPUB_LIMIT: usize = 256 * 1024 * 1024;
        const EPUB_TIMEOUT: Duration = Duration::from_secs(60);
        let generation = self.generation();
        let mut token = self.get_access_token()?.ok_or_else(|| NetError::Auth("请先登录".into()))?;
        let url = format!("{}/api/book/download?bid={book_id}", self.0.hub.server());
        if let Some(dir) = dest.parent() {
            std::fs::create_dir_all(dir)?;
        }
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let mut tmp_name = dest.file_name().unwrap_or_default().to_os_string();
        tmp_name.push(format!(".tmp-kn{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
        let tmp = dest.with_file_name(tmp_name);

        let attempt = |tok: &str, progress: &mut dyn FnMut(usize, Option<usize>) -> bool| -> Result<(u16, Vec<u8>), NetError> {
            self.0.hub.rate_limit.wait();
            let mut file = std::fs::File::create(&tmp)?;
            let headers = [
                ("Accept", "application/octet-stream, application/json".to_string()),
                ("User-Agent", "KinNovel/1.0".to_string()),
                ("x-id", self.0.visitor_id.clone()),
                ("Authorization", format!("Bearer {tok}")),
            ];
            let res = http::download_to_writer(&url, &headers, EPUB_LIMIT, EPUB_TIMEOUT, self.tls_config(), &mut file, progress)?;
            if res.0 == 200 {
                use std::io::Write;
                file.flush()?;
                file.sync_all()?;
            }
            Ok(res)
        };

        let result = (|| -> Result<(), NetError> {
            let (mut status, mut body) = attempt(&token, progress)?;
            if status == 401 {
                self.write_in_session(generation, || {
                    self.0.session.set_many(vec![("Token", Value::String(String::new())), ("TokenUpdatedAt", json!(0))])
                })?;
                token = match self.refresh_access_token() {
                    Ok(Some(t)) => t,
                    _ if self.relogin(generation) => self.get_access_token()?.ok_or_else(|| NetError::Auth("登录已失效".into()))?,
                    Ok(None) => return Err(NetError::Auth("登录已失效".into())),
                    Err(e) => return Err(e),
                };
                (status, body) = attempt(&token, progress)?;
            }
            if status != 200 {
                return Err(parse_http_api_error(status, &body));
            }
            self.ensure_session(generation)?;
            std::fs::rename(&tmp, dest)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        self.0.health.record(&result.as_ref().map(|_| Value::Null).map_err(Clone::clone));
        result
    }

    pub fn set_server(&self, server: &str) {
        let new_server = server.trim_end_matches('/').to_string();
        if new_server != self.0.hub.server() && self.0.session.has_refresh_token() {
            // Different servers don't share tokens: don't hand an old
            // site's credentials to a new one.
            let _ = self.0.session.clear_credentials();
        }
        self.0.hub.set_server(&new_server);
    }

    pub fn server(&self) -> String {
        self.0.hub.server()
    }

    /// Account to log in with again when the session is lost (refresh token
    /// rejected), as (email, [`password_hash`]); `None` disables the
    /// automatic re-login.
    pub fn set_account(&self, account: Option<(String, String)>) {
        *self.0.account.lock().unwrap() = account;
    }

    pub fn user(&self) -> Option<Value> {
        self.0.session.get("User")
    }

    pub fn user_id(&self) -> i64 {
        self.user()
            .and_then(|u| u.get("Id").and_then(Value::as_i64))
            .unwrap_or(0)
    }

    /// 服务器最近不可用且还没到下一次探测时间: 自动请求 (后台刷新、进度上传、云端书架)
    /// 应直接用本地缓存。用户主动打开的页面照常请求。
    pub fn server_down(&self) -> bool {
        self.0.health.is_down()
    }

    /// 最近一次 API 请求因服务器故障失败 (可能已到探测时间)。
    pub fn server_degraded(&self) -> bool {
        self.0.health.degraded()
    }

    pub fn has_refresh_token(&self) -> bool {
        self.0.session.has_refresh_token()
    }

    fn tls_config(&self) -> Arc<rustls::ClientConfig> {
        stream::tls_config(self.0.strict_tls)
    }

    /// Device sleeps: drop the hub connection and stop the keepalive
    /// (saves the radio). Mirrors `api.py`'s `suspend()`.
    pub fn suspend(&self) {
        self.0.hub.close();
    }

    /// Device wakes: nothing to do immediately, the next `invoke()`
    /// reconnects lazily. Mirrors `api.py`'s `resume()`.
    pub fn resume(&self) {}

    /// Final shutdown: stop the hub for good (no further reconnects).
    pub fn shutdown(&self) {
        self.0.hub.shutdown();
    }

    // ---- plain HTTP (login / refresh token) ----

    fn http_call(
        &self,
        path: &str,
        payload: Option<Value>,
        method: &str,
        token: Option<&str>,
    ) -> Result<Value, NetError> {
        self.http_call_verdict(path, payload, method, token, &mut false)
    }

    /// Like `http_call`; `verdict` is set when the server itself refused the
    /// request (HTTP 2xx/3xx with `Success: false`), as opposed to an HTTP
    /// error page from the server or a proxy.
    fn http_call_verdict(
        &self,
        path: &str,
        payload: Option<Value>,
        method: &str,
        token: Option<&str>,
        verdict: &mut bool,
    ) -> Result<Value, NetError> {
        let result = self.http_call_inner(path, payload, method, token, verdict);
        self.0.health.record(&result);
        result
    }

    fn http_call_inner(
        &self,
        path: &str,
        payload: Option<Value>,
        method: &str,
        token: Option<&str>,
        verdict: &mut bool,
    ) -> Result<Value, NetError> {
        let server = self.0.hub.server();
        let mut full_path = path.to_string();
        let mut body = Vec::new();
        let mut headers: Vec<(&str, String)> = vec![
            ("Accept", "application/json".to_string()),
            ("User-Agent", "KinNovel/1.0".to_string()),
            ("x-id", self.0.visitor_id.clone()),
        ];
        if method == "GET" {
            if let Some(Value::Object(map)) = &payload {
                let parts: Vec<String> = map
                    .iter()
                    .map(|(k, v)| format!("{}={}", url_encode(k), url_encode(&value_to_query(v))))
                    .collect();
                if !parts.is_empty() {
                    full_path.push(if full_path.contains('?') { '&' } else { '?' });
                    full_path.push_str(&parts.join("&"));
                }
            }
        } else if let Some(p) = &payload {
            body = serde_json::to_vec(p).unwrap_or_default();
            headers.push(("Content-Type", "application/json".to_string()));
        }
        if let Some(t) = token {
            headers.push(("Authorization", format!("Bearer {t}")));
        }

        let mut response = None;
        for attempt in 0..2 {
            self.0.hub.rate_limit.wait();
            let resp = http::request(&server, &full_path, method, &headers, &body, self.0.timeout, self.tls_config())?;
            if resp.status == 429 && attempt == 0 {
                let retry_after = resp
                    .header("Retry-After")
                    .and_then(|v| v.parse::<f64>().ok())
                    .unwrap_or(5.0)
                    .clamp(1.0, 15.0);
                std::thread::sleep(Duration::from_secs_f64(retry_after));
                continue;
            }
            response = Some(resp);
            break;
        }
        let response = response.ok_or_else(|| NetError::network("HTTP 请求失败: 重试次数耗尽"))?;

        let content: Value = serde_json::from_slice(&response.body).map_err(|_| {
            if response.status >= 400 {
                NetError::api(format!("HTTP {}", response.status), response.status as i32)
            } else {
                let kind = response.header("Content-Type").unwrap_or("?").split(';').next().unwrap_or("?").trim().to_string();
                NetError::protocol(format!("响应不是 JSON (HTTP {}, {kind})", response.status))
            }
        })?;
        let Value::Object(obj) = &content else {
            return if response.status >= 400 {
                Err(NetError::api(format!("HTTP {}", response.status), response.status as i32))
            } else {
                Err(NetError::protocol("响应 JSON 不是对象"))
            };
        };
        let success = obj.get("Success").or_else(|| obj.get("success"));
        if response.status >= 400 || success == Some(&Value::Bool(false)) {
            let message = obj
                .get("Msg")
                .or_else(|| obj.get("msg"))
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| format!("HTTP {}", response.status));
            let status = obj
                .get("Status")
                .or_else(|| obj.get("status"))
                .and_then(Value::as_i64)
                .unwrap_or(response.status as i64);
            *verdict = response.status < 400;
            return Err(NetError::api(message, status as i32));
        }
        Ok(obj.get("Response").or_else(|| obj.get("response")).cloned().unwrap_or(Value::Null))
    }

    pub fn login(&self, email: &str, password: &str) -> Result<Value, NetError> {
        self.login_hashed(email, &password_hash(password))
    }

    /// Like [`Client::login`], with the password already hashed
    /// ([`password_hash`]; the server only ever sees the hash, so the app
    /// can store that instead of the password).
    pub fn login_hashed(&self, email: &str, hash: &str) -> Result<Value, NetError> {
        let generation = self.reset_session(None, false)?;
        self.login_inner(email, hash, false, generation)
    }

    /// 后台使用保存的账号; 不开启新会话, 因而不能撤销用户刚做出的退出。
    pub fn login_saved(&self) -> Result<Value, NetError> {
        let (generation, account) = {
            let _guard = self.0.session_lock.lock().unwrap();
            (self.generation(), self.account())
        };
        let (email, hash) = account.ok_or_else(|| NetError::network("未登录"))?;
        let result = self.login_inner(&email, &hash, false, generation);
        if matches!(result, Err(NetError::Auth(_))) {
            let _ = self.reset_session(Some(generation), true);
        }
        result
    }

    /// The account set with [`Client::set_account`], as (email, hash).
    pub fn account(&self) -> Option<(String, String)> {
        self.0.account.lock().unwrap().clone()
    }

    pub fn has_account(&self) -> bool {
        self.0.account.lock().unwrap().is_some()
    }

    /// The saved account was refused by the server (wrong password ...):
    /// forget it and the session, and raise the flag the app polls with
    /// [`Client::take_account_rejected`] to bring up its login page.
    pub fn reject_account(&self) {
        let _ = self.reset_session(None, true);
    }

    /// True once after [`Client::reject_account`].
    pub fn take_account_rejected(&self) -> bool {
        self.0.account_rejected.swap(false, Ordering::SeqCst)
    }

    /// Forgets the session (tokens + user) and the re-login account.
    pub fn logout(&self) -> Result<(), NetError> {
        self.reset_session(None, false).map(|_| ())
    }

    fn generation(&self) -> u64 {
        self.0.generation.load(Ordering::SeqCst)
    }

    fn ensure_session(&self, expected: u64) -> Result<(), NetError> {
        if self.generation() != expected {
            return Err(NetError::network("会话已改变"));
        }
        Ok(())
    }

    /// 串行化会话变更/落盘, 退出或切换账号后旧任务不再修改凭据或缓存。
    fn write_in_session<T>(&self, expected: u64, work: impl FnOnce() -> Result<T, NetError>) -> Result<T, NetError> {
        let _guard = self.0.session_lock.lock().unwrap();
        self.ensure_session(expected)?;
        work()
    }

    fn reset_session(&self, expected: Option<u64>, rejected: bool) -> Result<u64, NetError> {
        let (next, result) = {
            let _guard = self.0.session_lock.lock().unwrap();
            if let Some(exp) = expected {
                self.ensure_session(exp)?;
            }
            let next = self.0.generation.fetch_add(1, Ordering::SeqCst) + 1;
            self.set_account(None);
            self.0.account_rejected.store(rejected, Ordering::SeqCst);
            self.0.cache.lock().unwrap().clear();
            (next, self.0.session.clear_credentials())
        };
        self.0.hub.close();
        result.map(|()| next)
    }

    /// `nested` = called from the 401 handler: fetch the user straight from
    /// the hub so a second 401 can't recurse into another re-login.
    fn login_inner(&self, email: &str, hash: &str, nested: bool, generation: u64) -> Result<Value, NetError> {
        // The site answers HTTP 200 + `Success: false` with Status 401
        // ("密码错误") or 404 ("没有此用户"), checked against the live API
        // 2026-10-16. Only those verdicts mean the account itself is wrong;
        // HTTP error pages (proxy 403/404, 5xx) and rate limiting do not.
        let mut verdict = false;
        let response = self.http_call_verdict("/api/user/login", Some(json!({"email": email, "password": hash})), "POST", None, &mut verdict);
        self.ensure_session(generation)?;
        let credentials = response.map_err(|e| match e {
            NetError::Api { status: 401 | 404, message } if verdict => NetError::Auth(message),
            other => other,
        })?;
        self.write_in_session(generation, || self.store_credentials(&credentials))?;
        // The open hub connection (if any) was authorized with the old token.
        self.0.hub.close();
        let user = if nested {
            self.hub_invoke("GetMyInfo", json!({}), true, 0, generation)
        } else {
            self.get_my_info()
        };
        let user = match user {
            Ok(u) => u,
            Err(e) => {
                let _ = self.write_in_session(generation, || self.0.session.clear_credentials());
                return Err(e);
            }
        };
        self.write_in_session(generation, || self.0.session.set_many(vec![("User", user.clone())]))?;
        Ok(user)
    }

    fn store_credentials(&self, credentials: &Value) -> Result<(), NetError> {
        let Some(obj) = credentials.as_object() else {
            return Err(NetError::api("登录响应缺少凭据", 500));
        };
        let token = obj.get("Token").or_else(|| obj.get("token")).and_then(Value::as_str);
        let refresh = obj.get("RefreshToken").or_else(|| obj.get("refreshToken")).and_then(Value::as_str);
        let (Some(token), Some(refresh)) = (token, refresh) else {
            return Err(NetError::api("登录响应缺少 Token 或 RefreshToken", 500));
        };
        self.0.session.set_many(vec![
            ("Token", Value::String(token.to_string())),
            ("RefreshToken", Value::String(refresh.to_string())),
            ("TokenUpdatedAt", json!(now_epoch_secs())),
        ])
    }

    pub fn refresh_access_token(&self) -> Result<Option<String>, NetError> {
        let generation = self.generation();
        let Some(refresh) = self.0.session.get_str("RefreshToken").filter(|s| !s.is_empty()) else {
            return Ok(None);
        };
        let _guard = self.0.refresh_lock.lock().unwrap();
        self.ensure_session(generation)?;
        let token = self.0.session.get_str("Token").filter(|s| !s.is_empty());
        let updated = self.0.session.get("TokenUpdatedAt").and_then(|v| v.as_f64()).unwrap_or(0.0);
        if let Some(t) = &token {
            if now_epoch_secs() - updated < token_reuse_secs(t) {
                return Ok(Some(t.clone()));
            }
        }
        let response = self.http_call("/api/user/refresh_token", Some(json!({"token": refresh})), "POST", None);
        self.ensure_session(generation)?;
        match response {
            Ok(value) => match value.as_str() {
                Some(t) if !t.is_empty() => {
                    self.write_in_session(generation, || {
                        self.0.session.set_many(vec![
                            ("Token", Value::String(t.to_string())),
                            ("TokenUpdatedAt", json!(now_epoch_secs())),
                        ])
                    })?;
                    Ok(Some(t.to_string()))
                }
                _ => Ok(None),
            },
            Err(e) => {
                // A 401 just means this refresh attempt was rejected, not
                // that the refresh token itself is dead; only drop
                // credentials on an explicit "invalid" status.
                if e.is_refresh_invalid() {
                    let _ = self.write_in_session(generation, || self.0.session.clear_credentials());
                }
                Err(e)
            }
        }
    }

    pub fn get_access_token(&self) -> Result<Option<String>, NetError> {
        get_access_token(&self.0)
    }

    pub fn refresh_user(&self) -> Result<Option<Value>, NetError> {
        let generation = self.generation();
        if !self.has_refresh_token() {
            return Ok(None);
        }
        let user = self.get_my_info()?;
        self.write_in_session(generation, || self.0.session.set_many(vec![("User", user.clone())]))?;
        Ok(Some(user))
    }

    // ---- hub invoke: cache + in-flight de-dup + 401 refresh-and-retry ----

    fn flight_key(method: &str, params: &Value) -> String {
        format!("{method}:{}", canonical_json(params))
    }

    fn cache_get(&self, key: &str) -> Option<Value> {
        let mut cache = self.0.cache.lock().unwrap();
        match cache.get(key) {
            Some(entry) if Instant::now() < entry.expires => Some(entry.value.clone()),
            Some(_) => {
                cache.remove(key);
                None
            }
            None => None,
        }
    }

    fn cache_set(&self, key: String, value: Value, ttl: Duration) {
        let mut cache = self.0.cache.lock().unwrap();
        cache.insert(key, CacheEntry { expires: Instant::now() + ttl, value });
        evict_cache(&mut cache, Instant::now());
    }

    pub fn invoke(&self, method: &str, params: Value, priority: i32, cache_ttl: Duration) -> Result<Value, NetError> {
        self.invoke_ex(method, params, priority, cache_ttl, None)
    }

    pub fn invoke_ex(
        &self,
        method: &str,
        params: Value,
        priority: i32,
        cache_ttl: Duration,
        coalesce: Option<bool>,
    ) -> Result<Value, NetError> {
        let generation = self.generation();
        let coalesce = coalesce.unwrap_or(!is_non_idempotent(method));
        let key = if coalesce || !cache_ttl.is_zero() { Some(format!("{generation}:{}", Self::flight_key(method, &params))) } else { None };
        if !cache_ttl.is_zero() {
            if let Some(k) = &key {
                if let Some(cached) = self.cache_get(k) {
                    return Ok(cached);
                }
            }
        }
        if coalesce {
            let key = key.clone().unwrap();
            let (is_leader, entry) = {
                let mut flight = self.0.flight.lock().unwrap();
                if let Some(existing) = flight.get(&key) {
                    (false, existing.clone())
                } else {
                    let entry = Arc::new(Inflight { state: Mutex::new(InflightState::Pending), cv: Condvar::new() });
                    flight.insert(key.clone(), entry.clone());
                    (true, entry)
                }
            };
            if !is_leader {
                // Merge identical concurrent reads into one hub call; fall
                // back to a direct call if the leader takes implausibly
                // long rather than waiting forever (mirrors api.py's 50s
                // `entry["event"].wait(50)`).
                let state = entry.state.lock().unwrap();
                let (state, timeout_result) = entry
                    .cv
                    .wait_timeout_while(state, Duration::from_secs(50), |s| matches!(s, InflightState::Pending))
                    .unwrap();
                if timeout_result.timed_out() {
                    drop(state);
                    return self.invoke_direct(method, params, priority, generation);
                }
                return match &*state {
                    InflightState::Done(result) => result.clone(),
                    InflightState::Pending => unreachable!(),
                };
            }
            return self.invoke_leader(method, params, priority, cache_ttl, Some(key), generation);
        }
        self.invoke_leader(method, params, priority, cache_ttl, key, generation)
    }

    fn invoke_leader(
        &self,
        method: &str,
        params: Value,
        priority: i32,
        cache_ttl: Duration,
        key: Option<String>,
        generation: u64,
    ) -> Result<Value, NetError> {
        let result = self.invoke_direct(method, params, priority, generation);
        if let Some(k) = &key {
            if let Some(entry) = self.0.flight.lock().unwrap().remove(k) {
                let mut state = entry.state.lock().unwrap();
                *state = InflightState::Done(result.clone());
                entry.cv.notify_all();
            }
        }
        if let (Ok(value), false, Some(k)) = (&result, cache_ttl.is_zero(), &key) {
            let _ = self.write_in_session(generation, || {
                self.cache_set(k.clone(), value.clone(), cache_ttl);
                Ok(())
            });
        }
        result
    }

    fn invoke_direct(&self, method: &str, params: Value, priority: i32, generation: u64) -> Result<Value, NetError> {
        let dump = std::env::var_os("KN_DUMP_API").map(|p| (p, params.clone()));
        self.ensure_session(generation)?;
        let result = self.invoke_direct_inner(method, params, priority, generation);
        self.ensure_session(generation)?;
        self.0.health.record(&result);
        if let Some((path, params)) = dump {
            dump_call(&path, method, &params, &result);
        }
        result
    }

    fn hub_invoke(&self, method: &str, params: Value, retry: bool, priority: i32, generation: u64) -> Result<Value, NetError> {
        let connection = self.write_in_session(generation, || Ok(self.0.hub.generation()))?;
        self.0.hub.invoke_in_generation(method, params, true, None, retry, priority, connection)
    }

    fn invoke_direct_inner(&self, method: &str, params: Value, priority: i32, generation: u64) -> Result<Value, NetError> {
        let retry = !is_non_idempotent(method);
        match self.hub_invoke(method, params.clone(), retry, priority, generation) {
            Ok(v) => Ok(v),
            Err(e) if !e.is_unauthorized() => Err(e),
            Err(unauthorized_err) => {
                // Access token expired mid-flight: drop it, refresh, retry
                // exactly once on a fresh connection. Mirrors api.py's
                // `_invoke_direct`.
                self.write_in_session(generation, || {
                    self.0.session.set_many(vec![("Token", Value::String(String::new())), ("TokenUpdatedAt", json!(0))])
                })?;
                let failed = match self.refresh_access_token() {
                    Ok(Some(_)) => {
                        self.0.hub.close();
                        match self.hub_invoke(method, params.clone(), retry, priority, generation) {
                            Err(e) if e.is_unauthorized() => e,
                            other => return other,
                        }
                    }
                    Ok(None) => unauthorized_err,
                    Err(e) if e.is_unauthorized() || e.is_refresh_invalid() => e,
                    // Network trouble while refreshing: the session may be fine.
                    Err(e) => return Err(e),
                };
                // The session itself is gone (refresh token rejected, or the
                // server still says unauthorized with a fresh token): log in
                // again with the configured account and retry once.
                self.ensure_session(generation)?;
                if self.relogin(generation) {
                    return self.hub_invoke(method, params, retry, priority, generation);
                }
                Err(failed)
            }
        }
    }

    /// Logs in again with the configured account (rate-limited, see
    /// `RELOGIN_AFTER_*`). Concurrent callers wait for the one doing the
    /// login and then reuse its outcome. Returns whether a usable session
    /// exists afterwards.
    fn relogin(&self, generation: u64) -> bool {
        let Some((email, hash)) = self.0.account.lock().unwrap().clone() else {
            return false;
        };
        let mut state = self.0.relogin.lock().unwrap();
        if state.generation != generation {
            *state = Relogin { generation, ..Default::default() };
        }
        if let Some(last) = state.last {
            let wait = if state.ok { RELOGIN_AFTER_OK } else { RELOGIN_AFTER_FAIL };
            if last.elapsed() < wait {
                return state.ok;
            }
        }
        if self.ensure_session(generation).is_err() {
            return false;
        }
        state.last = Some(Instant::now());
        let mut rejected = false;
        state.ok = match self.login_inner(&email, &hash, true, generation) {
            Ok(_) => {
                log::info!("[net] 登录已失效, 已用保存的账号重新登录");
                true
            }
            Err(e) => {
                log::warn!("[net] 自动重新登录失败: {e}");
                // 账号或密码不对了 (例如在网站上改了密码): 再试也没用
                rejected = matches!(e, NetError::Auth(_));
                false
            }
        };
        let ok = state.ok;
        drop(state);
        if rejected {
            let _ = self.reset_session(Some(generation), true);
        }
        ok
    }

    // ---- public catalogue methods (mirrors api.py 1:1) ----

    pub fn get_book_list(
        &self,
        page: i64,
        size: i64,
        keywords: Option<&str>,
        order: &str,
        ignore_japanese: bool,
        ignore_ai: bool,
        category_id: Option<i64>,
    ) -> Result<Value, NetError> {
        let mut params = helpers::object(vec![
            ("Page", json!(page)),
            ("Size", json!(size)),
            ("Order", json!(order)),
            ("IgnoreJapanese", json!(ignore_japanese)),
            ("IgnoreAI", json!(ignore_ai)),
        ]);
        if let Some(k) = keywords {
            params["KeyWords"] = json!(k);
        }
        if let Some(c) = category_id {
            params["CategoryId"] = json!(c);
        }
        let result = self.invoke("GetBookList", params, 0, Duration::ZERO)?;
        Ok(helpers::novel_data(result, "Data"))
    }

    pub fn get_book_categories(&self, book_type: &str) -> Result<Value, NetError> {
        let result = self.invoke("GetBookCategories", json!({"Type": book_type}), 0, Duration::from_secs(300))?;
        Ok(helpers::normalize_list(result, "Data"))
    }

    pub fn get_rank(&self, days: i64) -> Result<Value, NetError> {
        let result = self.invoke("GetRank", json!({"Days": days}), 0, Duration::ZERO)?;
        Ok(helpers::novel_data(result, "Data"))
    }

    pub fn get_announcement_list(&self, page: i64, size: i64) -> Result<Value, NetError> {
        let result = self.invoke(
            "GetAnnouncementList",
            json!({"Page": page, "Size": size}),
            0,
            Duration::from_secs(60),
        )?;
        Ok(helpers::normalize_data(result, "Data"))
    }

    pub fn get_announcement_detail(&self, announcement_id: i64) -> Result<Value, NetError> {
        self.invoke("GetAnnouncementDetail", json!({"Id": announcement_id}), 0, Duration::ZERO)
    }

    pub fn get_book_info(&self, book_id: i64) -> Result<Value, NetError> {
        self.invoke("GetBookInfo", json!({"Id": book_id}), 0, Duration::ZERO)
    }

    pub fn get_book_list_by_ids(&self, ids: &[i64], book_type: Option<&str>) -> Result<Value, NetError> {
        if ids.len() > 24 {
            return Err(NetError::api("单次最多请求 24 本书", 400));
        }
        let mut params = helpers::object(vec![("Ids", json!(ids))]);
        // Novels go through the default branch: the web client only sends
        // Type=Comic for a comic series. Sending Type=Novel makes the
        // server return an empty list.
        //   Some("Novel") -> default branch, comics dropped
        //   None          -> default branch, everything kept (shelf: novels + comic volumes)
        //   Some("Comic") -> Type=Comic, the server aggregates by series ({Data: [ComicListItem]})
        match book_type {
            Some(t) if t.eq_ignore_ascii_case("novel") => {
                let result = self.invoke("GetBookListByIds", params, 0, Duration::ZERO)?;
                Ok(helpers::novel_data(result, "Data"))
            }
            Some(t) => {
                params["Type"] = json!(t);
                let result = self.invoke("GetBookListByIds", params, 0, Duration::ZERO)?;
                Ok(helpers::normalize_list(result, "Data"))
            }
            None => {
                let result = self.invoke("GetBookListByIds", params, 0, Duration::ZERO)?;
                Ok(helpers::normalize_list(result, "Data"))
            }
        }
    }

    pub fn get_book_list_by_ids_chunked(
        &self,
        ids: &[i64],
        book_type: Option<&str>,
        chunk_size: usize,
    ) -> Result<Vec<Value>, NetError> {
        let size = chunk_size.max(1);
        let mut output = Vec::new();
        for chunk in ids.chunks(size) {
            if chunk.is_empty() {
                continue;
            }
            let result = self.get_book_list_by_ids(chunk, book_type)?;
            let list = match &result {
                Value::Object(obj) => obj.get("Data").or_else(|| obj.get("data")).cloned().unwrap_or(Value::Array(vec![])),
                other => other.clone(),
            };
            output.extend(dict_items(&list));
        }
        Ok(output)
    }

    pub fn get_books_by_series(
        &self,
        series_name: &str,
        page: i64,
        size: i64,
        order: &str,
        ignore_japanese: bool,
        ignore_ai: bool,
    ) -> Result<Value, NetError> {
        let params = json!({
            "SeriesName": series_name,
            "Page": page,
            "Size": size,
            "Order": order,
            "IgnoreJapanese": ignore_japanese,
            "IgnoreAI": ignore_ai,
        });
        let result = self.invoke("GetBooksBySeries", params, 0, Duration::ZERO)?;
        Ok(helpers::novel_data(result, "Data"))
    }

    pub fn get_novel_content(&self, book_id: i64, sort_num: i64, convert: Option<&str>, priority: i32) -> Result<Value, NetError> {
        let mut params = helpers::object(vec![("Bid", json!(book_id)), ("SortNum", json!(sort_num))]);
        if let Some(c) = convert {
            params["Convert"] = json!(c);
        }
        self.invoke("GetNovelContent", params, priority, Duration::ZERO)
    }

    /// `priority`: 0 = 交互级; 数字越大越让位给其它请求 (换章时的上传用后台优先级)。
    pub fn queue_read_position(&self, book_id: i64, chapter_id: i64, xpath: String, priority: i32) {
        // 在 UI 调用时入队, 不让线程调度或请求优先级改变同一本书的位置顺序。
        let _guard = self.0.session_lock.lock().unwrap();
        let generation = self.generation();
        let mut queue = self.0.positions.lock().unwrap();
        let key = (generation, book_id, chapter_id, xpath.clone());
        if !queue.running && queue.last.as_ref() == Some(&key) {
            return;
        }
        queue.pending.retain(|p| p.generation == generation && p.book_id != book_id);
        queue.pending.push_back(PositionUpdate { generation, book_id, chapter_id, xpath, priority });
        if queue.running {
            return;
        }
        queue.running = true;
        let net = self.clone();
        let spawned = std::thread::Builder::new().name("kn-progress".into()).spawn(move || loop {
            let next = {
                let mut queue = net.0.positions.lock().unwrap();
                match queue.pending.pop_front() {
                    Some(next) => next,
                    None => {
                        queue.running = false;
                        return;
                    }
                }
            };
            let xp = if next.xpath.is_empty() { "." } else { &next.xpath };
            let params = json!({"Bid": next.book_id, "Cid": next.chapter_id, "XPath": xp});
            match net.invoke_direct("SaveReadPosition", params, next.priority, next.generation) {
                Ok(_) => net.0.positions.lock().unwrap().last = Some((next.generation, next.book_id, next.chapter_id, next.xpath)),
                Err(e) => log::warn!("[net] 进度上传失败: {e}"),
            }
        });
        if let Err(e) = spawned {
            queue.running = false;
            log::warn!("[net] 无法启动进度上传: {e}");
        }
    }

    pub fn save_read_position(&self, book_id: i64, chapter_id: i64, xpath: &str, priority: i32) -> Result<Value, NetError> {
        let xpath = if xpath.is_empty() { "." } else { xpath };
        self.invoke(
            "SaveReadPosition", // 位置快照不自动重试, 免得旧快照覆盖后续位置。
            json!({"Bid": book_id, "Cid": chapter_id, "XPath": xpath}),
            priority,
            Duration::ZERO,
        )
    }

    pub fn get_read_history(&self) -> Result<Value, NetError> {
        let mut result = self.invoke("GetReadHistory", json!({}), 0, Duration::ZERO)?;
        if let Value::Object(obj) = &mut result {
            for key in ["Novel", "Comic"] {
                let ids = obj.get(key).cloned().unwrap_or(Value::Null);
                obj.insert(key.to_string(), json!(int_items(&ids)));
            }
        }
        Ok(result)
    }

    // ---- comics (web client `services/manga`) ----

    /// Comic series list. `order`: `latest` | `new` | `view`.
    /// Returns `{Data: [{Id, Title, Cover, Count, LastUpdatedAt}], TotalPages}`.
    pub fn get_comic_list(&self, page: i64, size: i64, order: &str) -> Result<Value, NetError> {
        let result = self.invoke("GetComicList", json!({"Page": page, "Size": size, "Order": order}), 0, Duration::ZERO)?;
        Ok(helpers::normalize_list(result, "Data"))
    }

    /// Novel search, as the web client's `pages/Search.vue`: `method` is one of
    /// `GetBookList` (fuzzy; exact = keywords wrapped in quotes), `GetBookListByTitle`,
    /// `GetBookListByAuthor`, `GetBookListByName` (series) or `GetBookListByTags`
    /// (comma-separated, AND). No `Order`: the server ranks the matches.
    pub fn search_books(&self, method: &str, keywords: &str, page: i64, size: i64, ignore_japanese: bool, ignore_ai: bool) -> Result<Value, NetError> {
        let params = json!({
            "Page": page,
            "Size": size,
            "KeyWords": keywords,
            "IgnoreJapanese": ignore_japanese,
            "IgnoreAI": ignore_ai,
        });
        let result = self.invoke(method, params, 0, Duration::ZERO)?;
        Ok(helpers::novel_data(result, "Data"))
    }

    /// Comic search (`SearchComicSeries`): same `Mode` values as the novel search
    /// (fuzzy | exact | title | author | name | tags), results aggregated by series
    /// (`{Data: [ComicListItem]}` like `GetComicList`).
    pub fn search_comic_series(&self, keywords: &str, mode: &str, page: i64, size: i64, ignore_japanese: bool, ignore_ai: bool) -> Result<Value, NetError> {
        let params = json!({
            "KeyWords": keywords,
            "Mode": mode,
            "Page": page,
            "Size": size,
            "IgnoreJapanese": ignore_japanese,
            "IgnoreAI": ignore_ai,
        });
        let result = self.invoke("SearchComicSeries", params, 0, Duration::ZERO)?;
        Ok(helpers::normalize_list(result, "Data"))
    }

    /// One batch of page image URLs of a comic chapter:
    /// `{Chapter: {Id, BookId, BookName, Title, SortNum, Total, Skip, Images}, ReadPosition?}`.
    /// The server only returns `ReadPosition` (`Position` = 1-based page) when `skip == 0`.
    pub fn get_comic_content(&self, chapter_id: i64, skip: i64, take: i64, priority: i32) -> Result<Value, NetError> {
        self.invoke("GetComicContent", json!({"Cid": chapter_id, "Skip": skip, "Take": take}), priority, Duration::ZERO)
    }

    pub fn clear_read_history(&self) -> Result<Value, NetError> {
        self.invoke("ClearReadHistory", json!({}), 0, Duration::ZERO)
    }

    pub fn get_my_info(&self) -> Result<Value, NetError> {
        self.invoke("GetMyInfo", json!({}), 0, Duration::ZERO)
    }

    pub fn get_notifications(&self, page: i64, size: i64) -> Result<Value, NetError> {
        let result = self.invoke("GetNotifications", json!({"Page": page, "Size": size}), 0, Duration::ZERO)?;
        Ok(helpers::normalize_data(result, "Data"))
    }

    pub fn mark_notifications(&self, ids: &[i64]) -> Result<Value, NetError> {
        self.invoke("MarkNotifications", json!({"Ids": ids}), 0, Duration::ZERO)
    }

    pub fn mark_all_notifications(&self) -> Result<Value, NetError> {
        self.invoke("MarkNotifications", json!({"All": true}), 0, Duration::ZERO)
    }

    pub fn get_book_shelf(&self) -> Result<Value, NetError> {
        // The shelf is written back as a full-table overwrite; normalize
        // only, never drop comics/folders here.
        let envelope = self.invoke("GetBookShelf", json!({}), 0, Duration::ZERO)?;
        match envelope {
            Value::Object(mut obj) => {
                let key = if obj.contains_key("data") { "data" } else { "Data" };
                let data = obj.get(key).cloned().unwrap_or(Value::Null);
                obj.insert(key.to_string(), Value::Array(dict_items(&data)));
                Ok(Value::Object(obj))
            }
            other => Ok(Value::Array(dict_items(&other))),
        }
    }

    /// 同一客户端的整表读改写串行执行, 并禁止跨会话写回。
    pub fn update_book_shelf(&self, version: &str, edit: impl FnOnce(Value) -> Result<Value, NetError>) -> Result<(), NetError> {
        let generation = self.generation();
        let _guard = self.0.shelf_lock.lock().unwrap();
        let current = self.invoke_direct("GetBookShelf", json!({}), 0, generation)?;
        let items = edit(current)?;
        self.invoke_direct("SaveBookShelf", json!({"data": items, "ver": version}), 0, generation)?;
        Ok(())
    }

    pub fn save_book_shelf(&self, items: Value, version: &str) -> Result<Value, NetError> {
        self.invoke("SaveBookShelf", json!({"data": items, "ver": version}), 0, Duration::ZERO)
    }

    pub fn sign_in(&self) -> Result<Value, NetError> {
        self.invoke("SignIn", json!({}), 0, Duration::ZERO)
    }

    pub fn get_shop(&self) -> Result<Value, NetError> {
        let result = self.invoke("GetShop", json!({}), 0, Duration::ZERO)?;
        Ok(helpers::normalize_list(result, "Data"))
    }

    pub fn get_my_items(&self) -> Result<Value, NetError> {
        let result = self.invoke("GetMyItems", json!({}), 0, Duration::ZERO)?;
        Ok(helpers::normalize_list(result, "Data"))
    }

    pub fn buy_shop_item(&self, key: &str, quantity: i64) -> Result<Value, NetError> {
        self.invoke("BuyShopItem", json!({"Key": key, "Quantity": quantity}), 0, Duration::ZERO)
    }

    pub fn use_shop_item(&self, key: &str) -> Result<Value, NetError> {
        self.invoke("UseShopItem", json!({"Key": key}), 0, Duration::ZERO)
    }

    pub fn use_rename_card(&self, user_name: &str) -> Result<Value, NetError> {
        self.invoke("UseRenameCard", json!({"UserName": user_name}), 0, Duration::ZERO)
    }

    pub fn get_comments(&self, comment_type: &str, target_id: i64, page: i64) -> Result<Value, NetError> {
        self.invoke("GetComments", json!({"Type": comment_type, "Id": target_id, "Page": page}), 0, Duration::ZERO)
    }

    pub fn get_series_list(&self, page: i64, size: i64, order: &str, ignore_japanese: bool, ignore_ai: bool, category_id: Option<i64>) -> Result<Value, NetError> {
        let mut params = helpers::object(vec![
            ("Type", json!("Novel")),
            ("Page", json!(page)),
            ("Size", json!(size)),
            ("Order", json!(order)),
            ("IgnoreJapanese", json!(ignore_japanese)),
            ("IgnoreAI", json!(ignore_ai)),
        ]);
        if let Some(c) = category_id {
            params["CategoryId"] = json!(c);
        }
        let result = self.invoke("GetSeriesList", params, 0, Duration::ZERO)?;
        Ok(helpers::normalize_list(result, "Data"))
    }

    pub fn post_comment(&self, comment_type: &str, target_id: i64, content: &str) -> Result<Value, NetError> {
        self.invoke("PostComment", json!({"Type": comment_type, "Id": target_id, "Content": content}), 0, Duration::ZERO)
    }

    pub fn reply_comment(&self, comment_type: &str, target_id: i64, content: &str, parent_id: i64, reply_id: Option<i64>) -> Result<Value, NetError> {
        let mut params = helpers::object(vec![
            ("Type", json!(comment_type)),
            ("Id", json!(target_id)),
            ("Content", json!(content)),
            ("ParentId", json!(parent_id)),
        ]);
        if let Some(rid) = reply_id {
            params["ReplyId"] = json!(rid);
        }
        self.invoke("ReplyComment", params, 0, Duration::ZERO)
    }

    pub fn delete_comment(&self, id: i64) -> Result<Value, NetError> {
        self.invoke("DeleteComment", json!({"Id": id}), 0, Duration::ZERO)
    }

    pub fn get_sign_in_calendar(&self, year: i32, month: u32) -> Result<Value, NetError> {
        self.invoke("GetSignInCalendar", json!({"Year": year, "Month": month}), 0, Duration::ZERO)
    }

    pub fn use_sign_makeup_card(&self, date: &str) -> Result<Value, NetError> {
        self.invoke("UseSignMakeupCard", json!({"Date": date}), 0, Duration::ZERO)
    }

    pub fn get_coin_log(&self, page: i64, size: i64) -> Result<Value, NetError> {
        let result = self.invoke("GetCoinLog", json!({"Page": page, "Size": size}), 0, Duration::ZERO)?;
        Ok(helpers::normalize_data(result, "Data"))
    }

    pub fn get_point_log(&self, page: i64, size: i64) -> Result<Value, NetError> {
        let result = self.invoke("GetPointLog", json!({"Page": page, "Size": size}), 0, Duration::ZERO)?;
        Ok(helpers::normalize_data(result, "Data"))
    }

    pub fn get_community_home(&self, board_key: &str, order: &str, page: i64, size: i64) -> Result<Value, NetError> {
        self.invoke(
            "GetCommunityHome",
            json!({"BoardKey": board_key, "SubCategoryKey": "", "KeyWords": "", "Order": order, "Scope": "all", "Page": page, "Size": size}),
            0,
            Duration::ZERO,
        )
    }

    pub fn get_community_feed(&self, board_key: &str, order: &str, page: i64, size: i64) -> Result<Value, NetError> {
        self.invoke(
            "GetCommunityFeed",
            json!({"BoardKey": board_key, "SubCategoryKey": "", "KeyWords": "", "Order": order, "Scope": "all", "Page": page, "Size": size}),
            0,
            Duration::ZERO,
        )
    }

    pub fn get_community_thread(&self, thread_id: i64, reply_page: i64, reply_size: i64, track_view: bool, focus_reply_id: Option<i64>) -> Result<Value, NetError> {
        let mut params = helpers::object(vec![
            ("ThreadId", json!(thread_id)),
            ("ReplyPage", json!(reply_page)),
            ("ReplySize", json!(reply_size)),
            ("TrackView", json!(track_view)),
        ]);
        if let Some(id) = focus_reply_id {
            params["FocusReplyId"] = json!(id);
        }
        self.invoke("GetCommunityThread", params, 0, Duration::ZERO)
    }

    pub fn create_community_thread(&self, board_key: &str, title: &str, content_html: &str) -> Result<Value, NetError> {
        self.invoke(
            "CreateCommunityThread",
            json!({"BoardKey": board_key, "SubCategoryKey": "", "Title": title, "ContentHtml": content_html}),
            0,
            Duration::ZERO,
        )
    }

    pub fn create_community_reply(&self, thread_id: i64, content: &str, reply_to_id: Option<i64>) -> Result<Value, NetError> {
        let mut params = helpers::object(vec![("ThreadId", json!(thread_id)), ("Content", json!(content))]);
        if let Some(id) = reply_to_id {
            params["ReplyToId"] = json!(id);
        }
        self.invoke("CreateCommunityReply", params, 0, Duration::ZERO)
    }

    pub fn delete_community_reply(&self, reply_id: i64) -> Result<Value, NetError> {
        self.invoke("DeleteCommunityReply", json!({"ReplyId": reply_id}), 0, Duration::ZERO)
    }

    pub fn toggle_community_thread_like(&self, thread_id: i64) -> Result<Value, NetError> {
        self.invoke("ToggleCommunityThreadLike", json!({"ThreadId": thread_id}), 0, Duration::ZERO)
    }

    pub fn toggle_community_thread_favorite(&self, thread_id: i64) -> Result<Value, NetError> {
        self.invoke("ToggleCommunityThreadFavorite", json!({"ThreadId": thread_id}), 0, Duration::ZERO)
    }

    pub fn get_direct_conversations(&self, before_message_id: Option<i64>, size: i64) -> Result<Value, NetError> {
        self.invoke(
            "GetDirectConversations",
            json!({"BeforeMessageId": before_message_id.unwrap_or(0), "Size": size}),
            0,
            Duration::ZERO,
        )
    }

    pub fn get_direct_messages(&self, peer_user_id: i64, before_message_id: Option<i64>, size: i64) -> Result<Value, NetError> {
        self.invoke(
            "GetDirectMessages",
            json!({"PeerUserId": peer_user_id, "BeforeMessageId": before_message_id.unwrap_or(0), "Size": size}),
            0,
            Duration::ZERO,
        )
    }

    pub fn send_direct_message(&self, recipient_user_id: i64, client_message_id: &str, content: &str) -> Result<Value, NetError> {
        self.invoke(
            "SendDirectMessage",
            json!({"RecipientUserId": recipient_user_id, "ClientMessageId": client_message_id, "Content": content}),
            0,
            Duration::ZERO,
        )
    }

    pub fn mark_direct_messages_read(&self, peer_user_id: i64, through_message_id: i64) -> Result<Value, NetError> {
        self.invoke(
            "MarkDirectMessagesRead",
            json!({"PeerUserId": peer_user_id, "ThroughMessageId": through_message_id}),
            0,
            Duration::ZERO,
        )
    }

    pub fn set_direct_message_block(&self, user_id: i64, is_blocked: bool) -> Result<Value, NetError> {
        self.invoke("SetDirectMessageBlock", json!({"UserId": user_id, "IsBlocked": is_blocked}), 0, Duration::ZERO)
    }
}

fn parse_http_api_error(status: u16, body: &[u8]) -> NetError {
    if let Ok(Value::Object(obj)) = serde_json::from_slice::<Value>(body) {
        let msg = obj
            .get("Msg")
            .or_else(|| obj.get("msg"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("HTTP {status}"));
        let code = obj.get("Status").or_else(|| obj.get("status")).and_then(Value::as_i64).unwrap_or(status as i64) as i32;
        return NetError::api(msg, code);
    }
    NetError::api(format!("HTTP {status}"), status as i32)
}

fn get_access_token(inner: &Arc<Inner>) -> Result<Option<String>, NetError> {
    {
        let _guard = inner.refresh_lock.lock().unwrap();
        let token = inner.session.get_str("Token").filter(|s| !s.is_empty());
        let updated = inner.session.get("TokenUpdatedAt").and_then(|v| v.as_f64()).unwrap_or(0.0);
        if let Some(t) = &token {
            if now_epoch_secs() - updated < token_reuse_secs(t) {
                return Ok(token);
            }
        }
    }
    if !inner.session.has_refresh_token() {
        return Ok(None);
    }
    match refresh_access_token_inner(inner) {
        Ok(opt) => Ok(opt),
        Err(e) => {
            if e.is_refresh_invalid() {
                // refresh_access_token 已在会话锁内清理, 此处不再写入。
                Ok(None)
            } else {
                Err(e)
            }
        }
    }
}

const CACHE_MAX: usize = 128;
const CACHE_KEEP: usize = 64;

/// 超过 `CACHE_MAX` 条时先删过期的, 还多就按到期时间删最早到期的, 留 `CACHE_KEEP` 条。
fn evict_cache(cache: &mut HashMap<String, CacheEntry>, now: Instant) {
    if cache.len() <= CACHE_MAX {
        return;
    }
    cache.retain(|_, e| e.expires > now);
    if cache.len() <= CACHE_KEEP {
        return;
    }
    let mut by_expiry: Vec<(Instant, String)> = cache.iter().map(|(k, e)| (e.expires, k.clone())).collect();
    by_expiry.sort_unstable();
    let excess = cache.len() - CACHE_KEEP;
    for (_, k) in by_expiry.into_iter().take(excess) {
        cache.remove(&k);
    }
}

/// 不是 JWT 或缺少时间字段时, 访问令牌拿到后复用的秒数 (与 api.py 相同)。
const TOKEN_REUSE_FALLBACK_SECS: f64 = 25.0;

/// 访问令牌从 `TokenUpdatedAt` (本机时间) 起可复用多少秒。JWT 取它自己的有效期
/// `exp - nbf` (没有 nbf 用 iat) 再提前 5 秒, 只用差值, 不和本机时钟比 (Kindle
/// 的时钟可能偏差几分钟)。2026-10 服务器的令牌有效期是 30 秒 → 25 秒, 与原来一致。
/// 解不出时用原来的 25 秒; 服务器提前作废时还有 401 → 刷新 → 重试兜底。
fn token_reuse_secs(token: &str) -> f64 {
    jwt_lifetime_secs(token).map(|life| (life - 5.0).max(0.0)).unwrap_or(TOKEN_REUSE_FALLBACK_SECS)
}

/// JWT 载荷里的 `exp - nbf` (或 `exp - iat`), 不验签名。
fn jwt_lifetime_secs(token: &str) -> Option<f64> {
    use base64::Engine;
    let mut parts = token.split('.');
    let (_header, payload, _sig) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let payload = payload.trim_end_matches('=');
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(payload).ok()?;
    let claims: Value = serde_json::from_slice(&bytes).ok()?;
    let exp = claims.get("exp")?.as_f64()?;
    let start = claims.get("nbf").and_then(Value::as_f64).or_else(|| claims.get("iat").and_then(Value::as_f64))?;
    let life = exp - start;
    (life.is_finite() && life > 0.0).then_some(life)
}

fn refresh_access_token_inner(inner: &Arc<Inner>) -> Result<Option<String>, NetError> {
    // `Client::refresh_access_token` is the single implementation; wrap
    // `inner` back into a `Client` handle (cheap: one Arc clone) so the
    // free-function token-provider closure and the public method share one
    // code path.
    Client(inner.clone()).refresh_access_token()
}

/// What the login endpoint expects instead of the password: its SHA-256,
/// lowercase hex (same as the web client).
pub fn password_hash(password: &str) -> String {
    sha256_hex(password)
}

fn sha256_hex(value: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(value.as_bytes());
    let digest = hasher.finalize();
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn value_to_query(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// Deterministic JSON text for use as a de-dup/cache key, independent of
/// object key insertion order (mirrors `api.py`'s
/// `json.dumps(params, sort_keys=True)`).
fn canonical_json(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let parts: Vec<String> = keys.iter().map(|k| format!("{:?}:{}", k, canonical_json(&map[*k]))).collect();
            format!("{{{}}}", parts.join(","))
        }
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(canonical_json).collect();
            format!("[{}]", parts.join(","))
        }
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_json_ignores_key_order() {
        let a = json!({"b": 1, "a": 2});
        let b = json!({"a": 2, "b": 1});
        assert_eq!(canonical_json(&a), canonical_json(&b));
    }

    fn jwt(claims: &Value) -> String {
        use base64::Engine;
        let enc = |v: &Value| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v.to_string());
        format!("{}.{}.c2ln", enc(&json!({"alg": "HS256", "typ": "JWT"})), enc(claims))
    }

    #[test]
    fn token_reuse_follows_jwt_lifetime() {
        // 服务器现在的令牌: nbf..exp 30 秒 → 复用 25 秒
        assert_eq!(token_reuse_secs(&jwt(&json!({"nbf": 1_000, "exp": 1_030, "iat": 1_000}))), 25.0);
        // 更长的有效期 (只看差值, 本机时钟无关; 已过期的旧时间戳也一样)
        assert_eq!(token_reuse_secs(&jwt(&json!({"iat": 100, "exp": 3_700}))), 3_595.0);
        // nbf 优先于 iat
        assert_eq!(token_reuse_secs(&jwt(&json!({"nbf": 10, "iat": 0, "exp": 70}))), 55.0);
        // 快到期 / 极短: 不复用
        assert_eq!(token_reuse_secs(&jwt(&json!({"nbf": 0, "exp": 3}))), 0.0);
    }

    #[test]
    fn token_reuse_falls_back_to_25_seconds() {
        for token in [
            "opaque-token".to_string(),
            "a.b.c".to_string(),
            "a.!!!.c".to_string(),
            jwt(&json!({"exp": 2_000_000_000})),
            jwt(&json!({"nbf": 100})),
            jwt(&json!({"nbf": 100, "exp": 50})),
            jwt(&json!({"nbf": "x", "exp": 130})),
            format!("{}.x", jwt(&json!({"nbf": 0, "exp": 30}))),
        ] {
            assert_eq!(token_reuse_secs(&token), 25.0, "{token}");
        }
    }

    #[test]
    fn token_reuse_tolerates_padding() {
        use base64::Engine;
        let payload = base64::engine::general_purpose::URL_SAFE.encode(json!({"nbf": 0, "exp": 30}).to_string());
        assert_eq!(token_reuse_secs(&format!("e30.{payload}.sig")), 25.0);
        let payload = base64::engine::general_purpose::URL_SAFE.encode(json!({"nbf": 0, "exp": 600}).to_string());
        assert!(payload.ends_with('='), "测试数据应带填充");
        assert_eq!(token_reuse_secs(&format!("e30.{payload}.sig")), 595.0);
    }

    #[test]
    fn cache_eviction_drops_expired_then_soonest() {
        let now = Instant::now();
        let mut cache = HashMap::new();
        let entry = |secs: u64| CacheEntry { expires: now + Duration::from_secs(secs), value: Value::Null };
        for i in 0..CACHE_MAX as u64 {
            cache.insert(format!("k{i}"), entry(10 + i));
        }
        cache.insert("newest".into(), entry(10_000));
        evict_cache(&mut cache, now);
        assert_eq!(cache.len(), CACHE_KEEP);
        assert!(cache.contains_key("newest"));
        assert!(cache.contains_key(&format!("k{}", CACHE_MAX - 1)));
        assert!(!cache.contains_key("k0"));

        // 过期的先删, 删完不超过上限就不再动未过期的
        let mut cache = HashMap::new();
        for i in 0..100 {
            cache.insert(format!("old{i}"), CacheEntry { expires: now, value: Value::Null });
        }
        for i in 0..40 {
            cache.insert(format!("live{i}"), entry(1));
        }
        evict_cache(&mut cache, now);
        assert_eq!(cache.len(), 40);
        assert!(cache.keys().all(|k| k.starts_with("live")));
    }

    #[test]
    fn sha256_matches_known_vector() {
        // sha256("") well-known test vector.
        assert_eq!(
            sha256_hex(""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }
}

/// 调试: `KN_DUMP_API=<文件>` 时把每次 hub 调用 (方法、参数、结果) 追加为一行 JSON, 用来核对真实响应的字段。
fn dump_call(path: &std::ffi::OsStr, method: &str, params: &Value, result: &Result<Value, NetError>) {
    use std::io::Write;
    let result = match result {
        Ok(v) => json!({ "ok": v }),
        Err(e) => json!({ "err": format!("{e:?}") }),
    };
    let line = json!({ "method": method, "params": params, "result": result });
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{line}");
    }
}
