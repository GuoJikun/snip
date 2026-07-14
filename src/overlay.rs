//! 截图覆盖层：纯 Win32，支持标注工具栏。

use crate::annotate;
use crate::capture::Screen;
use crate::PasteImage;
use log::info;
use std::borrow::Cow;
use std::time::Instant;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

// ── 工具栏按钮 ID ──
const BTN_RECT: u32 = 1;
const BTN_ARROW: u32 = 2;
const BTN_TEXT: u32 = 3;
const BTN_MOSAIC: u32 = 4;
const BTN_UNDO: u32 = 5;
const BTN_CONFIRM: u32 = 6;
const BTN_CANCEL: u32 = 7;
const BTN_COLOR_RED: u32 = 8;
const BTN_COLOR_BLUE: u32 = 9;
const BTN_COLOR_YELLOW: u32 = 10;
const BTN_COLOR_GREEN: u32 = 11;

const BTN_SIZE: i32 = 32;
const BTN_PAD: i32 = 4;
const TOOLBAR_H: i32 = BTN_SIZE * 2 + BTN_PAD * 3;
const TOOLBAR_W: i32 = 340;

// ── 工具栏按钮描述 ──
struct ToolbarBtn {
    id: u32,
    label: &'static str,
    rect: RECT, // 相对工具栏客户区
    row: u8,    // 0=工具行, 1=颜色行
}

static TOOLBAR_BTNS: std::sync::Mutex<Vec<ToolbarBtn>> = std::sync::Mutex::new(Vec::new());

// ── 覆盖层状态 ──
struct OverlayState {
    rgba: Vec<u8>,
    phys_w: u32,
    phys_h: u32,
    scale: f32,
    anchor: Option<POINT>,
    mouse: POINT,
    dragging: bool,
    last: Arc<Mutex<Option<PasteImage>>>,
    tool: Option<annotate::Tool>,
    annotations: Vec<annotate::Annotation>,
    drawing: Option<annotate::Annotation>,
    color: u32,
    thickness: i32,
    toolbar_visible: bool,
    toolbar_hwnd: Option<HWND>,
    // 持久化双缓冲
    mem_dc: Option<HDC>,
    mem_bmp: Option<HBITMAP>,
    mem_old: Option<HGDIOBJ>,
    // 缓存 BGRA，避免每帧重转换
    cached_bgra: Option<Vec<u8>>,
}

#[allow(static_mut_refs)]
static mut G: Option<OverlayState> = None;

// ═══════════════════════════════════════════════
//  入口
// ═══════════════════════════════════════════════
pub fn run(screen: Screen, _capturing: Arc<AtomicBool>, last: Arc<Mutex<Option<PasteImage>>>) {
    let Screen { phys_w, phys_h, scale, log_left, log_top, log_w, log_h, rgba } = screen;
    unsafe {
        G = Some(OverlayState {
            rgba,
            phys_w,
            phys_h,
            scale,
            anchor: None,
            mouse: POINT { x: 0, y: 0 },
            dragging: false,
            last,
            tool: None,
            annotations: Vec::new(),
            drawing: None,
            color: 0x00FF0000, // 红
            thickness: 2,
            toolbar_visible: false,
            toolbar_hwnd: None,
            mem_dc: None,
            mem_bmp: None,
            mem_old: None,
            cached_bgra: None,
        });
    }
    unsafe {
        let hi = GetModuleHandleW(None).unwrap_or_default();

        // 注册覆盖层窗口类
        let cls = w!("SnipOverlay");
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hi.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: cls,
            ..std::mem::zeroed()
        };
        RegisterClassW(&wc);

        // 注册工具栏窗口类
        let tcls = w!("SnipToolbar");
        let wc2 = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(toolbar_proc),
            hInstance: hi.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: tcls,
            ..std::mem::zeroed()
        };
        RegisterClassW(&wc2);

        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST,
            cls,
            w!("Snip"),
            WS_POPUP,
            log_left as i32,
            log_top as i32,
            log_w as i32,
            log_h as i32,
            None,
            None,
            hi,
            None,
        )
        .unwrap_or_default();

        let _ = ShowWindow(hwnd, SW_SHOW);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        G = None;
        TOOLBAR_BTNS.lock().unwrap().clear();
    }
}

// ═══════════════════════════════════════════════
//  工具栏窗口（两行：工具行 + 颜色行）
// ═══════════════════════════════════════════════
unsafe fn create_toolbar(parent: HWND, state: &mut OverlayState) {
    let sel = match state.anchor {
        Some(a) => (
            a.x.min(state.mouse.x),
            a.y.min(state.mouse.y),
            a.x.max(state.mouse.x),
            a.y.max(state.mouse.y),
        ),
        None => return,
    };
    let (sx0, sy0, sx1, sy1) = sel;

    // 第一行：工具按钮（7个）
    let tools: Vec<(u32, &str)> = vec![
        (BTN_RECT, "□"),
        (BTN_ARROW, "↗"),
        (BTN_TEXT, "T"),
        (BTN_MOSAIC, "▦"),
        (BTN_UNDO, "↩"),
        (BTN_CONFIRM, "✓"),
        (BTN_CANCEL, "✕"),
    ];
    // 第二行：颜色按钮（4个）
    let colors: Vec<(u32, &str)> = vec![
        (BTN_COLOR_RED, "●"),
        (BTN_COLOR_BLUE, "●"),
        (BTN_COLOR_YELLOW, "●"),
        (BTN_COLOR_GREEN, "●"),
    ];

    let tw = TOOLBAR_W;

    // 居中于选区下方
    let mut tx = (sx0 + sx1) / 2 - tw / 2;
    let mut ty = sy1 + 10;

    // 钳位到逻辑屏幕范围
    let sw = (state.phys_w as f32 / state.scale) as i32;
    let sh = (state.phys_h as f32 / state.scale) as i32;
    if tx + tw > sw {
        tx = sw - tw;
    }
    if tx < 0 {
        tx = 0;
    }
    if ty + TOOLBAR_H > sh {
        ty = sy0 - TOOLBAR_H - 10;
    }
    if ty < 0 {
        ty = 0;
    }

    // 构建按钮矩形
    let mut btns = TOOLBAR_BTNS.lock().unwrap();
    btns.clear();

    // 第一行：工具按钮（居中）
    let tool_total = tools.len() as i32 * BTN_SIZE + (tools.len() as i32 - 1) * BTN_PAD;
    let tool_start_x = (tw - tool_total) / 2;
    for (i, &(id, label)) in tools.iter().enumerate() {
        let bx = tool_start_x + i as i32 * (BTN_SIZE + BTN_PAD);
        btns.push(ToolbarBtn {
            id,
            label,
            rect: RECT {
                left: bx,
                top: BTN_PAD,
                right: bx + BTN_SIZE,
                bottom: BTN_PAD + BTN_SIZE,
            },
            row: 0,
        });
    }

    // 第二行：颜色按钮（居中）
    let color_total = colors.len() as i32 * BTN_SIZE + (colors.len() as i32 - 1) * BTN_PAD;
    let color_start_x = (tw - color_total) / 2;
    let row2_y = BTN_PAD + BTN_SIZE + BTN_PAD;
    for (i, &(id, label)) in colors.iter().enumerate() {
        let bx = color_start_x + i as i32 * (BTN_SIZE + BTN_PAD);
        btns.push(ToolbarBtn {
            id,
            label,
            rect: RECT {
                left: bx,
                top: row2_y,
                right: bx + BTN_SIZE,
                bottom: row2_y + BTN_SIZE,
            },
            row: 1,
        });
    }

    let hi = GetModuleHandleW(None).unwrap_or_default();
    let tcls = w!("SnipToolbar");
    let tb = CreateWindowExW(
        Default::default(),
        tcls,
        w!(""),
        WS_CHILD | WS_VISIBLE,
        tx,
        ty,
        tw,
        TOOLBAR_H,
        parent,
        None,
        hi,
        None,
    )
    .unwrap_or_default();

    state.toolbar_hwnd = Some(tb);
    let _ = ShowWindow(tb, SW_SHOW);
}

#[allow(static_mut_refs)]
unsafe extern "system" fn toolbar_proc(
    hwnd: HWND,
    msg: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => {
            return LRESULT(1); // 阻止默认擦除背景，消除工具栏闪烁
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rc: RECT = std::mem::zeroed();
            let _ = GetClientRect(hwnd, &mut rc);

            // ── 整体背景：蓝白两行 ──
            // 第一行（0~BTN_SIZE+BTN_PAD*2）：蓝色
            let row1_h = BTN_SIZE + BTN_PAD * 2;
            let row1_rc = RECT { left: 0, top: 0, right: rc.right, bottom: row1_h };
            let blue_bg = CreateSolidBrush(COLORREF(0x004A7EB5));
            let _ = FillRect(hdc, &row1_rc, blue_bg);
            let _ = DeleteObject(blue_bg);

            // 第二行（row1_h~底）：白色
            let row2_rc = RECT { left: 0, top: row1_h, right: rc.right, bottom: rc.bottom };
            let white_bg = CreateSolidBrush(COLORREF(0x00FFFFFF));
            let _ = FillRect(hdc, &row2_rc, white_bg);
            let _ = DeleteObject(white_bg);

            // 分隔线
            let sep_pen = CreatePen(PEN_STYLE(0), 1, COLORREF(0x00CCCCCC));
            let old_pen = SelectObject(hdc, sep_pen);
            let _ = MoveToEx(hdc, 0, row1_h, None);
            let _ = LineTo(hdc, rc.right, row1_h);
            let _ = SelectObject(hdc, old_pen);
            let _ = DeleteObject(sep_pen);

            // 字体
            let font = CreateFontW(
                18, 0, 0, 0,
                FW_NORMAL.0 as i32,
                0, 0, 0,
                DEFAULT_CHARSET.0 as u32,
                0, 0,
                CLEARTYPE_QUALITY.0 as u32,
                0,
                w!("Segoe UI"),
            );
            let old_font = SelectObject(hdc, font);

            // 按钮
            let btns = TOOLBAR_BTNS.lock().unwrap();
            let current_tool = unsafe {
                G.as_ref().and_then(|s| s.tool)
            };

            for btn in btns.iter() {
                if btn.row == 0 {
                    // ── 工具行：蓝色背景，白色文字 ──
                    // 当前选中工具加高亮
                    let is_active = match btn.id {
                        BTN_RECT => current_tool == Some(annotate::Tool::Rectangle),
                        BTN_ARROW => current_tool == Some(annotate::Tool::Arrow),
                        BTN_TEXT => current_tool == Some(annotate::Tool::Text),
                        BTN_MOSAIC => current_tool == Some(annotate::Tool::Mosaic),
                        _ => false,
                    };
                    if is_active {
                        // 选中背景
                        let active_br = CreateSolidBrush(COLORREF(0x003A65A0));
                        let _ = FillRect(hdc, &btn.rect, active_br);
                        let _ = DeleteObject(active_br);
                    }

                    let _ = SetBkMode(hdc, TRANSPARENT);
                    let _ = SetTextColor(hdc, COLORREF(0x00FFFFFF));
                    let mut trc = RECT {
                        left: btn.rect.left,
                        top: btn.rect.top,
                        right: btn.rect.right,
                        bottom: btn.rect.bottom,
                    };
                    let mut buf: Vec<u16> = btn.label.encode_utf16().collect();
                    let _ = DrawTextW(hdc, &mut buf, &mut trc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

                    // 取消/确认用不同颜色
                    if btn.id == BTN_CONFIRM {
                        let ok_pen = CreatePen(PEN_STYLE(0), 2, COLORREF(0x0055AA55));
                        let old_p = SelectObject(hdc, ok_pen);
                        let _ = SelectObject(hdc, GetStockObject(NULL_BRUSH));
                        let _ = Rectangle(
                            hdc,
                            btn.rect.left - 1,
                            btn.rect.top - 1,
                            btn.rect.right + 1,
                            btn.rect.bottom + 1,
                        );
                        let _ = SelectObject(hdc, old_p);
                        let _ = DeleteObject(ok_pen);
                    }
                } else {
                    // ── 颜色行：白色背景 + 彩色方块 ──
                    let (c, _label) = match btn.id {
                        BTN_COLOR_RED => (0x00FF0000, "红"),
                        BTN_COLOR_BLUE => (0x000000FF, "蓝"),
                        BTN_COLOR_YELLOW => (0x00FFFF00, "黄"),
                        BTN_COLOR_GREEN => (0x0000FF00, "绿"),
                        _ => continue,
                    };

                    // 小方块背景
                    let cx = (btn.rect.left + btn.rect.right) / 2;
                    let cy = (btn.rect.top + btn.rect.bottom) / 2;
                    let half = 11;

                    let color_br = CreateSolidBrush(COLORREF(c));
                    let _ = SelectObject(hdc, color_br);
                    // 亮色加灰色边框
                    let pen = CreatePen(PEN_STYLE(0), 1, COLORREF(0x00CCCCCC));
                    let _ = SelectObject(hdc, pen);
                    let _ = Rectangle(hdc, cx - half, cy - half, cx + half, cy + half);
                    let _ = DeleteObject(pen);
                    let _ = DeleteObject(color_br);
                }
            }

            let _ = SelectObject(hdc, old_font);
            let _ = DeleteObject(font);
            let _ = EndPaint(hwnd, &ps);
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 as i16) as i32;
            let y = (lparam.0 >> 16) as i32;
            for btn in TOOLBAR_BTNS.lock().unwrap().iter() {
                if x >= btn.rect.left && x < btn.rect.right && y >= btn.rect.top && y < btn.rect.bottom
                {
                    let parent = GetParent(hwnd);
                    if let Ok(p) = parent {
                        let _ = SendMessageW(p, WM_COMMAND, WPARAM(btn.id as usize), LPARAM(0));
                    }
                    break;
                }
            }
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

// ═══════════════════════════════════════════════
//  覆盖层窗口过程
// ═══════════════════════════════════════════════
#[allow(static_mut_refs)]
unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> LRESULT {
    let state = match G.as_mut() {
        Some(s) => s,
        None => return DefWindowProcW(hwnd, msg, wparam, lparam),
    };
    match msg {
        // ── 键盘 ──
        WM_KEYDOWN => match wparam.0 as u32 {
            0x1B => {
                // ESC 分级退出
                if state.drawing.is_some() {
                    state.drawing = None;
                } else if state.tool.is_some() {
                    state.tool = None;
                } else if state.toolbar_visible {
                    state.toolbar_visible = false;
                    if let Some(th) = state.toolbar_hwnd {
                        DestroyWindow(th).ok();
                    }
                    state.toolbar_hwnd = None;
                } else {
                    DestroyWindow(hwnd).ok();
                    return LRESULT(0);
                }
                let _ = InvalidateRect(hwnd, None, false);
                return LRESULT(0);
            }
            0x0D => {
                confirm(state);
                DestroyWindow(hwnd).ok();
                return LRESULT(0);
            }
            _ => {}
        },

        // ── 工具栏命令 ──
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as u32;
            match id {
                BTN_RECT => {
                    state.tool = Some(annotate::Tool::Rectangle);
                    info!("WM_COMMAND: selected tool=Rectangle");
                }
                BTN_ARROW => {
                    state.tool = Some(annotate::Tool::Arrow);
                    info!("WM_COMMAND: selected tool=Arrow");
                }
                BTN_TEXT => {
                    state.tool = Some(annotate::Tool::Text);
                    info!("WM_COMMAND: selected tool=Text");
                }
                BTN_MOSAIC => {
                    state.tool = Some(annotate::Tool::Mosaic);
                    info!("WM_COMMAND: selected tool=Mosaic");
                }
                BTN_COLOR_RED => {
                    state.color = 0x00FF0000;
                    info!("WM_COMMAND: color=Red (#FF0000)");
                }
                BTN_COLOR_BLUE => {
                    state.color = 0x000000FF;
                    info!("WM_COMMAND: color=Blue (#0000FF)");
                }
                BTN_COLOR_YELLOW => {
                    state.color = 0x00FFFF00;
                    info!("WM_COMMAND: color=Yellow (#FFFF00)");
                }
                BTN_COLOR_GREEN => {
                    state.color = 0x0000FF00;
                    info!("WM_COMMAND: color=Green (#00FF00)");
                }
                BTN_UNDO => {
                    state.annotations.pop();
                    info!("WM_COMMAND: undo, annotations now {}", state.annotations.len());
                }
                BTN_CONFIRM => {
                    info!("WM_COMMAND: confirm (enter pressed)");
                    confirm(state);
                    DestroyWindow(hwnd).ok();
                    return LRESULT(0);
                }
                BTN_CANCEL => {
                    info!("WM_COMMAND: cancel (esc exit)");
                    DestroyWindow(hwnd).ok();
                    return LRESULT(0);
                }
                _ => {}
            }
            let _ = InvalidateRect(hwnd, None, false);
        }

        // ── 绘制 ──
        WM_ERASEBKGND => {
            return LRESULT(1); // 阻止默认擦除背景，消除闪烁
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);

            // 持久化双缓冲：首次创建，之后重用
            if state.mem_dc.is_none() {
                let md = CreateCompatibleDC(hdc);
                let mb = CreateCompatibleBitmap(hdc, state.phys_w as i32, state.phys_h as i32);
                let mo = SelectObject(md, mb);
                state.mem_dc = Some(md);
                state.mem_bmp = Some(mb);
                state.mem_old = Some(mo);
            }
            let _mem_dc = state.mem_dc.unwrap();

            let bi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: state.phys_w as i32,
                    biHeight: -(state.phys_h as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: 0,
                    ..std::mem::zeroed()
                },
                ..std::mem::zeroed()
            };

            // RGBA → BGRA + 遮罩
            let sel_area = state.anchor.map(|a| {
                (
                    a.x.min(state.mouse.x),
                    a.y.min(state.mouse.y),
                    a.x.max(state.mouse.x),
                    a.y.max(state.mouse.y),
                )
            });
            info!("WM_PAINT: anchor={:?} mouse=({},{}) tool={:?} sel={:?} annotations={} drawing={}",
                state.anchor, state.mouse.x, state.mouse.y, state.tool,
                sel_area, state.annotations.len(), state.drawing.is_some());
            let _t0 = Instant::now();

            // 使用缓存的 BGRA（仅选区改变时才重算）
            if state.cached_bgra.is_none() {
                let mut bgra: Vec<u8> = Vec::with_capacity(state.rgba.len());
                for (i, px) in state.rgba.chunks_exact(4).enumerate() {
                    let x = (i as u32) % state.phys_w;
                    let y = (i as u32) / state.phys_w;
                    let in_sel = sel_area.is_some_and(|(sx0, sy0, sx1, sy1)| {
                        (x as i32) >= sx0 && (x as i32) < sx1 && (y as i32) >= sy0 && (y as i32) < sy1
                    });
                    let factor = if in_sel { 1.0 } else { 0.6 };
                    bgra.push((px[2] as f32 * factor) as u8);
                    bgra.push((px[1] as f32 * factor) as u8);
                    bgra.push((px[0] as f32 * factor) as u8);
                    bgra.push(255);
                }
                // 马赛克应用到 BGRA
                for ann in state.annotations.iter().chain(state.drawing.iter()) {
                    if let annotate::Annotation::Mosaic { x0, y0, x1, y1, block_size } = ann {
                        apply_mosaic(&mut bgra, state.phys_w, *x0, *y0, *x1, *y1, *block_size);
                    }
                }
                state.cached_bgra = Some(bgra);
            }

            let bgra = state.cached_bgra.as_ref().unwrap();

            // 直接写入窗口 DC，跳过中间 mem_dc + StretchBlt 两层拷贝
            let _ = SetDIBitsToDevice(
                hdc, 0, 0, state.phys_w, state.phys_h, 0, 0, 0, state.phys_h,
                bgra.as_ptr() as *const _, &bi, DIB_RGB_COLORS,
            );

            info!("WM_PAINT: cached={} setdibits={}µs", true, 0u64);

            // 白色选区边框
            if let Some((x0, y0, x1, y1)) = sel_area {
                let pen = CreatePen(PEN_STYLE(0), 2, COLORREF(0x00FFFFFF));
                let old_pen = SelectObject(hdc, pen);
                let _ = SelectObject(hdc, GetStockObject(NULL_BRUSH));
                let _ = Rectangle(hdc, x0, y0, x1, y1);
                let _ = SelectObject(hdc, old_pen);
                let _ = DeleteObject(pen);
            }

            // 标注
            draw_annotations(hdc, &state.annotations, state.drawing.as_ref());

            let _ = EndPaint(hwnd, &ps);
            return LRESULT(0);
        }

        // ── 销毁 ──
        WM_DESTROY => {
            if let Some(md) = state.mem_dc.take() {
                if let Some(mo) = state.mem_old.take() {
                    let _ = SelectObject(md, mo);
                }
                let _ = DeleteDC(md);
            }
            if let Some(mb) = state.mem_bmp.take() {
                let _ = DeleteObject(mb);
            }
            if let Some(th) = state.toolbar_hwnd {
                DestroyWindow(th).ok();
            }
            PostQuitMessage(0);
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 as i16) as i32;
            let y = (lparam.0 >> 16) as i32;
            info!("WM_LBUTTONDOWN x={} y={} tool={:?} anchor={:?}",
                x, y, state.tool, state.anchor);
            if state.tool.is_some() {
                info!("  → start drawing {:?} at ({},{})", state.tool.unwrap(), x, y);
                state.drawing = Some(match state.tool.unwrap() {
                    annotate::Tool::Rectangle => annotate::Annotation::Rectangle {
                        x0: x, y0: y, x1: x, y1: y,
                        color: state.color, thickness: state.thickness,
                    },
                    annotate::Tool::Arrow => annotate::Annotation::Arrow {
                        x0: x, y0: y, x1: x, y1: y,
                        color: state.color, thickness: state.thickness,
                    },
                    annotate::Tool::Text => annotate::Annotation::Text {
                        x, y, content: "Text".into(),
                        color: state.color, font_size: 16,
                    },
                    annotate::Tool::Mosaic => annotate::Annotation::Mosaic {
                        x0: x, y0: y, x1: x, y1: y, block_size: 12,
                    },
                });
            } else {
                state.anchor = Some(POINT { x, y });
                state.mouse = POINT { x, y };
                state.cached_bgra = None; // 选区改变，BGRA 缓存无效
                info!("  → start area selection anchor=({},{}) cache invalidated", x, y);
            }
            state.dragging = true;
        }
        WM_MOUSEMOVE => {
            if state.dragging {
                let pt = POINT {
                    x: (lparam.0 as i16) as i32,
                    y: (lparam.0 >> 16) as i32,
                };
                if state.tool.is_none() {
                    state.mouse = pt;
                    state.cached_bgra = None; // 选区改变，BGRA 缓存无效
                }
                info!("WM_MOUSEMOVE dragging pt=({},{}) tool={:?} anchor={:?}",
                    pt.x, pt.y, state.tool, state.anchor);
                if let Some(
                    annotate::Annotation::Rectangle { x1, y1, .. }
                    | annotate::Annotation::Arrow { x1, y1, .. }
                    | annotate::Annotation::Mosaic { x1, y1, .. },
                ) = &mut state.drawing
                {
                    *x1 = pt.x;
                    *y1 = pt.y;
                    info!("  → updating drawing x1={} y1={}", pt.x, pt.y);
                }
                let _ = InvalidateRect(hwnd, None, false);
            }
        }
        WM_LBUTTONUP => {
            state.dragging = false;
            info!("WM_LBUTTONUP tool={:?} drawing={} annotations.len={} anchor={:?}",
                state.tool, state.drawing.is_some(), state.annotations.len(), state.anchor);
            if state.tool.is_some() {
                if let Some(ann) = state.drawing.take() {
                    state.annotations.push(ann);
                    info!("  → annotation finalized, now {} annotations", state.annotations.len());
                }
                let _ = InvalidateRect(hwnd, None, false);
            } else if !state.toolbar_visible {
                state.toolbar_visible = true;
                create_toolbar(hwnd, state);
                let _ = InvalidateRect(hwnd, None, false);
            }
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

// ═══════════════════════════════════════════════
//  标注绘制
// ═══════════════════════════════════════════════
unsafe fn draw_annotations(
    hdc: HDC,
    annotations: &[annotate::Annotation],
    drawing: Option<&annotate::Annotation>,
) {
    for ann in annotations.iter().chain(drawing) {
        match ann {
            annotate::Annotation::Rectangle { x0, y0, x1, y1, color, thickness } => {
                let pen = CreatePen(PEN_STYLE(0), *thickness, COLORREF(*color));
                let old_pen = SelectObject(hdc, pen);
                let _ = SelectObject(hdc, GetStockObject(NULL_BRUSH));
                let _ = Rectangle(hdc, *x0, *y0, *x1, *y1);
                let _ = SelectObject(hdc, old_pen);
                let _ = DeleteObject(pen);
            }
            annotate::Annotation::Arrow { x0, y0, x1, y1, color, thickness } => {
                let pen = CreatePen(PEN_STYLE(0), *thickness, COLORREF(*color));
                let old_pen = SelectObject(hdc, pen);
                let _ = MoveToEx(hdc, *x0, *y0, None);
                let _ = LineTo(hdc, *x1, *y1);
                // 箭头
                let dx = (*x1 - *x0) as f64;
                let dy = (*y1 - *y0) as f64;
                let angle = dy.atan2(dx);
                let hl = 12.0f64;
                let a1 = angle + std::f64::consts::FRAC_PI_6;
                let a2 = angle - std::f64::consts::FRAC_PI_6;
                let hx = *x1 as f64;
                let hy = *y1 as f64;
                let _ = MoveToEx(hdc, *x1, *y1, None);
                let _ = LineTo(hdc, (hx - hl * a1.cos()) as i32, (hy - hl * a1.sin()) as i32);
                let _ = MoveToEx(hdc, *x1, *y1, None);
                let _ = LineTo(hdc, (hx - hl * a2.cos()) as i32, (hy - hl * a2.sin()) as i32);
                let _ = SelectObject(hdc, old_pen);
                let _ = DeleteObject(pen);
            }
            annotate::Annotation::Text { x, y, content, color, font_size } => {
                let font = CreateFontW(
                    *font_size, 0, 0, 0, FW_NORMAL.0 as i32, 0, 0, 0,
                    DEFAULT_CHARSET.0 as u32, 0, 0, CLEARTYPE_QUALITY.0 as u32, 0, w!("Segoe UI"),
                );
                let old_font = SelectObject(hdc, font);
                let _ = SetBkMode(hdc, TRANSPARENT);
                let _ = SetTextColor(hdc, COLORREF(*color));
                let mut trc = RECT { left: *x, top: *y, right: *x + 200, bottom: *y + font_size + 4 };
                let mut buf: Vec<u16> = content.encode_utf16().collect();
                let _ = DrawTextW(hdc, &mut buf, &mut trc, DT_LEFT | DT_TOP | DT_NOCLIP);
                let _ = SelectObject(hdc, old_font);
                let _ = DeleteObject(font);
            }
            annotate::Annotation::Mosaic { .. } => {}
        }
    }
}

// ═══════════════════════════════════════════════
//  马赛克
// ═══════════════════════════════════════════════
unsafe fn apply_mosaic(
    bgra: &mut [u8], stride: u32,
    x0: i32, y0: i32, x1: i32, y1: i32, block: i32,
) {
    if block <= 0 { return; }
    let bx0 = x0.max(0) as u32;
    let by0 = y0.max(0) as u32;
    let bx1 = (x1 as u32).min(stride);
    let total = bgra.len() as u32 / 4;
    let by1 = (y1 as u32).min(total / stride);

    for by in (by0..by1).step_by(block as usize) {
        for bx in (bx0..bx1).step_by(block as usize) {
            let mut r: u32 = 0;
            let mut g: u32 = 0;
            let mut b: u32 = 0;
            let mut cnt: u32 = 0;
            for dy in 0..block as u32 {
                let py = by + dy;
                if py >= by1 { break; }
                for dx in 0..block as u32 {
                    let px = bx + dx;
                    if px >= bx1 { break; }
                    let idx = ((py * stride + px) * 4) as usize;
                    if idx + 2 < bgra.len() {
                        b += bgra[idx] as u32;
                        g += bgra[idx + 1] as u32;
                        r += bgra[idx + 2] as u32;
                        cnt += 1;
                    }
                }
            }
            if cnt == 0 { continue; }
            let r = (r / cnt) as u8;
            let g = (g / cnt) as u8;
            let b = (b / cnt) as u8;
            for dy in 0..block as u32 {
                let py = by + dy;
                if py >= by1 { break; }
                for dx in 0..block as u32 {
                    let px = bx + dx;
                    if px >= bx1 { break; }
                    let idx = ((py * stride + px) * 4) as usize;
                    if idx + 2 < bgra.len() {
                        bgra[idx] = b;
                        bgra[idx + 1] = g;
                        bgra[idx + 2] = r;
                    }
                }
            }
        }
    }
}

// ═══════════════════════════════════════════════
//  确认复制
// ═══════════════════════════════════════════════
unsafe fn confirm(state: &mut OverlayState) {
    let (x0, y0, x1, y1) = if let Some(a) = state.anchor {
        let sx = (a.x as f32 * state.scale).floor().max(0.0) as u32;
        let sy = (a.y as f32 * state.scale).floor().max(0.0) as u32;
        let ex = (state.mouse.x as f32 * state.scale).ceil().min(state.phys_w as f32) as u32;
        let ey = (state.mouse.y as f32 * state.scale).ceil().min(state.phys_h as f32) as u32;
        (sx, sy, ex, ey)
    } else {
        (0, 0, state.phys_w, state.phys_h)
    };
    let cw = (x1 - x0).max(1);
    let ch = (y1 - y0).max(1);
    let mut out = Vec::with_capacity(cw as usize * ch as usize * 4);
    for y in y0..y0 + ch {
        let row = (y * state.phys_w + x0) as usize * 4;
        out.extend_from_slice(&state.rgba[row..row + cw as usize * 4]);
    }
    if let Ok(mut cb) = arboard::Clipboard::new() {
        let _ = cb.set_image(arboard::ImageData {
            width: cw as usize,
            height: ch as usize,
            bytes: Cow::Borrowed(&out),
        });
    }
    *state.last.lock().unwrap() = Some(PasteImage { width: cw, height: ch, rgba: out });
}
