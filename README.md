<p align="center">
  <img src="docs/images/hero.webp" width="100%" alt="KinNovel — 轻书架 Kindle 原生客户端">
</p>

<p align="center">
  <a href="https://github.com/mmnnwjw/KinNovel/releases/latest"><img src="https://img.shields.io/github/v/release/mmnnwjw/KinNovel?style=flat-square&label=%E6%9C%80%E6%96%B0%E7%89%88%E6%9C%AC&color=18181b&labelColor=f4f4f5" alt="最新版本"></a>
  <a href="https://github.com/mmnnwjw/KinNovel/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/mmnnwjw/KinNovel/ci.yml?branch=main&style=flat-square&label=%E6%9E%84%E5%BB%BA&labelColor=f4f4f5" alt="构建"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/mmnnwjw/KinNovel?style=flat-square&label=%E8%AE%B8%E5%8F%AF&color=3f3f46&labelColor=f4f4f5" alt="许可"></a>
  <img src="https://img.shields.io/badge/%E5%B9%B3%E5%8F%B0-Kindle%20%2B%20KUAL-52525b?style=flat-square&labelColor=f4f4f5" alt="平台">
</p>

**KinNovel** 是 [轻书架](https://www.lightnovel.life) 的非官方 Kindle 原生客户端，通过 KUAL 启动并直接运行于 Kindle 原生系统之上。程序以 Rust 静态编译为单一可执行文件，无需 Python 或额外运行时环境。

## 预览

<p align="center">
  <img src="docs/images/showcase.webp" width="100%" alt="KinNovel 实机画面：书架、排版与注释、插图混排、阅读菜单">
</p>

## 功能

- **阅读与排版**：还原网页版样式（粗体、居中、引用、分隔线、注音），点正文「注」图标弹出注释；支持字号、字体粗细（`-4 ~ +4`，不改变分页位置）、行距、段间距、页边距、首行缩进、简繁转换及前后章预加载；插图点击全屏放大，支持「仍要加载」大原图与失败重试；支持目录与书签、章内进度条跳页、漫画（跨页 / 从右往左 / 画质切换 / 后台预加载 / 长按放大）以及一键横屏阅读。
- **书架与离线**：云端书架支持多级文件夹（新建、重命名、移动、删除）、书籍置顶与批量整理；发现页支持最新、排行、分类、小说排序与系列浏览，内置拼音 / 英文屏幕键盘搜书；书籍详情页支持消耗金币下载官方 EPUB（可选或新建目录）；章节、字体与图片本地缓存支持离线阅读，可在「我的 → 存储空间」清理。
- **社区与统计**：账号卡直达签到日历（支持补签卡、成长值、漫画免费额度与流水查询）；支持积分商城、消息通知（点击直达）、社区论坛、站内私信（含拉黑管理）与书籍评论区回复；本机记录每日阅读时长、页数与连续天数。
- **墨水屏与安全**：支持「流畅 / 经典」UI 刷新模式、PW5+ 翻页动画及阶数调节，可独立开关翻页 / 章首 / 插图页全刷与残影清理间隔（`0 ~ 30` 屏）；支持前光与色温调节、夜间模式（PW5 及更新机型硬件反色与专用波形）、休眠封面（兼容广告机，可选「经典」与「仅封面图片」风格）、6 位数字锁屏密码（连续输错延时保护），以及校验 SHA-256 与 Ed25519 签名的应用内更新。

## 安装与更新

### 运行要求

- 已越狱并安装 [KUAL](https://www.mobileread.com/forums/showthread.php?t=203326) 的 Kindle，固件 5.x，Paperwhite 2 及之后触屏机型（Kindle Touch 与 Paperwhite 1 内核较老，可能无法运行）。
- 静态链接单文件，5.16.3+ 硬浮点与早期软浮点固件通用。目前已在 Paperwhite 5 上实机测试，其余机型参考 KOReader 机型表适配。

### 安装步骤

1. 从 [Releases](https://github.com/mmnnwjw/KinNovel/releases/latest) 下载 `KinNovel-vX.Y.Z.zip` 并解压。
2. 用 USB 连接 Kindle，将 `KinNovel` 文件夹里的全部内容复制到 `extensions/kinnovel/`。
3. 在 KUAL 中启动 **KinNovel**，登录轻书架账号即可同步云端书架与进度（也可先点「先逛逛」，之后在「我的」里登录）。

### 应用内更新与 KUAL 工具箱

- **检查更新**：可在 KUAL「**KinNovel 工具箱 → 检查更新**」或应用内「**我的 → 关于**」检查更新；开启「自动检查更新」后发现新版本会在首页弹框提示一次。版本与安装包优先使用自建更新服务器、GitHub 备用，下载后校验 SHA-256 与 Ed25519 签名。
- **卸载**：可在 KUAL「**KinNovel 工具箱 → 卸载 KinNovel**」移除整个 `extensions/kinnovel/` 目录，不影响轻书架服务器上的数据。

> [!NOTE]
> 手动升级直接覆盖 `extensions/kinnovel/` 即可，账号、设置、进度、书签和缓存都会保留。从 v1.4 及更早版本升级时，`bin/config.json` 会自动迁移至 `data/` 并清理旧文件。

> [!TIP]
> **点击 KUAL 中的 KinNovel 后直接返回系统首页？**
> 请先在书库中运行一次 **Run Hotfix** 修复越狱权限后再试。如仍异常，请携带 `extensions/kinnovel/logs/kinnovel.log`（超过 512 KB 自动轮转为 `kinnovel.log.1`）、机型与固件版本提交 [Issues](https://github.com/mmnnwjw/KinNovel/issues)。

<details>
<summary><strong>应用目录说明</strong></summary>

| 目录 | 说明 |
|:--|:--|
| `extensions/kinnovel/data/` | 账号会话、配置（`settings.json`）、阅读进度、书签与阅读统计 |
| `extensions/kinnovel/cache/` | 已缓存的小说章节、字体、插图与漫画页面 |
| `extensions/kinnovel/screenshots/` | 全局截屏保存目录（PNG） |
| `extensions/kinnovel/logs/` | 运行日志（`kinnovel.log` 与 `kinnovel.log.1`） |

</details>

## 使用

| 操作 | 效果 |
|:--|:--|
| 长按当前视图左上角 | 全局截屏，按当前方向保存 PNG 至 `screenshots/` |
| 长按当前视图右下角 | 全局强制全屏刷新一次，清理残影（锁屏未验证与休眠时不响应） |
| 点屏幕右侧 / 左滑 | 下一页（漫画设「从右往左」时相反） |
| 点屏幕左侧 / 右滑 | 上一页（漫画设「从右往左」时相反） |
| 点屏幕中间 / 下滑 | 打开阅读菜单（目录与书签、字号、横竖屏、亮度、设置），上滑收起 |
| 菜单顶栏书签 / 进度条 | 加删当前页书签 / 章内快速跳页 |
| 点插图 / 长按漫画 | 全屏查看并缩放图片（可加载原图） |
| 点「注」/ 长按书签 | 弹出正文注释 / 在「目录与书签」中长按删除 |

<details>
<summary><strong>书架、列表与退出操作</strong></summary>

| 操作 | 效果 |
|:--|:--|
| 点击书籍 / 文件夹 | 打开书籍详情 / 进入文件夹（左上角箭头返回上一层） |
| 「＋ 新建文件夹」 | 在当前层级新建文件夹 |
| 长按书籍 / 文件夹 | 移动、移出书架，或重命名、删除文件夹 |
| 书架「整理」 | 进入批量整理模式，多选移动或移出书架 |
| 列表页上滑 / 下滑 | 下一页 / 上一页 |
| 「我的 → 退出」 | 退出并恢复 Kindle 原生界面 |

</details>

<details>
<summary><strong>屏幕键盘（拼音 / 英文 / 符号）</strong></summary>

| 操作 | 效果 |
|:--|:--|
| 「中 / 英」键 | 切换中文拼音与英文输入 |
| 点候选词 / 空格、回车、标点 | 输入指定候选词 / 上屏第一个候选词 |
| `←` / `→` | 候选词较多时翻页 |
| 「符号」键 / `Shift` | 切换符号面板 / 符号翻页或大小写 |
| 在 `，` `。` 键上向上滑 | 输入 `；` `：` |
| 长按退格 / 长按 `Shift` | 清空输入 / 锁定大写 |

</details>

<details>
<summary><strong>常用设置速览</strong>（「我的 → 设置」，亦可直接编辑 <code>data/settings.json</code>）</summary>

| 分组 | 主要设置项 |
|:--|:--|
| **阅读** | 正文字号、字体粗细（`-4 ~ +4`）、行距、段间距、页边距、首行缩进、简繁转换、屏幕方向、预加载前后章节 |
| **显示** | 夜间模式、UI 刷新模式（流畅 / 经典）、翻页动画与阶数、横屏握持、翻页全刷、章首时全刷、插图页自动全刷、残影清理间隔（`0 ~ 30` 屏）、休眠显示封面（重启生效）、休眠封面风格（经典 / 仅封面图片）、操作提示 |
| **内容** | 忽略日文书籍、忽略 AI 翻译、缓存上限（MB）、自动检查更新、6 位锁屏密码 |
| **漫画** | 翻页方向（从左往右 / 从右往左）、每页全刷、屏幕方向、画质（高清 / 标准）、预加载页数、漫画缓存（MB） |

</details>

> 首次进入书架、阅读、看漫画、屏幕键盘、目录与书签、查看插图或快捷操作提示时，会弹出一次操作说明：点「我知道了」不再弹出，点「感觉会忘记」则下次重启后再提示，可在「设置 → 显示 → 操作提示」关闭或重置。

## 参与开发

项目以 Rust Workspace 编写，设计文档见 [`rust/DESIGN.md`](rust/DESIGN.md)、[`rust/UI-DESIGN.md`](rust/UI-DESIGN.md) 与 [`rust/research-kindle-devices.md`](rust/research-kindle-devices.md)。

```bash
git clone --recursive https://github.com/mmnnwjw/KinNovel.git
cd KinNovel/rust
./build.sh host-test    # 运行测试
./build.sh kindle       # 构建 Kindle 程序 (armv7-unknown-linux-musleabihf)
./build.sh host         # 主机预览程序: kinnovel --preview out.pgm
```

构建需要 Rust、[cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild) 与 pip 安装的 `ziglang`。推送 `vX.Y.Z` 标签后 GitHub Actions 会自动测试、构建、签名并发布。早先 Python 版本保存在 [`legacy`](https://github.com/mmnnwjw/KinNovel/tree/legacy) 分支，欢迎提交 Pull Request。

## 致谢与许可

- 参考与组件：[LightNovelShelf/Web](https://github.com/LightNovelShelf/Web)、[FBInk](https://github.com/NiLuJe/FBInk)、[KOReader](https://github.com/koreader/koreader)、[kComics](https://github.com/lxdklp/kComics)、[rime-pinyin-simp](https://github.com/rime/rime-pinyin-simp)，第三方组件与完整许可见 [`THIRD-PARTY-NOTICES.md`](THIRD-PARTY-NOTICES.md)。
- 以 [GPLv3](LICENSE) 发布。轻书架上的内容、封面与字体归原站及权利人所有。
