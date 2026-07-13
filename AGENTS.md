# AGENTS.md — Snip 截图工具知识库

> 给后续接手本项目的 AI / 协作者看的"踩坑与架构"笔记。优先读这里，能省下大量试错时间。

## 项目概览

Rust + egui/eframe 实现的 Snipaste 风格截图工具（Windows）。当前是 **MVP**：截图 / 框选 / 复制 / 贴图 / 取色已完成；**标注工具未做**。

- 作者：GuoJikun
- 工具链：Windows + `rustc stable` (MSVC)
- 构建：`cargo build` / `cargo build --release`
- 验收：`cargo build` 通过 + `cargo clippy` **零 warning**（CI 门槛）

## 目录结构

```
src/
  main.rs      # 入口：全局热键线程 + 消息泵 + dispatch 循环
  capture.rs   # GDI 抓取鼠标所在显示器（物理像素）
  overlay.rs   # 截图覆盖层：全屏透明窗 + 框选 + 放大镜 + 取色
  paste.rs     # 贴图浮动窗口：拖拽 / 滚轮缩放 / Esc 关闭
.harmes/plans/2026-07-13_snipaste-clone.md  # 完整实现计划
```

## 关键架构决策

1. **GUI 用 egui/eframe**，不是 Tauri。理由：纯 Rust、透明置顶覆盖层实现最省事。
2. **屏幕抓取用 `windows` crate 的 GDI `BitBlt`**，不依赖 `scrap`/`image` 抓取（`image` 仅作可选 PNG 保存预留，目前未接入）。
3. **多显示器策略：截鼠标所在屏幕**。`MonitorFromPoint(GetCursorPos())` + `GetDpiForMonitor(MDT_EFFECTIVE_DPI)` 换算逻辑坐标。
4. **截图/贴图的 eframe 窗口必须在主线程运行**（Windows 限制：eframe/winit 的 EventLoop 不能在非主线程创建）。主线程在 `mpsc` 上收事件，收到后直接调用 `overlay::run()` / `paste::run()`（阻塞直到窗口关闭），然后回到事件循环。热键线程负责消息泵 + 发送事件。
5. **截图结果在内存共享**：`Arc<Mutex<Option<PasteImage>>>` 存最近一次裁剪图，供 F3 贴图复用。
6. 热键触发期间用 `Arc<AtomicBool>` 防止重复截图。

## 关键技术陷阱（高频踩坑点）

> 这些是本项目实际编译/运行踩过的坑，改相关代码前务必先看。

### A. windows 0.58 的 import 路径
- `GetDpiForMonitor` 在 **`Win32::UI::HiDpi`** 模块下（虽由 `Win32_Graphics_Gdi` feature 门控，但命名空间是 HiDpi）。**不要**从 `Win32::Graphics::Gdi` 导入它。
- `HWND` / `POINT` 在 **`Win32::Foundation`**。
- `MonitorFromPoint` 在 **`Win32::Graphics::Gdi`**。
- `GetCursorPos` 在 `Win32::UI::WindowsAndMessaging`。
- 需要 features：`Win32_Foundation`, `Win32_Graphics_Gdi`, `Win32_UI_WindowsAndMessaging`, `Win32_UI_HiDpi`, `Win32_System_Threading`（见 `Cargo.toml`）。

### B. GDI 返回值
- `GetMonitorInfoW(...)` 返回 `BOOL`，**不能用 `?`**（用 `.ok()` 或 `.is_ok()`）。
- `BitBlt(...)` 返回 `BOOL`，也**不能 `?`**（当前代码未检查，可加 `.is_ok()` 但非必须）。
- `DeleteObject` / `DeleteDC` 返回 `BOOL`，释放时写 `let _ = ...` 消除 clippy `unused_must_use` 警告。

### C. egui / eframe 0.30 API（与旧版差异大）
- `Rect::from_two_points` **不存在** → 用 `Rect::from_two_pos(a, b)`（emath 类型）。
- `TextureHandle` **没有 `Default`** → 用 `Option<TextureHandle>`，未就绪时 `egui::TextureId::default()` 兜底。
- `run_native` 的 closure **必须返回 `Result`**：`Box::new(app)` → `Ok(Box::new(app))`。
- 视口配置：`ViewportBuilder` 的方法是 `with_taskbar(false)`（**不是** `with_skip_taskbar`）、`with_transparent(true)`、`with_always_on_top()`、`with_inner_size([w,h])`、`with_decorations(false)`、`with_resizable(false)`。
- 关闭窗口：`ctx.send_viewport_cmd(egui::ViewportCommand::Close)`。
- 移动窗口：**`ViewportInfo` 没有 `position` 字段**，无法读当前窗口位置。贴图拖拽改用 `windows::GetCursorPos()`（全局光标）− 窗口内偏移 = 窗口左上角，再 `ViewportCommand::OuterPosition(np)`。
- `painter.image(tex_id, rect, uv_rect, tint)`：`uv_rect` 用 `Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0,1.0))` 表示整图。
- **eframe 必须在主线程运行**：Windows 上 winit 的 `EventLoop` 不能在非主线程创建（会 panic：`Initializing the event loop outside of the main thread`）。截图/贴图窗口必须在主线程的事件循环中直接调用 `overlay::run()` / `paste::run()`，不能 `thread::spawn`。

### D. global-hotkey 0.6.4（注意版本！）
- 安装的是 **0.6.4**（非 0.8）。**没有** `on_hotkey_event` 方法。
- 用 `GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {...}))`，回调内比较 `e.id == HotKey::new(None, Code::F1).id()` + `e.state == HotKeyState::Pressed`。
- **必须跑消息泵**：Windows 通过线程消息队列投递 `WM_HOTKEY`，热键线程里要 `loop { GetMessageW(...) → TranslateMessage → DispatchMessageW }`，否则热键不触发。
- `HotKey` 用 `Code`（来自 `keyboard_types`，经 `global_hotkey::hotkey::Code`），不要用 `Modifiers::NO_MODIFIERS`（该关联项不存在，无修饰用 `None`）。

### E. 剪贴板
- `arboard::Clipboard` 在每次使用时 **new() 一次**，不要跨线程长期持有（Windows 上易出问题）。位图用 `arboard::ImageData { width, height, bytes: Cow::Borrowed(&[u8]) }`，RGBA 自上而下。

### F. HiDPI / 坐标体系
- 抓屏用**物理像素**（`phys_w/h`），窗口定位用**逻辑像素**（`log_left/top/w/h = 物理 / scale`，`scale = dpi/96`）。
- 覆盖层逻辑尺寸 = 显示器逻辑尺寸，内部绘制时把逻辑坐标 ×`scale` 映射回物理像素采样取色。
- BGRA→RGBA 转换 + alpha 置 255，在 `capture.rs` 完成。

## 修改 / 扩展指南

- **加标注工具**：在 `overlay.rs` 的 `CaptureOverlay` 增加标注状态机（当前 MVP 未含）。建议新增 `src/annotate.rs` 保持单一职责。
- **加 PNG 保存**：`image` 已在依赖中，可把 `PasteImage.rgba` 用 `image::RgbaImage` 写出。
- **加系统托盘**：引入 `tray-icon`；当前主线程是 `mpsc` 阻塞循环，托盘事件需另起线程或合并到同一 loop。
- **改热键**：改 `main.rs` 中 `HotKey::new(None, Code::Fx)`。

## 验证命令

```bash
cargo build            # 必须 0 error
cargo clippy           # 必须 0 warning
cargo run --release    # 实际功能验证：F1 截图、框选、Enter 复制、F3 贴图
```

## 常见错误对照

| 现象 | 原因 | 解决 |
| --- | --- | --- |
| `unresolved import GetDpiForMonitor` | 从 Gdi 导入 | 改从 `Win32::UI::HiDpi` 导入 |
| `?` on `BOOL` 报错 | GDI 函数返回 BOOL 非 Result | 用 `.ok()` / `.is_ok()` / `let _ =` |
| `no field position on ViewportInfo` | 想读窗口位置 | 用 `GetCursorPos` 全局光标反推 |
| `expected Result<...>, found Box<...>` | run_native closure | 返回 `Ok(Box::new(app))` |
| 热键完全不触发 | 没跑消息泵 / 用错 API 版本 | 热键线程加 `GetMessageW` 泵 + `set_event_handler` |
| clippy: unused `BOOL` | GDI 释放未接 `let _ =` | 释放处加 `let _ =` |

## 待办（MVP 之后）

1. 标注工具（矩形/箭头/文字/模糊/马赛克）
2. 系统托盘图标 + 开机自启
3. 贴图：多张、旋转、保存
4. 全局取色快捷键
5. 设置面板（自定义热键 / 截图保存路径）
