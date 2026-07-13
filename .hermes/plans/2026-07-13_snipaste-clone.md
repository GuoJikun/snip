# Snipaste 风格截图工具 (MVP) 实现计划

> **For Hermes:** 使用 subagent-driven-development 技能逐任务实现本计划。

**目标 (Goal):** 用 Rust + egui 实现模仿 Snipaste 的 Windows 截图工具 MVP：截取**鼠标所在屏幕** → 全屏透明覆盖层框选 → 放大镜(坐标/RGB/十六进制) → 回车复制到剪贴板 → F3 贴图浮动窗口 → 取色(C 复制颜色)。

**已确认决策：**
1. GUI 框架：**egui / eframe**（轻量、纯 Rust、透明覆盖层最直接）
2. MVP 范围：截图 + 框选 + 复制 + 贴图 + 取色（**不做**标注工具/托盘/设置，留待后续）
3. 多显示器：**截取鼠标当前所在的那个屏幕**（用 `GetCursorPos` + `MonitorFromPoint` 定位，再 `BitBlt` 抓取该显示器物理像素）

**架构 (Architecture):** 单进程 + 全局热键常驻（无控制台窗口，debug 版保留控制台）。F1 触发：先 GDI `BitBlt` 抓取鼠标所在显示器物理像素 → 在与该显示器重合的全屏透明 eframe 窗口里绘制截图底图 + 框选 + 放大镜。回车裁剪并复制到剪贴板，存入共享 `Arc<Mutex<Option<PasteImage>>>`。F3 弹出一个独立 eframe 浮动置顶窗口显示上次截图（可拖拽/滚轮缩放/Esc 关闭）。

**技术栈 (Tech Stack):** Rust (stable-x86_64-pc-windows-msvc)，eframe/egui 0.30，arboard 3（剪贴板），global-hotkey 0.6（热键），windows 0.58 crate（GDI 抓屏 + 光标/显示器定位），anyhow 1。

---

## 阶段 0：脚手架

### Task 1: `Cargo.toml`
见文件。依赖：eframe, egui, arboard, global-hotkey, windows(features), anyhow。

### Task 2: `src/main.rs`
- `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]`
- `mod capture; mod overlay; mod paste;`
- `pub struct PasteImage { width, height, rgba }` (derive Clone)
- `enum AppEvent { Capture, Paste, Quit }`
- main：创建 mpsc 通道；spawn 热键线程(F1→Capture, F3→Paste)；主线程 dispatch 循环；`capturing: Arc<AtomicBool>` 防止重复打开；`last: Arc<Mutex<Option<PasteImage>>>`。
- F1：抓取→spawn overlay 线程（传 capturing/last）。
- F3：读 last→spawn paste 线程。
- 退出：进程结束（MVP 无托盘，debug 控制台可观察）。

## 阶段 1：抓屏（鼠标所在屏幕）

### Task 3: `src/capture.rs`
`capture_monitor_under_cursor() -> Result<Screen>`：
- `GetCursorPos` → `MonitorFromPoint(MONITOR_DEFAULTTONEAREST)` → `GetMonitorInfoW` 取 `rcMonitor`（物理像素 left/top/w/h）。
- `GetDpiForMonitor(MDT_EFFECTIVE_DPI)` 取 dpi → `scale = dpi/96`，换算逻辑尺寸 `log_left/log_top/log_w/log_h`（供 eframe 视口用）。
- `GetDC(null)` 全桌面 DC，`CreateCompatibleDC`+`CreateCompatibleBitmap`，`BitBlt(mem,0,0,w,h, screen, left, top, SRCCOPY)`。
- `GetDIBits` 取 32bpp **top-down** 像素（biHeight 取负）。
- BGRA→RGBA（A=255）。
- 返回 `Screen { phys_w, phys_h, log_left, log_top, log_w, log_h, scale, rgba }`。

## 阶段 2：覆盖层 + 框选 + 放大镜 + 取色

### Task 4: `src/overlay.rs`
`run(screen, capturing, last)`：eframe `NativeOptions` 视口 `with_position([log_left,log_top]) with_inner_size([log_w,log_h]) with_decorations(false) with_transparent(true) with_always_on_top() with_skip_taskbar(true)`。
`CaptureOverlay`：`setup` 用 `ctx.load_texture` 上传 `ColorImage::from_rgba_unmultiplied`。
`update`：
- 键：`Esc`→close；`Enter`→confirm（裁剪+复制+存 last+close）；`C`→复制光标颜色 hex 到剪贴板。
- 指针：`primary_pressed` 记起点；拖拽更新当前；`primary_released` 定型选区（min/max）。
- 绘制：全图铺底 → 半透明黑遮罩(alpha~110) → 选区重新画亮（source_rect UV）＋白边 → 放大镜（source_rect 局部放大 8x + 十字 + 坐标/RGB/hex 文字）。
- 像素映射：`px = point * scale`（point 为窗口逻辑坐标，scale=dpi/96）。
- confirm：选区(或无则全屏)裁剪像素 → `arboard::Clipboard::set_image` → 存 `last`。

## 阶段 3：贴图浮动窗口

### Task 5: `src/paste.rs`
`run(img)`：eframe 视口 `with_decorations(false) with_transparent(true) with_always_on_top() with_skip_taskbar(true)`。
`PasteApp`：`setup` 上传纹理，`available_monitors()` 居中，`InnerSize` 设为图片尺寸。
`update`：`Esc`/右键关闭；滚轮缩放 zoom；左键拖拽→`ViewportCommand::Position` 移动；每次缩放同步 `InnerSize`。

## 阶段 4：构建验证

### Task 6: `cargo build`
首次需联网下载 crates（eframe/egui/wgpu/windows 较大）。`cargo build` 验证编译通过 → `target/debug/snip.exe`。
手动验证（Windows 上）：
- [ ] F1：覆盖层出现，底图为鼠标所在屏幕
- [ ] 拖拽框选正确，放大镜显示坐标与颜色
- [ ] Enter：图像进剪贴板（粘贴到画图验证）
- [ ] C：光标颜色 hex 进剪贴板
- [ ] F3：贴图浮动窗口出现，可拖拽/滚轮缩放/Esc 关闭

## 风险与取舍
- **DPI/缩放**：用 `GetDpiForMonitor` 换算逻辑尺寸，目标 1:1 像素。100% 最稳，高缩放下可能有轻微偏移。
- **抓屏方式**：选用 GDI `BitBlt` 而非 `scrap`，因为要精确抓"鼠标所在显示器"（scrap 不暴露显示器位置）。BitBlt 简单可靠，覆盖常见场景（不含硬件加速全屏独占游戏，那种需 DXGI，留后续）。
- **多窗口贴图**：每贴图一个 eframe 线程，资源独立。
- **托盘/标注/保存**：MVP 不做，后续阶段。
