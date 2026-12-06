//! 显示输出。上层只调用 `Display` trait; 刷新策略 (差分/残影预算/波形选择) 在 kn-ui, 这里只负责执行。

use kn_render::{Bitmap, Rect};

use crate::model::ModelCaps;
use crate::rotation::Rotation;

/// 波形。FbinkDisplay 负责映射到 FBInk 的 `WFM_*`; 平台不支持时降级:
/// Reagl → Gl16 → Gc16, A2 → Du → Gc16 (见 rust/research-kindle-devices.md 波形表)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Waveform {
    /// 由驱动自动选择
    Auto,
    /// 全灰阶, 用于界面更新与闪刷
    Gc16,
    /// 灰阶, 不闪, 用于文字较多的局部更新
    Gl16,
    /// 原生阅读器翻页波形 (MTK/新机型), 残影少
    Reagl,
    /// 快速黑白 + 少量灰, 按钮反馈/菜单
    Du,
    /// 最快, 只有黑白, 用于按下反馈
    A2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwipeDir {
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RefreshRequest {
    /// 需要刷新的区域 (屏幕坐标, 已裁剪到屏幕)
    pub rect: Rect,
    pub waveform: Waveform,
    /// 全刷 (闪烁黑白) 以清除残影
    pub flash: bool,
    /// MTK 原生翻页动画 (仅 `DeviceInfo::supports_swipe` 时生效, 否则忽略)
    pub swipe: Option<SwipeDir>,
}

impl RefreshRequest {
    /// FBInk 的 MTK 动画会强制 AUTO/PARTIAL, 真正的清理必须禁用动画。
    fn animation(&self, supports_swipe: bool) -> Option<SwipeDir> {
        if supports_swipe && !self.flash {
            self.swipe
        } else {
            None
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeviceInfo {
    pub width: u32,
    pub height: u32,
    /// 帧缓冲每行字节数 (KPW5 = 1248, 大于宽度)
    pub stride: usize,
    /// 帧缓冲每像素字节数: 1 = 8 位灰度 (绝大多数 Kindle); 3 = RGB24 (ColorSoft 彩屏);
    /// 4 = 32 位。上层始终画 L8, `present` 负责展开。
    pub bytes_per_pixel: usize,
    /// 屏幕 ppi (FBInk deviceQuirks.screenDPI: 167 / 212 / 300)
    pub dpi: u32,
    pub device_name: String,
    pub device_codename: String,
    pub platform: String,
    pub device_id: u32,
    pub is_mtk: bool,
    pub supports_reagl: bool,
    pub supports_swipe: bool,
    /// 触摸坐标变换 (来自 FBInkState)
    pub touch_swap_axes: bool,
    pub touch_mirror_x: bool,
    pub touch_mirror_y: bool,
    /// 帧缓冲当前的硬件旋转 (vInfo.rotate)。只用于日志: 各机型的 "正" 不同 (KPW5 竖屏是 3)
    pub fb_rota: u8,
    /// 机型能力 (KOReader 机型表); 未知机型 None
    pub caps: Option<ModelCaps>,
}

impl DeviceInfo {
    /// 有重力感应 (Oasis / Scribe), 可能倒着拿。
    pub fn has_gsensor(&self) -> bool {
        self.caps.is_some_and(|c| c.gsensor)
    }
}

pub trait Display {
    fn info(&self) -> &DeviceInfo;

    /// 把 `frame` 中 `req.rect` 区域写入帧缓冲并提交刷新; 返回刷新 marker。
    /// `frame` 与 `req.rect` 都是逻辑画面 (见 `set_rotation`; 横屏时宽高与 `info()` 互换)。
    /// 只拷贝 rect 内的行段 (按行 memcpy, 考虑 stride; 旋转时先在内存里转好)。
    fn present(&mut self, frame: &Bitmap, req: &RefreshRequest) -> std::io::Result<u32>;

    /// 等待某个 marker 完成 (闪刷后再做下一步时用); 超时由实现内部处理。
    fn wait_complete(&mut self, marker: u32);

    /// 屏幕被外部改写过 (锁屏/系统 UI) 后由上层调用, 实现可借此重新初始化 (fbink_reinit)。
    fn reinit(&mut self) -> std::io::Result<()> {
        Ok(())
    }

    /// 把屏幕上现在的画面读回 `out` (逻辑画面, 与 `present` 的帧同尺寸), 用来在它上面画弹窗而不重画背景
    /// (启动画面 / 屏保上的锁屏)。做不到时返回 false。
    fn read_back(&mut self, _out: &mut Bitmap) -> bool {
        false
    }

    /// 夜间模式 (上层画的是白字黑底)。支持硬件反色的实现可以让驱动反色显示并换用夜间波形;
    /// 默认什么都不做 (软件画好的黑底照常显示)。
    fn set_night(&mut self, _night: bool) {}

    /// 逻辑画面相对用户正拿的竖屏转了多少 (横屏阅读、Oasis / Scribe 倒拿)。实现保证上层画的帧在用户看来
    /// 是正的 (软件旋转); 之后 `present` 收到的帧是 `rotation.logical_size(info 宽高)`。
    fn set_rotation(&mut self, _rotation: Rotation) {}

    /// 当前的 `set_rotation`。
    fn rotation(&self) -> Rotation {
        Rotation::UPRIGHT
    }
}

/// 主机测试用显示: 内存帧 + 记录所有刷新请求。
pub struct MemoryDisplay {
    info: DeviceInfo,
    /// 面板方向的画面 (旋转后)
    pub screen: Bitmap,
    /// 逻辑坐标的刷新请求
    pub requests: Vec<RefreshRequest>,
    rotation: Rotation,
    row: Vec<u8>,
}

impl MemoryDisplay {
    pub fn new(width: u32, height: u32) -> Self {
        let info = DeviceInfo {
            width,
            height,
            stride: width as usize,
            bytes_per_pixel: 1,
            dpi: 300,
            device_name: "MemoryDisplay".to_string(),
            device_codename: "host".to_string(),
            platform: "host".to_string(),
            device_id: 0,
            is_mtk: false,
            supports_reagl: true,
            supports_swipe: false,
            touch_swap_axes: false,
            touch_mirror_x: false,
            touch_mirror_y: false,
            fb_rota: 0,
            caps: None,
        };
        let screen = Bitmap::new(width, height, 0xFF);
        MemoryDisplay {
            info,
            screen,
            requests: Vec::new(),
            rotation: Rotation::UPRIGHT,
            row: Vec::new(),
        }
    }
}

impl Display for MemoryDisplay {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn present(&mut self, frame: &Bitmap, req: &RefreshRequest) -> std::io::Result<u32> {
        if self.rotation == Rotation::UPRIGHT {
            copy_rect_rows(frame, &mut self.screen, req.rect);
        } else if let Some(rect) = req.rect.intersect(&frame.bounds()).filter(|r| !r.is_empty()) {
            let panel = (self.info.width, self.info.height);
            self.rotation.copy_region(frame, rect, &mut self.row);
            let pr = self.rotation.to_panel_rect(rect, panel);
            let stride = self.screen.stride();
            let dst = self.screen.data_mut();
            for (y, src) in self.row.chunks_exact(pr.w as usize).enumerate() {
                let off = (pr.y as usize + y) * stride + pr.x as usize;
                dst[off..off + src.len()].copy_from_slice(src);
            }
        }
        self.requests.push(*req);
        Ok(self.requests.len() as u32)
    }

    fn wait_complete(&mut self, _marker: u32) {}

    fn set_rotation(&mut self, rotation: Rotation) {
        self.rotation = rotation;
    }

    fn read_back(&mut self, out: &mut Bitmap) -> bool {
        if self.rotation != Rotation::UPRIGHT || out.width() != self.screen.width() || out.height() != self.screen.height() {
            return false;
        }
        out.blit(&self.screen, self.screen.bounds(), 0, 0);
        true
    }

    fn rotation(&self) -> Rotation {
        self.rotation
    }
}

/// 把 `frame` 中 `rect` 区域的每一行拷贝到 `dst` 的同一位置, 按各自 stride 寻址,
/// 不假设 `data().len() == width * height`。裁剪到两者边界的交集。
fn copy_rect_rows(frame: &Bitmap, dst: &mut Bitmap, rect: Rect) {
    let bounds = frame.bounds().intersect(&dst.bounds());
    let Some(bounds) = bounds else { return };
    let Some(rect) = rect.intersect(&bounds) else {
        return;
    };
    if rect.is_empty() {
        return;
    }
    let x0 = rect.x as usize;
    let w = rect.w as usize;
    let src_stride = frame.stride();
    let dst_stride = dst.stride();
    let src_data = frame.data();
    let dst_data = dst.data_mut();
    for y in rect.y..rect.bottom() {
        let y = y as usize;
        let src_off = y * src_stride + x0;
        let dst_off = y * dst_stride + x0;
        if src_off + w > src_data.len() || dst_off + w > dst_data.len() {
            continue;
        }
        dst_data[dst_off..dst_off + w].copy_from_slice(&src_data[src_off..src_off + w]);
    }
}

/// FBInk 实现 (静态链接, 见 build.rs 与 csrc/shim.c, 源自 spike-fbink)。
/// - 打开时 `is_quiet` / 日志走 syslog, 避免 FBInk 往 stdout 打印。
/// - 帧缓冲指针在初始化时获取一次并常驻。
#[cfg(target_os = "linux")]
pub struct FbinkDisplay {
    fbfd: std::os::raw::c_int,
    info: DeviceInfo,
    fb_ptr: *mut u8,
    fb_size: usize,
    fb_stride: usize,
    next_marker: u32,
    /// 帧缓冲内容此刻是按哪个朝向摆的 (启动时框架已按重力感应转好, 见 `assume_fb_upside_down`)
    fb_upside_down: bool,
    /// 逻辑画面相对用户正拿的竖屏的旋转 (`set_rotation`)
    rotation: Rotation,
    /// 逻辑画面相对帧缓冲的旋转 (= rotation 再扣掉帧缓冲本身的倒置)
    sw: Rotation,
    /// 软件旋转时的缓冲 (转好的区域)
    row: Vec<u8>,
    /// 可能还在进行的刷新, 见 `present`
    inflight: Vec<Inflight>,
    /// 提交前等待重叠的进行中刷新 (见 `present`); KN_EPDC_WAIT=0 关掉 (对比测试用)
    epdc_wait: bool,
    /// 启动时关掉了 MTK 驱动的自动 REAGL, 退出时要恢复
    auto_reagl_off: bool,
    /// `KN_REAGL_FULL=1`: MTK 上也让 REAGL 配 `UPDATE_MODE_FULL` (对比测试用, 默认 false 不改动现有 MTK 路径)
    reagl_full: bool,
    /// 可以用硬件夜间模式 (MTK, 8 位灰度; KN_HW_NIGHT=0 关掉, 对比测试用)
    hw_night_ok: bool,
    /// 硬件夜间模式开着: 写入帧缓冲时反色 (驱动再反回来), 波形换成夜间版
    hw_night: bool,
    /// 帧缓冲里的内容是在硬件反色下由我们写进去的 (存的是反色画面); 框架画的 (reinit 之后) 不是。见 `read_back`
    fb_inverted: bool,
    /// 启动时的硬件反色状态 (退出 / 崩溃后恢复, 见 [`restore_after_crash`])
    orig_inverted: bool,
}

#[cfg(target_os = "linux")]
impl FbinkDisplay {
    pub fn open() -> std::io::Result<Self> {
        use crate::ffi;

        let fbfd = unsafe { ffi::shim_fbink_open() };
        if fbfd < 0 {
            return Err(std::io::Error::from_raw_os_error(-fbfd));
        }
        let rc = unsafe { ffi::shim_fbink_init(fbfd, 0) };
        if rc < 0 {
            unsafe { ffi::shim_fbink_close(fbfd) };
            return Err(std::io::Error::from_raw_os_error(-rc));
        }

        let mut state = ffi::ShimState::default();
        unsafe { ffi::shim_get_state(fbfd, &mut state as *mut ffi::ShimState) };

        let mut fb_size: usize = 0;
        let fb_ptr = unsafe { ffi::shim_get_fb_pointer(fbfd, &mut fb_size as *mut usize) };
        if fb_ptr.is_null() {
            unsafe { ffi::shim_fbink_close(fbfd) };
            return Err(std::io::Error::other("fbink_get_fb_pointer failed"));
        }

        // 只认识 8 位灰度与 24/32 位 RGB (ColorSoft); 其它 (4/16 位, 只有非触屏老机型) 不支持
        let bytes_per_pixel = match state.bpp {
            8 => 1,
            24 => 3,
            32 => 4,
            other => {
                unsafe { ffi::shim_fbink_close(fbfd) };
                return Err(std::io::Error::other(format!("unsupported framebuffer depth: {other} bpp")));
            }
        };

        let is_mtk = state.is_mtk != 0;
        // ASSUMPTION (documented, see research-kindle-devices.md "4. FBInk API
        // 子集与 waveform 映射建议"): FBInk's `FBInkState` does not expose a
        // dedicated `isREAGL` bit, only `is_kindle_legacy` (deviceQuirks
        // isKindleLegacy: device uses the original einkfb EPDC API). KOReader's
        // `device.lua` defaults `isREAGL = yes` for every non-legacy Kindle
        // (including MTK/Bellatrix) and `no` only for legacy einkfb models, so
        // `!is_kindle_legacy` is the best available proxy for REAGL support
        // from FBInk alone. If FBInk ever exposes a direct REAGL/isREAGL flag,
        // switch to that instead of this proxy.
        // 已知机型直接用 KOReader 的 isREAGL (Touch / PaperWhite 1 没有 REAGL); 未知机型才用上面的推断
        let caps = ModelCaps::for_kindle(&state.device_name_str());
        let supports_reagl = caps.map_or(state.is_kindle_legacy == 0, |c| c.reagl);

        let info = DeviceInfo {
            width: state.view_width,
            height: state.view_height,
            stride: state.scanline_stride as usize,
            bytes_per_pixel,
            dpi: if state.screen_dpi > 0 { state.screen_dpi } else { 300 },
            device_name: state.device_name_str(),
            device_codename: state.device_codename_str(),
            platform: state.device_platform_str(),
            device_id: state.device_id,
            is_mtk,
            supports_reagl,
            supports_swipe: is_mtk,
            touch_swap_axes: state.touch_swap_axes != 0,
            touch_mirror_x: state.touch_mirror_x != 0,
            touch_mirror_y: state.touch_mirror_y != 0,
            fb_rota: state.current_rota,
            caps,
        };

        // MTK 驱动默认会把局部刷新悄悄升级成 REAGL (hwtcon auto_waveform_replacement), 我们选的 GC16/DU
        // 就不一定是实际用的波形了。KOReader 在所有 MTK Kindle 上启动时关掉它 (_MTK_ToggleFastMode(true)),
        // 退出时恢复。KN_AUTO_REAGL=1 保留驱动默认 (对比测试用)。
        let auto_reagl_off = is_mtk && std::env::var_os("KN_AUTO_REAGL").is_none_or(|v| v == "0")
            && unsafe { ffi::shim_mtk_toggle_auto_reagl(fbfd, 0) } >= 0;

        Ok(FbinkDisplay {
            fbfd,
            info,
            fb_ptr,
            fb_size,
            fb_stride: state.scanline_stride as usize,
            next_marker: 1,
            fb_upside_down: false,
            rotation: Rotation::UPRIGHT,
            sw: Rotation::UPRIGHT,
            row: Vec::new(),
            inflight: Vec::new(),
            epdc_wait: std::env::var_os("KN_EPDC_WAIT").is_none_or(|v| v != "0"),
            auto_reagl_off,
            reagl_full: std::env::var_os("KN_REAGL_FULL").is_some_and(|v| v == "1"),
            hw_night_ok: is_mtk && bytes_per_pixel == 1 && std::env::var_os("KN_HW_NIGHT").is_none_or(|v| v != "0"),
            // 框架 (系统深色模式) 可能已经开着硬件反色; 退出时恢复成启动时的样子
            hw_night: state.inverted_grayscale != 0,
            orig_inverted: state.inverted_grayscale != 0,
            fb_inverted: false,
        })
    }

    /// Waveform → FBInk WFM 模式号, 按机型降级 (见 research-kindle-devices.md):
    /// Reagl → Gl16 → Gc16。
    ///
    /// MTK (Bellatrix, PW5+) 机型: FBInk 把 `WFM_REAGL` (=4) 映射到 HWTCON 的
    /// GLR16 (验证见 spike-fbink 实测: REAGL 局部刷新 ~298ms 完成; Python 0.8.0
    /// `framebuffer.py` 同样对 MTK 翻页直接使用 REAGL/GLR16), 所以 MTK 上也
    /// 直接用 `WFM_REAGL`, 不要降级到 GL16。只有在 `!supports_reagl` (legacy
    /// einkfb 机型, 不支持 REAGL) 时才降级到 GL16。
    /// 重新取 FBInk 状态与帧缓冲映射 (reinit / fbink_set_fb_info 之后)。
    fn refresh_state(&mut self) {
        use crate::ffi;
        let mut state = ffi::ShimState::default();
        unsafe { ffi::shim_get_state(self.fbfd, &mut state as *mut ffi::ShimState) };
        let mut fb_size: usize = 0;
        let fb_ptr = unsafe { ffi::shim_get_fb_pointer(self.fbfd, &mut fb_size as *mut usize) };
        if !fb_ptr.is_null() {
            self.fb_ptr = fb_ptr;
            self.fb_size = fb_size;
            self.fb_stride = state.scanline_stride as usize;
            self.info.width = state.view_width;
            self.info.height = state.view_height;
            self.info.stride = state.scanline_stride as usize;
            self.info.fb_rota = state.current_rota;
        }
    }

    /// 本次刷新实际用的 (FBInk 波形选择子, UPDATE_MODE_FULL)。
    fn waveform_for(&self, req: &RefreshRequest) -> (std::os::raw::c_int, bool) {
        use crate::ffi::*;
        if self.hw_night {
            // KOReader (MTK 夜间): 翻页 GLKW16 + FULL (类似 REAGL, 不闪); 界面与闪刷 GCK16; 快速 DUNM
            return match req.waveform {
                _ if req.flash => (WFM_GCK16, true),
                Waveform::Reagl => (WFM_GLKW16, true),
                Waveform::Gc16 | Waveform::Gl16 => (WFM_GCK16, false),
                Waveform::Du => (WFM_DUNM, false),
                other => (self.map_waveform(other), false),
            };
        }
        let wfm = self.map_waveform(req.waveform);
        // i.MX 机型的 REAGL 必须配 UPDATE_MODE_FULL (fbink.c: "REAGL should always be paired with FULL",
        // 由调用方负责; KOReader 同样处理), REAGL 的 FULL 不闪。MTK 上 REAGL + PARTIAL 已实测正常, 保持不变
        // (可通过 `KN_REAGL_FULL=1` 开关对比测试)。
        (wfm, req.flash || (wfm == WFM_REAGL && (!self.info.is_mtk || self.reagl_full)))
    }

    /// 等待 `marker`, 返回后移出进行中列表; 失败记录返回码, 不将其当作完成证明。
    fn wait_marker(&mut self, marker: u32, why: &str) {
        let started = std::time::Instant::now();
        let rc = unsafe { crate::ffi::shim_wait_for_complete(self.fbfd, marker) };
        self.inflight.retain(|u| u.marker != marker);
        if rc < 0 {
            log::warn!("[epdc] wait {why} #{marker}: {:.1} ms, rc={rc}", started.elapsed().as_secs_f32() * 1e3);
        } else {
            log::debug!("[epdc] wait {why} #{marker}: {:.1} ms, rc={rc}", started.elapsed().as_secs_f32() * 1e3);
        }
    }

    /// 等与 `rect` (面板坐标) 重叠、可能还没刷完的刷新; `flash_only` 时只等闪刷。
    fn wait_overlapping(&mut self, rect: Rect, flash_only: bool) {
        let now = std::time::Instant::now();
        self.inflight.retain(|u| {
            let keep = now.duration_since(u.at) < INFLIGHT_MAX;
            if !keep {
                log::debug!("[epdc] expire #{} (completion unknown)", u.marker);
            }
            keep
        });
        let overlapping: Vec<u32> = self
            .inflight
            .iter()
            .filter(|u| (u.flash || !flash_only) && u.rect.intersect(&rect).is_some_and(|i| !i.is_empty()))
            .map(|u| u.marker)
            .collect();
        for m in overlapping {
            self.wait_marker(m, "overlap");
        }
    }

    fn map_waveform(&self, wf: Waveform) -> std::os::raw::c_int {
        use crate::ffi::*;
        match wf {
            Waveform::Auto => WFM_AUTO,
            Waveform::Gc16 => WFM_GC16,
            Waveform::Gl16 => WFM_GL16,
            Waveform::Du => WFM_DU,
            Waveform::A2 => WFM_A2,
            Waveform::Reagl => {
                if self.info.supports_reagl {
                    WFM_REAGL
                } else {
                    WFM_GL16
                }
            }
        }
    }
}

#[cfg(target_os = "linux")]
impl FbinkDisplay {
    /// 启动时帧缓冲已经按哪个朝向摆好。KOReader (Oasis / Scribe init) 的做法: 从倒拿状态启动时,
    /// 框架已把屏幕转成倒置, 直接当作 "本来就是倒置" (native_rotation_mode), 只翻转触摸; 之后转回正向时
    /// 才需要旋转画面。帧缓冲的 rotate 值不能用来判断 (各机型的 "正" 不同, KPW5 竖屏是 3)。
    pub fn assume_fb_upside_down(&mut self, upside_down: bool) {
        self.fb_upside_down = upside_down;
        self.set_rotation(self.rotation);
    }
}

/// MTK 翻页动画的阶数 (原生阅读器 12, 驱动上限 60): 越多越细腻, 动画也越长。设置项 `swipe_steps`。
static SWIPE_STEPS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(12);

pub fn set_swipe_steps(steps: u8) {
    SWIPE_STEPS.store(steps.clamp(2, 60), std::sync::atomic::Ordering::Relaxed);
}

/// 改过硬件反色时记下启动时的状态 ("0" / "1"), 正常退出时删除。
#[cfg(target_os = "linux")]
const RESTORE_FILE: &str = "/tmp/kinnovel_grayscale";

/// 上次运行异常退出 (崩溃 / 被杀) 后恢复显示驱动的全局状态: 硬件反色、MTK 自动 REAGL。
/// 启动脚本在程序非正常退出后调用 (`kinnovel --restore-display`), 否则系统界面会一直反色。
#[cfg(target_os = "linux")]
pub fn restore_after_crash() {
    use crate::ffi;
    let Ok(orig) = std::fs::read_to_string(RESTORE_FILE) else { return };
    let _ = std::fs::remove_file(RESTORE_FILE);
    unsafe {
        let fd = ffi::shim_fbink_open();
        if fd < 0 || ffi::shim_fbink_init(fd, 0) < 0 {
            return;
        }
        let rc = ffi::shim_set_hw_night(fd, (orig.trim() == "1") as i32);
        ffi::shim_mtk_toggle_auto_reagl(fd, 1);
        ffi::shim_fbink_close(fd);
        log::info!("[display] 已恢复硬件反色 = {} (rc {rc})", orig.trim());
    }
}

#[cfg(not(target_os = "linux"))]
pub fn restore_after_crash() {}

/// 框架恢复后刷新当前帧缓冲, 不走应用显示初始化 (不切换自动 REAGL / 硬件反色)。
#[cfg(target_os = "linux")]
pub fn refresh_system_screen() -> std::io::Result<()> {
    use crate::ffi;
    unsafe {
        let fd = ffi::shim_fbink_open();
        if fd < 0 {
            return Err(std::io::Error::from_raw_os_error(-fd));
        }
        let mut rc = ffi::shim_fbink_init(fd, 0);
        if rc >= 0 {
            // 全零区域表示整屏; GC16 + FULL 清掉应用留下的残影。
            rc = ffi::shim_refresh(fd, 0, 0, 0, 0, 2, 1, 0);
            if rc >= 0 {
                rc = ffi::shim_wait_for_complete(fd, ffi::shim_get_last_marker());
            }
        }
        ffi::shim_fbink_close(fd);
        if rc < 0 { Err(std::io::Error::from_raw_os_error(-rc)) } else { Ok(()) }
    }
}

#[cfg(not(target_os = "linux"))]
pub fn refresh_system_screen() -> std::io::Result<()> { Ok(()) }

/// 提交后可能还没刷完的一次刷新 (面板坐标)。
#[cfg(target_os = "linux")]
struct Inflight {
    marker: u32,
    rect: Rect,
    flash: bool,
    at: std::time::Instant,
}

/// 超过这么久的刷新一定已经完成 (最慢的整屏 GC16 闪刷 KPW5 实测约 0.5 s)。
#[cfg(target_os = "linux")]
const INFLIGHT_MAX: std::time::Duration = std::time::Duration::from_millis(1500);

// MTK_SWIPE_DIRECTION_INDEX_E (fbink.h ~534-542): DOWN=0, UP=1, LEFT=2,
// RIGHT=3 (matches Python `framebuffer.py`'s `SWIPE_MTK` table). Duplicated
// as plain constants here (rather than only in the linux-only `ffi` module)
// so `swipe_direction_code` is host-testable without an open `FbinkDisplay`.
const MTK_SWIPE_DIR_DOWN: u8 = 0;
const MTK_SWIPE_DIR_UP: u8 = 1;
const MTK_SWIPE_DIR_LEFT: u8 = 2;
const MTK_SWIPE_DIR_RIGHT: u8 = 3;

/// `SwipeDir` → FBInk `MTK_SWIPE_DIRECTION_INDEX_E`. Only `Left`/`Right` are
/// exposed on `SwipeDir` today (page-turn direction); kept as a free function
/// so it's unit-testable without needing an open `FbinkDisplay`.
/// `rotation` = 逻辑画面相对帧缓冲的旋转: 逻辑的 -x 方向在帧缓冲里依次是 -x, -y, +x, +y。
fn swipe_direction_code(dir: SwipeDir, rotation: Rotation) -> u8 {
    const TABLE: [u8; 4] = [MTK_SWIPE_DIR_LEFT, MTK_SWIPE_DIR_UP, MTK_SWIPE_DIR_RIGHT, MTK_SWIPE_DIR_DOWN];
    let base = match dir {
        SwipeDir::Left => 0,
        SwipeDir::Right => 2,
    };
    TABLE[(base + rotation.quarter_turns() as usize) % 4]
}

#[cfg(target_os = "linux")]
impl Display for FbinkDisplay {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn present(&mut self, frame: &Bitmap, req: &RefreshRequest) -> std::io::Result<u32> {
        use crate::ffi;

        let panel = (self.info.width, self.info.height);
        let (lw, lh) = self.sw.logical_size(panel);
        let Some(rect) = req.rect.intersect(&Rect::new(0, 0, lw, lh)) else {
            return Ok(0);
        };
        if rect.is_empty() || frame.width() != lw || frame.height() != lh {
            return Ok(0);
        }
        let rot = self.sw;
        let fb_rect = rot.to_panel_rect(rect, panel);

        // 新刷新和还在进行的刷新区域重叠时会撞在一起 (典型: 按下反馈的 DU 还没刷完, 抬手就跳页闪刷),
        // 闪刷之后旧画面仍留着淡淡的字 (KPW5 相机实拍: 发现页点开书籍详情, 封面旁留下列表行的书名)。
        // KOReader mxc_update 在 REAGL / GC16 / 整屏闪刷之前等上一次刷新完成; 它的界面刷新用 AUTO, 不受影响。
        // 我们界面也用 GC16, 照搬会让一帧里不相交的几个区域互相排队, 所以只等重叠的。
        // 按下反馈 (DU/A2) 只等重叠的闪刷 (闪刷不再就地等完, 见下), 其余不等, 保证跟手。
        // 放在写帧缓冲之前: 上一次刷新可能还没被驱动取走画面。
        if self.epdc_wait {
            self.wait_overlapping(fb_rect, matches!(req.waveform, Waveform::Du | Waveform::A2));
        }
        let (wfm, full) = self.waveform_for(req);

        // 只拷贝区域内的行段到映射的帧缓冲, 考虑 stride (frame 与 fb 的 stride 可能不同)。
        // 旋转时先在内存里把区域转好 (帧缓冲不宜逐像素跳着写)。
        // 8 位直接 memcpy; RGB 帧缓冲 (ColorSoft) 把灰度展开成 R=G=B。
        let w = fb_rect.w as usize;
        let bpp = self.info.bytes_per_pixel;
        let mut row = std::mem::take(&mut self.row);
        let upright = rot == Rotation::UPRIGHT;
        let (src_data, src_stride, src_x, src_y0) = if upright {
            (frame.data(), frame.stride(), rect.x as usize, rect.y as usize)
        } else {
            rot.copy_region(frame, rect, &mut row);
            (&row[..], w, 0, 0)
        };
        for i in 0..fb_rect.h as usize {
            let src_off = (src_y0 + i) * src_stride + src_x;
            if src_off + w > src_data.len() {
                continue;
            }
            let dst_off = (fb_rect.y as usize + i) * self.fb_stride + fb_rect.x as usize * bpp;
            if dst_off + w * bpp > self.fb_size {
                continue;
            }
            let src = &src_data[src_off..src_off + w];
            // SAFETY: dst_off + w*bpp <= fb_size (检查见上), fb_ptr 映射在 Drop 前一直有效
            let dst = unsafe { std::slice::from_raw_parts_mut(self.fb_ptr.add(dst_off), w * bpp) };
            match bpp {
                // 硬件夜间模式: 驱动会反色显示, 写入反色后的画面
                1 if self.hw_night => {
                    for (d, &v) in dst.iter_mut().zip(src) {
                        *d = !v;
                    }
                }
                1 => dst.copy_from_slice(src),
                3 => {
                    for (d, &v) in dst.chunks_exact_mut(3).zip(src) {
                        d.fill(v);
                    }
                }
                _ => {
                    for (d, &v) in dst.chunks_exact_mut(4).zip(src) {
                        d.copy_from_slice(&[v, v, v, 0xFF]);
                    }
                }
            }
        }
        self.row = row;
        self.fb_inverted = self.hw_night;
        let rect = fb_rect;

        // MTK 原生翻页动画, 仅在设备支持且上层要求时启用。
        let mut is_animated = 0;
        if let Some(dir) = req.animation(self.info.supports_swipe) {
            // 软件旋转时按帧缓冲的方向换算 (横屏时逻辑上的左右是帧缓冲的上下)
            let direction = swipe_direction_code(dir, rot);
            let steps = SWIPE_STEPS.load(std::sync::atomic::Ordering::Relaxed);
            let rc = unsafe { ffi::shim_mtk_set_swipe_data(direction, steps) };
            if rc == 0 {
                is_animated = 1;
            }
        }

        let rc = unsafe {
            ffi::shim_refresh(
                self.fbfd,
                rect.y as u32,
                rect.x as u32,
                rect.w,
                rect.h,
                wfm,
                if full { 1 } else { 0 },
                is_animated,
            )
        };
        if log::log_enabled!(log::Level::Debug) {
            log::debug!(
                "[epdc] request {:?}; FBInk config selector={} full={} animated={} rect={:?}, rc={} (valid animation -> AUTO/PARTIAL; physical AUTO waveform unknown)",
                req, if is_animated != 0 { ffi::WFM_AUTO } else { wfm }, full && is_animated == 0, is_animated, rect, rc
            );
        }
        if rc < 0 {
            return Err(std::io::Error::from_raw_os_error(-rc));
        }
        // 返回内核实际的 marker, wait_complete 才能真正等到这次刷新完成
        let marker = unsafe { ffi::shim_get_last_marker() };
        log::debug!("[epdc] submitted #{marker}");
        self.next_marker = marker;
        // KOReader 在 FULL 刷新提交后就地等它完成。我们一帧里常有几块不相交的区域闪刷 (清深色块),
        // 就地等会让它们排队 (关弹窗 0.74 s、打开书 1.2 s); 只记下来, 之后重叠的刷新 (含按下反馈) 再等。
        // REAGL / GLKW16 的 FULL 不闪, 不算闪刷
        self.inflight.push(Inflight { marker, rect: fb_rect, flash: req.flash, at: std::time::Instant::now() });
        Ok(marker)
    }

    fn wait_complete(&mut self, marker: u32) {
        self.wait_marker(marker, "explicit");
    }

    fn reinit(&mut self) -> std::io::Result<()> {
        use crate::ffi;
        let rc = unsafe { ffi::shim_fbink_reinit(self.fbfd) };
        if rc < 0 {
            return Err(std::io::Error::from_raw_os_error(-rc));
        }
        // 框架运行期间 (屏保) 可能改过这个全局开关, 重新关掉
        if self.auto_reagl_off {
            unsafe { ffi::shim_mtk_toggle_auto_reagl(self.fbfd, 0) };
        }
        // 屏保期间之前的刷新早已完成
        self.inflight.clear();
        // 硬件夜间模式由上层在进屏保前关掉、回来后重开 (见 kn-ui run), 这里不动
        self.refresh_state();
        // 屏保期间框架重画过屏幕, 帧缓冲里是正常 (未反色) 的画面
        self.fb_inverted = false;
        Ok(())
    }

    fn read_back(&mut self, out: &mut Bitmap) -> bool {
        // 只处理竖屏、8 位 (锁屏只在竖屏出现); 屏幕上看到的 = 帧缓冲内容, 我们在硬件反色下写的要反回来
        if self.sw != Rotation::UPRIGHT || self.info.bytes_per_pixel != 1 || out.width() != self.info.width || out.height() != self.info.height {
            return false;
        }
        let w = out.width() as usize;
        for y in 0..out.height() as usize {
            let off = y * self.fb_stride;
            if off + w > self.fb_size {
                return false;
            }
            // SAFETY: off + w <= fb_size, fb_ptr 映射在 Drop 前一直有效
            let src = unsafe { std::slice::from_raw_parts(self.fb_ptr.add(off), w) };
            let dst = &mut out.row_mut(y as u32)[..w];
            if self.fb_inverted {
                for (d, &s) in dst.iter_mut().zip(src) {
                    *d = !s;
                }
            } else {
                dst.copy_from_slice(src);
            }
        }
        true
    }

    fn set_night(&mut self, night: bool) {
        if !self.hw_night_ok || night == self.hw_night {
            return;
        }
        // 先记下启动时的状态: 程序崩溃 (panic = abort, Drop 不会跑) 后启动脚本据此恢复
        let _ = std::fs::write(RESTORE_FILE, if self.orig_inverted { "1" } else { "0" });
        let rc = unsafe { crate::ffi::shim_set_hw_night(self.fbfd, night as i32) };
        if rc < 0 {
            log::warn!("[epdc] 硬件夜间模式 {night}: rc {rc}");
        } else {
            log::debug!("[epdc] 硬件夜间模式 {night}: rc {rc}");
        }
        if rc >= 0 {
            self.hw_night = night;
            // fbink_set_fb_info 成功后已 reinit, 帧缓冲映射可能变了
            self.refresh_state();
        }
    }

    fn set_rotation(&mut self, rotation: Rotation) {
        self.rotation = rotation;
        // 帧缓冲本身已倒置时少转 180°
        self.sw = rotation.then(Rotation::new(if self.fb_upside_down { 2 } else { 0 }));
    }

    fn rotation(&self) -> Rotation {
        self.rotation
    }
}

#[cfg(target_os = "linux")]
impl Drop for FbinkDisplay {
    fn drop(&mut self) {
        use crate::ffi;
        unsafe {
            if self.auto_reagl_off {
                ffi::shim_mtk_toggle_auto_reagl(self.fbfd, 1);
            }
            if self.hw_night != self.orig_inverted {
                ffi::shim_set_hw_night(self.fbfd, self.orig_inverted as i32);
            }
            let _ = std::fs::remove_file(RESTORE_FILE);
            ffi::shim_fbink_close(self.fbfd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleaning_takes_priority_over_swipe_animation() {
        let mut req = RefreshRequest { rect: Rect::new(0, 0, 100, 200), waveform: Waveform::Gc16, flash: true, swipe: Some(SwipeDir::Left) };
        assert_eq!(req.animation(true), None);
        req.flash = false;
        assert_eq!(req.animation(true), Some(SwipeDir::Left));
        assert_eq!(req.animation(false), None);
    }

    #[test]
    fn memory_display_records_requests_and_copies_rect() {
        let mut d = MemoryDisplay::new(100, 50);
        let frame = Bitmap::new(100, 50, 0x00);
        let req = RefreshRequest {
            rect: Rect::new(10, 10, 20, 20),
            waveform: Waveform::Gc16,
            flash: false,
            swipe: None,
        };
        d.present(&frame, &req).unwrap();
        assert_eq!(d.requests.len(), 1);
        assert_eq!(d.requests[0].rect, req.rect);
        // outside the rect, screen should remain untouched (still 0xFF from new()).
        assert_eq!(d.screen.get(0, 0), 0xFF);
        // inside the rect, should now be 0x00 (copied from the all-black frame).
        assert_eq!(d.screen.get(15, 15), 0x00);
    }

    #[test]
    fn swipe_direction_maps_to_mtk_indices() {
        // MTK_SWIPE_DIRECTION_INDEX_E (fbink.h): DOWN=0, UP=1, LEFT=2, RIGHT=3.
        assert_eq!(swipe_direction_code(SwipeDir::Left, Rotation::UPRIGHT), 2);
        assert_eq!(swipe_direction_code(SwipeDir::Right, Rotation::UPRIGHT), 3);
        // 倒置: 左右互换; 向左转横拿 (q=1, 逻辑 x = 帧缓冲 y): 内容左移 = 帧缓冲里上移
        assert_eq!(swipe_direction_code(SwipeDir::Left, Rotation::new(2)), 3);
        assert_eq!(swipe_direction_code(SwipeDir::Left, Rotation::new(1)), 1);
        assert_eq!(swipe_direction_code(SwipeDir::Right, Rotation::new(1)), 0);
        assert_eq!(swipe_direction_code(SwipeDir::Left, Rotation::new(3)), 0);
    }

    #[test]
    fn memory_display_rotates_into_the_panel() {
        // 面板 4x6, 向左转横拿: 逻辑画面 6x4, 逻辑左上角的点落在面板右上角
        let mut d = MemoryDisplay::new(4, 6);
        d.set_rotation(Rotation::new(1));
        let mut frame = Bitmap::new(6, 4, 0xFF);
        frame.fill_rect(Rect::new(0, 0, 1, 1), 0);
        d.present(&frame, &RefreshRequest { rect: frame.bounds(), waveform: Waveform::Gc16, flash: false, swipe: None }).unwrap();
        assert_eq!(d.screen.get(3, 0), 0);
        assert_eq!(d.screen.get(0, 0), 0xFF);
    }
}
