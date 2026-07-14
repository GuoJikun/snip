# 截图工具栏 Implementation Plan

> **For Hermes:** Use subagent-driven-development skill to implement this plan task-by-task.

**Goal:** 在截图选区确认后弹出工具栏，支持矩形、箭头、文字、马赛克标注，可撤销，可确认/取消。

**Architecture:** 在现有纯 Win32 overlay 上叠加一个工具栏子窗口。标注数据存储在 `OverlayState` 的 `Vec<Annotation>` 中，每次 `WM_PAINT` 按顺序重绘所有标注。工具栏窗口独立创建，通过 `WM_COMMAND` 与 overlay 通信。

**Tech Stack:** Rust + `windows` crate (Win32 API)，无新依赖。

---

## 当前代码现状

| 文件 | 职责 |
|---|---|
| `src/main.rs` | 热键、事件循环、单实例 |
| `src/capture.rs` | GDI 抓屏，返回 RGBA |
| `src/overlay.rs` | 纯 Win32 覆盖层：框选 + 遮罩 + ESC/Enter |
| `src/paste.rs` | eframe 贴图窗口 |

`overlay.rs` 当前流程：F1 → 全屏覆盖 → 鼠标拖拽框选 → 松开即复制并关闭。

---

## Task 1: 定义标注数据结构

**Objective:** 新建 `src/annotate.rs`，定义标注类型枚举和标注结构体。

**Files:**
- Create: `src/annotate.rs`

**内容:**

```rust
//! 标注数据结构。

/// 标注工具类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Rectangle,
    Arrow,
    Text,
    Mosaic,
}

/// 一个标注（矩形/箭头/文字/马赛克）。
#[derive(Debug, Clone)]
pub enum Annotation {
    Rectangle {
        x0: i32, y0: i32, x1: i32, y1: i32,
        color: u32,   // RGB 0xRRGGBB
        thickness: i32,
    },
    Arrow {
        x0: i32, y0: i32, x1: i32, y1: i32,
        color: u32,
        thickness: i32,
    },
    Text {
        x: i32, y: i32,
        content: String,
        color: u32,
        font_size: i32,
    },
    Mosaic {
        x0: i32, y0: i32, x1: i32, y1: i32,
        block_size: i32,
    },
}
```

**验证:** `cargo check` 通过。

---

## Task 2: 注册 annotate 模块，扩展 OverlayState

**Objective:** 在 `main.rs` 注册 `mod annotate`，在 `overlay.rs` 的 `OverlayState` 中加入标注状态字段。

**Files:**
- Modify: `src/main.rs:4-6` — 添加 `mod annotate;`
- Modify: `src/overlay.rs:14-23` — 扩展 `OverlayState`

**OverlayState 新增字段:**

```rust
struct OverlayState {
    // ... 现有字段 ...
    /// 当前选择的工具（None = 框选模式，Some = 标注模式）。
    tool: Option<annotate::Tool>,
    /// 已完成的标注列表。
    annotations: Vec<annotate::Annotation>,
    /// 正在绘制的临时标注（鼠标按下到松开）。
    drawing: Option<annotate::Annotation>,
    /// 标注颜色（RGB）。
    color: u32,
    /// 标注线条粗细。
    thickness: i32,
    /// 工具栏是否已显示（选区完成后显示）。
    toolbar_visible: bool,
    /// 工具栏按钮区域（用于 hit-test）。
    toolbar_rect: RECT,
}
```

**验证:** `cargo check` 通过。

---

## Task 3: 创建工具栏窗口类

**Objective:** 在 `overlay.rs` 中添加工具栏窗口创建逻辑，作为 overlay 的子窗口。

**Files:**
- Modify: `src/overlay.rs` — 添加 `create_toolbar` 函数和 `ToolbarBtn` 结构

**工具栏设计:**
- 位置：选区矩形下方 8px，居中对齐
- 高度：32px，宽度按按钮数自适应
- 按钮： rectangle | arrow | text | mosaic | undo | confirm | cancel
- 每个按钮 32x32，图标用 Unicode 字符绘制（☐ → ◇ → ✎ → ▦ → ↩ → ✓ → ✕）
- 窗口样式：`WS_CHILD | WS_VISIBLE`，无边框
- 窗口类名：`"SnipToolbar"`

**ToolbarBtn 结构:**

```rust
struct ToolbarBtn {
    id: u32,           // 按钮 ID（用于 WM_COMMAND）
    label: &'static str,
    rect: RECT,        // 相对于工具栏的区域
}
```

**验证:** `cargo check` 通过。

---

## Task 4: 工具栏 WM_PAINT 绘制

**Objective:** 实现工具栏窗口的绘制逻辑，每个按钮绘制背景 + 文字。

**Files:**
- Modify: `src/overlay.rs` — 在 `wnd_proc` 中添加 `WM_PAINT` for toolbar class

**绘制逻辑:**
1. 根据窗口类名区分是 overlay 还是 toolbar
2. toolbar 的 WM_PAINT：
   - 圆角矩形背景（深灰 `#2D2D2D`）
   - 每个按钮：悬停高亮 `#404040`，按下 `#505050`
   - 当前选中工具：蓝色高亮 `#0078D4`
   - 按钮文字用 `DrawTextW` 居中绘制

**验证:** `cargo build --release` 通过。

---

## Task 5: 工具栏点击事件处理

**Objective:** 处理工具栏按钮点击，切换工具 / 执行操作。

**Files:**
- Modify: `src/overlay.rs` — 添加 `WM_COMMAND` 处理

**按钮行为:**

| 按钮 | action |
|---|---|
| Rectangle | `tool = Some(Tool::Rectangle)` |
| Arrow | `tool = Some(Tool::Arrow)` |
| Text | `tool = Some(Tool::Text)` |
| Mosaic | `tool = Some(Tool::Mosaic)` |
| Undo | `annotations.pop()` + `InvalidateRect` |
| Confirm | `confirm(state)` + `DestroyWindow` |
| Cancel | `DestroyWindow` |

**验证:** `cargo build --release` 通过。

---

## Task 6: 选区完成后显示工具栏

**Objective:** 修改 `WM_LBUTTONUP` 逻辑——松开时不立即 confirm，而是显示工具栏。

**Files:**
- Modify: `src/overlay.rs` — 修改 `WM_LBUTTONUP` 和 `run()` 函数

**修改逻辑:**

```
// 之前：
WM_LBUTTONUP => {
    state.dragging = false;
    confirm(state);
    DestroyWindow(hwnd);
}

// 之后：
WM_LBUTTONUP => {
    state.dragging = false;
    state.toolbar_visible = true;
    // 计算工具栏位置并创建子窗口
    create_toolbar(hwnd, state);
    InvalidateRect(hwnd, None, false);
}
```

**工具栏位置计算:**
- `tx = sel_center_x - toolbar_width / 2`
- `ty = sel_bottom + 8`
- 如果超出屏幕底部，改为 `sel_top - toolbar_height - 8`

**验证:** `cargo build --release` 通过。

---

## Task 7: 标注绘制——矩形

**Objective:** 实现矩形标注的绘制。

**Files:**
- Modify: `src/overlay.rs` — 在 `WM_PAINT` 的 overlay 分支中添加标注绘制

**绘制逻辑（在选区边框之后）:**

```rust
for ann in state.annotations.iter() {
    match ann {
        annotate::Annotation::Rectangle { x0, y0, x1, y1, color, thickness } => {
            let pen = CreatePen(PEN_STYLE(0), *thickness, COLORREF(*color));
            let old_pen = SelectObject(hdc, pen);
            let _ = SelectObject(hdc, GetStockObject(NULL_BRUSH));
            let _ = Rectangle(hdc, *x0, *y0, *x1, *y1);
            let _ = SelectObject(hdc, old_pen);
            let _ = DeleteObject(pen);
        }
        _ => {}
    }
}
```

同时处理 `drawing` 字段（鼠标拖拽中的临时矩形）。

**验证:** 手动测试：框选 → 点击矩形按钮 → 在选区内拖拽 → 显示红色矩形。

---

## Task 8: 标注绘制——箭头

**Objective:** 实现箭头标注的绘制。

**Files:**
- Modify: `src/overlay.rs`

**绘制逻辑:**
1. 用 `MoveToEx` + `LineTo` 画箭杆
2. 在箭头端点画两条短斜线（45°），形成箭头形状
3. 箭头长度 = 12px，角度 ±30°

```rust
annotate::Annotation::Arrow { x0, y0, x1, y1, color, thickness } => {
    let pen = CreatePen(PEN_STYLE(0), *thickness, COLORREF(*color));
    let old_pen = SelectObject(hdc, pen);
    let _ = MoveToEx(hdc, *x0, *y0, None);
    let _ = LineTo(hdc, *x1, *y1);
    // 箭头
    let angle = (*y1 - *y0) as f64).atan2((*x1 - *x0) as f64);
    let head_len = 12.0f64;
    let a1 = angle + std::f64::consts::FRAC_PI_6; // 30°
    let a2 = angle - std::f64::consts::FRAC_PI_6;
    let hx = *x1 as f64;
    let hy = *y1 as f64;
    let _ = MoveToEx(hdc, *x1, *y1, None);
    let _ = LineTo(hdc, (hx - head_len * a1.cos()) as i32, (hy - head_len * a1.sin()) as i32);
    let _ = MoveToEx(hdc, *x1, *y1, None);
    let _ = LineTo(hdc, (hx - head_len * a2.cos()) as i32, (hy - head_len * a2.sin()) as i32);
    let _ = SelectObject(hdc, old_pen);
    let _ = DeleteObject(pen);
}
```

**验证:** `cargo build --release` 通过。

---

## Task 9: 标注绘制——马赛克

**Objective:** 实现马赛克模糊标注。

**Files:**
- Modify: `src/overlay.rs`

**绘制逻辑:**
1. 取马赛克区域内的像素
2. 按 `block_size`（默认 12px）分块
3. 每块取平均色，填充整个块
4. 写回到 `bgra` 缓冲区（在最终绘制前处理）

**实现方式:** 在 WM_PAINT 的 BGRA 转换循环中，对马赛克区域做像素平均处理。

```rust
// 在 BGRA 转换循环之后、SetDIBitsToDevice 之前
for ann in state.annotations.iter().chain(state.drawing.iter()) {
    if let annotate::Annotation::Mosaic { x0, y0, x1, y1, block_size } = ann {
        apply_mosaic(&mut bgra, state.phys_w, *x0, *y0, *x1, *y1, *block_size);
    }
}
```

`apply_mosaic` 函数：
```rust
fn apply_mosaic(bgra: &mut [u8], stride: u32, x0: i32, y0: i32, x1: i32, y1: i32, block: i32) {
    let bx0 = (x0 / block * block).max(0) as u32;
    let by0 = (y0 / block * block).max(0) as u32;
    let bx1 = ((x1 + block - 1) / block * block).min(stride as i32) as u32;
    let by1 = ((y1 + block - 1) / block * block).min(...) as u32;
    // 对每个 block，采样中心像素颜色，填充整个块
    for by in (by0..by1).step_by(block as usize) {
        for bx in (bx0..bx1).step_by(block as usize) {
            // 取块内平均色
            // 填充块内所有像素
        }
    }
}
```

**验证:** `cargo build --release` 通过。

---

## Task 10: 文字标注

**Objective:** 实现文字标注（点击位置输入文字）。

**Files:**
- Modify: `src/overlay.rs`

**实现方式:**
1. 点击文字工具后，在选区内点击 → 弹出一个临时编辑框（`WS_CHILD | ES_AUTOHSCROLL`）
2. 用户输入文字，按 Enter 确认
3. 用 `CreateFontW` + `DrawTextW` 绘制文字到 overlay

**简化方案（MVP）:** 不做编辑框，文字标注用固定文字 "Text" 占位，后续迭代再加输入。

**验证:** `cargo build --release` 通过。

---

## Task 11: Undo 功能

**Objective:** 撤销最后一个标注。

**Files:**
- Modify: `src/overlay.rs` — 已在 Task 5 中实现

Undo 按钮点击 → `state.annotations.pop()` + `InvalidateRect`。已在 Task 5 的按钮行为表中定义。

**验证:** 手动测试：画多个标注 → 点 Undo → 最后一个消失。

---

## Task 12: 颜色选择

**Objective:** 工具栏支持切换标注颜色。

**Files:**
- Modify: `src/overlay.rs`

**实现:**
- 工具栏右侧加 4 个颜色按钮：红 `#FF0000`、蓝 `#0000FF`、黄 `#FFFF00`、绿 `#00FF00`
- 点击切换 `state.color`
- 当前颜色按钮加边框高亮

**验证:** `cargo build --release` 通过。

---

## Task 13: ESC 退出逻辑调整

**Objective:** ESC 在不同状态下行为不同。

**Files:**
- Modify: `src/overlay.rs` — 修改 `WM_KEYDOWN`

**行为:**
```
ESC:
  if drawing != None → 取消当前绘制（drawing = None）
  else if tool != None → 退出标注模式（tool = None），回到框选模式
  else if toolbar_visible → 关闭工具栏，回到框选模式（保留选区）
  else → DestroyWindow（完全退出）
```

**验证:** `cargo build --release` 通过。

---

## Task 14: 工具栏位置自动调整

**Objective:** 工具栏不超出屏幕边界。

**Files:**
- Modify: `src/overlay.rs`

**逻辑:**
- 水平居中于选区，但不超出 [0, screen_width - toolbar_width]
- 垂直优先放在选区下方 8px
- 如果下方空间不足，放到选区上方 8px

**验证:** `cargo build --release` 通过。

---

## Task 15: 整体测试与 Clippy 清理

**Objective:** 全量构建、clippy 零 warning、手动功能验证。

**验证命令:**
```bash
cargo build --release
cargo clippy
```

**手动测试清单:**
1. F1 → 全屏覆盖 + 暗色遮罩 ✅
2. 拖拽框选 → 选区清晰 + 白色边框 ✅
3. 松开 → 工具栏弹出 ✅
4. 点击矩形 → 拖拽画矩形 ✅
5. 点击箭头 → 拖拽画箭头 ✅
6. 点击马赛克 → 拖拽区域变模糊 ✅
7. 点击 Undo → 最后标注消失 ✅
8. 点击 ✓ → 复制到剪贴板 + 关闭 ✅
9. 点击 ✕ → 取消 + 关闭 ✅
10. ESC → 逐级退出 ✅
11. F3 → 贴图显示 ✅

---

## 文件变更总结

| 操作 | 文件 |
|---|---|
| Create | `src/annotate.rs` |
| Modify | `src/main.rs` — 添加 `mod annotate` |
| Modify | `src/overlay.rs` — 工具栏 + 标注绘制 + 事件处理 |

## 风险与权衡

1. **性能:** 每次 WM_PAINT 重绘所有标注。标注数量少（<50）时无问题，后续可优化为脏区域重绘。
2. **文字输入:** Win32 原生编辑框实现复杂，MVP 用占位文字，后续迭代。
3. **多色支持:** 颜色固定 4 种，不做自定义颜色拾取器。
4. **撤销深度:** 不限制，全部撤销完就没了。
