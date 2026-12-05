# KinNovel (Rust) — 架构设计

> 状态: 已发布 (当前 v1.6.5)。Python 版 0.8.x 在 `legacy` 分支维护, 作为排版对拍基准。
> 各页面的界面规范见 [`UI-DESIGN.md`](UI-DESIGN.md), 机型差异见 [`research-kindle-devices.md`](research-kindle-devices.md)。

## 目标与现状

| 指标 | Python 0.8.0 (KPW5 实测) | 目标 | Rust 现状 (KPW5 实测) |
|---|---|---|---|
| 打开章节 (66k 字) | ~1.5 s (字体 0.47 + 分页 0.87) | < 0.3 s 首屏, 其余后台分页 | 首次解码字体 ~365 ms (之后读缓存的 `.ttf`) + 排版 ~56 ms; 离线/服务器故障时已缓存章节 ~70 ms 打开 |
| 翻页 | 41 ms (预渲染命中) / ~200 ms (冷) | < 30 ms / < 60 ms | 渲染 ~4 ms + 提交 6.5–9 ms (REAGL) |
| 待机 CPU | 9 ticks / 30 s | ≈ 0 | 单个 `poll()` 循环, 无事件时睡到下一分钟 (刷新时钟) |
| 安装体积 / 依赖 | 39 MB + 需要 πthon 37 MB | 单个静态二进制 < 10 MB | 静态 musl 二进制 ~5.5 MB (保留符号表供崩溃回溯), 发布包 ~2.8 MB, 无运行时依赖 |
| 机型 | 4 套自写 EPDC 协议, 3 套未实测 | FBInk 覆盖全部 Kindle 触屏机型 | FBInk + KOReader 机型表适配; 只有 KPW5 实机验证 |

## 总体结构 (cargo workspace `rust/`)

```
crates/
  kn-platform   设备层: FBInk FFI (显示/机型识别)、evdev 输入与手势、LIPC 电源事件、前光、机型差异 (model.rs)
  kn-render     L8 位图、字体 (WOFF2 解码 + 光栅化)、字形缓存、文字/图形绘制、图片解码与缩放 (设备上 WebP 走 libwebp)
  kn-text       章节 HTML → 块 → 断行 (禁则/字体回退) → 渐进分页; 进度 XPath 锚点
  kn-net        rustls + tungstenite 的 SignalR 客户端、会话、限流、交互/预取优先级、服务器熔断
  kn-ime        屏幕键盘的拼音输入引擎 (内嵌 Brotli 词库)
  kn-ui         立即模式页面、刷新调度 (RefreshScheduler)、命中区域、工作池、屏幕键盘、run 循环
  kn-app        二进制 `kinnovel`: 全部页面、存储 (store.rs, 兼容 Python 版目录与格式)、接口解析 (api.rs)、
                漫画缓存、书签/统计/更新检查/休眠封面/崩溃日志
```

依赖方向: app → ui → render/platform; app → text/net/ime。text、net、ime 不依赖 UI, 可在主机上单测。
原计划独立的 `kn-store` 最后放进了 `kn-app/src/store.rs`。`rust/spike-*` 是 Phase 0 的验证程序, 不在 workspace 内, 仅供参考。

## 线程模型

- **UI 线程** (主线程): `poll()` 等待 {触摸/按键 fd, 电源事件 fd, 工作池唤醒 eventfd, 下一分钟/计时器}; 处理手势 → 更新页面状态 → 渲染 → 刷新调度。所有 UI 状态只在此线程修改, 页面状态在页面结构体里, 没有全局变量。
- **工作池** (网络 3 个线程 + 本地 1 个线程, 每线程栈 4 MB): 网络请求与本地缓存读取/解析/解码分队列。章节分页在 UI 线程渐进完成。任务结果送回**发起它的那个页面实例** (`Page::on_message`), 页面实例已出栈时丢弃结果; 未开工的无副作用显示任务也可跳过, 写回进度等副作用任务仍执行。
- **网络**: `kn-net` 全部是阻塞调用, 由工作池线程调用。只有一条 SignalR 连接, 交互请求优先于预取; 连续网络错误/超时/502–504 时熔断, 30 s 后试探, 间隔翻倍到 5 min, 熔断期间章节读缓存、跳过进度上传和预取。
- 其它后台线程: 前光读写 (`lipc-set-prop` 合并)、每日更新检查、休眠封面预取。

## 显示与刷新 (参考 KOReader UIManager + FBInk)

- 页面每帧整屏重画到 L8 位图 (立即模式), 调度器和上一帧做差分, 只提交变化的区域。
- 刷新类型: `Ui` (流畅模式: 黑白 REAGL 机型用 REAGL, 彩屏与旧机型用 GL16; 经典模式: GC16)、`Turn` (翻页, REAGL 机型用 REAGL / GL16)、按下反馈、`Flash` (GC16 闪刷)、`Clean` (显式区域闪刷)。
- 调度器把差分按纵向间隔拆成最多 4 个区域分别刷新, 面积过大时覆盖整屏; 流畅模式使用 `REAGL` 切换整页/列表时, 若合并包围盒覆盖足够大且填充度达标则合为单次更新, 避免分段残影。默认流畅模式的 UI 不自动升级为闪刷; 可在「设置 → 显示 → UI 刷新模式」切换经典模式 (v1.6.4 的 GC16、面积预算和定点清理, 见 `kn-ui/src/refresh/classic.rs`), 即时生效。阅读预算独立于 UI 模式和 UI 反馈; 缺少新配置键 `ui_refresh_mode` 时默认流畅。
- 控件可通过 `Cx::request_clean` 请求原区域清理, 不依赖像素变化, 不被同帧翻页覆盖。小说注释与阅读菜单沿用此策略; 流畅模式的普通 UI 弹窗、键盘和设置分组使用非闪刷恢复。
- 小说根据当前页已就绪插图的裁剪后并集面积选择清理 (起始阈值 7.5%): 进入、离开和异步到达都重新评估, 同页时钟重绘不重复清理。`Page::refresh_hint` 在绘制后影响同帧计划, `presented` 在全部提交成功后记录内容。
- MTK 清理与动画互斥, 在显示层统一执行; 普通动画仍保留。动画会改写为 AUTO/PARTIAL, 所以阅读预算不套用 REAGL 折扣。流畅模式与插图清理已由用户在 KPW5 验收; 阅读 REAGL 配对保持原策略。
- 按钮按下立即反馈, 再执行动作 —— 解决"点了没反应"的墨水屏通病。流畅模式下小目标 (`< 0.8%` 屏) 整块反相 + A2, 整行列表项只在左侧留白画竖向指示条 + A2, 中大圆角按钮与卡片只画加粗边框 + DU, 避免整块封面或大块黑底反相留残影; 底部标签栏、主按钮、分段控件和提示条采用浅底/粗框/指示条设计, 不再大面积实心填黑。
- 流畅模式普通页面导航不主动闪刷, 经典模式保留夜间导航与弹窗/键盘清理规则; 切换主题和唤醒时整屏清理, 阅读页在章节排好后自己清理一次。
- 帧缓冲写入: 直接写 FBInk 映射的 framebuffer (考虑 line_length 填充); 24/32 bpp (ColorSoft) 展开灰度。
- 横屏 / 倒拿: 帧缓冲不转 (KOReader 在 Kindle 上同样软件旋转), 页面按逻辑画面画 (横屏时宽高互换),
  `FbinkDisplay::present` 用 `kn_platform::Rotation::copy_region` 把区域转好再写入, `InputReader` 把识别出的手势转回逻辑坐标
  (滑动方向一起转), MTK 翻页动画方向按帧缓冲换算。页面用 `Page::orientation` 声明方向, 运行时在进入页面和每次重绘前同步。
  KPW5 整屏横屏写入 ~32–37 ms (竖屏 ~5 ms): 8x8 字节块转置, 顺序读源图; Cortex-A53 上跨行跳着读很慢 (整屏只读 ~14 ms)。

## 文字渲染

- 章节字体是站点下发的混淆字体 (整套字形的码位置换), 只能用它本身来画正文。WOFF2 → TTF (`woff2-patched`) 解码后存成 `.ttf` 旁文件, 下次直接读; 解析/光栅化用 `skrifa` + `zeno`, 不用 FreeType。
- 字形缓存: (字体, 字号, 字形 id) → 8 bit 覆盖率位图; 绘制 = 查表 + alpha 混合 (NEON 自动向量化)。
- 每字回退: 章节字体缺字 → 系统字体 (`/usr/java/lib/fonts/STHeitiMedium.ttf` 等)。
- 分页渐进: 先排到目标页即可显示, 其余在后台继续, 页码显示为 "x/…" 直到排完。
- 排版必须与 Python 版一致: `tools/kn_text_golden.py` 生成的 golden 文件在主机测试里逐项对拍。

## 兼容性

- 机型/平台: FBInk 识别平台与触摸轴变换; 按键码、前光/色温、REAGL、方向感应等差异按 KOReader `device.lua` / `powerd.lua` 整理成 `kn-platform/src/model.rs` 的机型表, 未知机型回退到探测。
- 电源: 先沿用 `lipc-wait-event` 子进程监听 `com.lab126.powerd`; 框架进程只 SIGSTOP/SIGCONT 不杀; 电源键按下时先恢复框架, 让系统进入屏保的流程能走完 (见 `research-kindle-devices.md` §3)。
- 数据: 读写与 Python 版相同的 `cache/session.json`、`cache/progress/*.json`、章节/字体缓存, 从 0.8.x 升级不丢进度与登录。设置 (`data/settings.json`, 键名沿用 Python 版)、账号 (`data/account.json`, 只存密码的 SHA-256)、书签、阅读统计等放在 `data/`, 清理缓存和覆盖安装都不会动它们。1.4 及以前的 `bin/config.json` 在第一次启动时迁移过来 (`kn-app/src/account.rs`), 然后删除。

## 验证与发布

- Python 版作为基准: 断行/分页/进度锚点的 golden 数据, Rust 逐项对拍。
- 测试以日常行为、格式兼容和真实回归为主; 不在正式测试集保留一次性计时/截图导出脚手架, 不用超大数据或缩小线程栈做压力验收。内存预算、签名校验、更新恢复等保留少量代表性边界用例。
- 主机测试: `./build.sh host-test`; 主机预览: `kinnovel --preview out.pgm`, 配合 `KN_FAKE_DIR` 的模拟接口数据驱动真实页面。
- 每项功能在 KPW5 实机验收 (性能数字 + 截图), 联网测试严格限频。
- CI (`.github/workflows/ci.yml`): 每次推送跑主机单测并构建 armv7 程序。推送 `vX.Y.Z` 标签时 `release.yml` 构建发布包, 以 `docs/releases/vX.Y.Z.md` 为说明创建 GitHub Release。正式发布包只来自 CI (Windows 本地构建与 CI 构建的二进制不会逐字节相同)。

## Phase 0 结论 (KPW5 实测, 留作记录)

| 验证项 | 结果 | 选型 |
|---|---|---|
| 静态二进制 | 351 KB, 启动到输出 ~1 ms | `armv7-unknown-linux-musleabihf` + cargo-zigbuild; 主机构建也走 `cargo zigbuild --target x86_64-pc-windows-gnu`(ring 需要 C 编译器) |
| 章节字体 | 真实 WOFF2 纯 Rust 解码成功, 字形与 Pillow 一致; 两套字体加载 355 ms (Python 仅章节字体 ~470 ms); 冷页渲染 125 ms, 热页 44 ms(未优化 blit); 18 MB 峰值 | `woff2-patched` + `skrifa`/`read-fonts` + `zeno`, 全部 MIT/Apache, 无 FreeType |
| 网络 | TLS+negotiate+WS+握手+一次调用共 0.62 s, 1.6 MB 二进制, 1.7 MB RSS | 同步阻塞单连接: `rustls`(ring) + `webpki-roots` + `tungstenite` + `flate2`(miniz_oxide); JSON Hub 协议 + base64 gzip 即可, 不需要 MessagePack |
| 显示/输入 | FBInk 识别为 PW5/Bellatrix(id 1791), stride 1248; 整屏写入 4.7 ms + 提交 0.6 ms; REAGL/GL16/DU/A2 局部与 MTK 翻页动画均可用 (完成等待: A2 ~120 ms, DU ~210 ms, REAGL/GL16 ~300 ms, GC16 闪刷 ~365 ms); `fbink_input_scan` 正确识别触摸屏与电源键; 389 KB | FBInk 静态链接 (`FBINK_FOR_KINDLE`+`FBINK_MINIMAL`+`FBINK_WITH_INPUT`), C shim 暴露扁平结构体; 直接写 `fbink_get_fb_pointer` 映射内存 + `fbink_refresh`; 触摸用 libc 直读 evdev (注意 32 位 `timeval`); FBInk 日志关掉或走 syslog |

注意: 匿名可用的是 `GetLatestBookList`; `GetBookList` 需要登录。

## 阶段与版本

0. 可行性验证: 静态二进制、FBInk 显示/输入、WOFF2+CJK 渲染、TLS+SignalR。✅
1. 平台层 + 渲染层 + 刷新调度。✅
2. 文字引擎 (对拍 Python) + 阅读页。✅
3. 网络/存储 + 全部页面。✅
4. 打包 (KUAL 扩展, 与 Python 版缓存兼容), 发布 1.0.0。✅ (2026-10-10)

之后的版本:
- 1.1.0: 断网/服务器故障降级 (熔断、章节先显示缓存)、插图全屏查看、页面刷新策略调整。
- 1.2.0: 漫画、搜索 + 屏幕键盘拼音输入、阅读时调前光、多机型适配。1.2.1: 分区刷新与局部闪刷、圆角按下反馈。
- 1.3.0: 书签与章内跳页、书架文件夹与编辑、阅读统计、存储空间、休眠封面、更新检查、段间距、libwebp 解码、崩溃日志、Release 工作流。

真实接口已在服务器恢复后核对, 书架文件夹的新建、重命名、移动和写回已实现并实机验证。其它机型仍主要依靠机型表与主机测试, 只有 KPW5 实机验证。
