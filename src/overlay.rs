//! 截图覆盖层：纯 Win32 实现，ESC 可靠退出。

use crate::capture::Screen;
use crate::PasteImage;
use std::borrow::Cow;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LRESULT, POINT, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

struct OverlayState {
    rgba: Vec<u8>,
    phys_w: u32,
    phys_h: u32,
    scale: f32,
    anchor: Option<POINT>,
    mouse: POINT,
    dragging: bool,
    last: Arc<Mutex<Option<PasteImage>>>,
}

#[allow(static_mut_refs)]
static mut G: Option<OverlayState> = None;

pub fn run(screen: Screen, _capturing: Arc<AtomicBool>, last: Arc<Mutex<Option<PasteImage>>>) {
    let Screen { phys_w, phys_h, scale, log_left, log_top, log_w, log_h, rgba } = screen;
    unsafe {
        G = Some(OverlayState {
            rgba, phys_w, phys_h, scale,
            anchor: None, mouse: POINT { x: 0, y: 0 }, dragging: false, last,
        });
    }
    unsafe {
        let hinstance = GetModuleHandleW(None).unwrap_or_default();
        let cls = w!("SnipOverlay");
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: cls,
            ..std::mem::zeroed()
        };
        RegisterClassW(&wc);

        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST,
            cls, w!("Snip"),
            WS_POPUP,
            log_left as i32, log_top as i32, log_w as i32, log_h as i32,
            None, None, hinstance, None,
        ).unwrap_or_default();

        let _ = ShowWindow(hwnd, SW_SHOW);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        G = None;
    }
}

#[allow(static_mut_refs)]
unsafe extern "system" fn wnd_proc(
    hwnd: HWND, msg: u32, wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> LRESULT {
    let state = match G.as_mut() {
        Some(s) => s,
        None => return DefWindowProcW(hwnd, msg, wparam, lparam),
    };
    match msg {
        WM_KEYDOWN => {
            match wparam.0 as u32 {
                0x1B => { DestroyWindow(hwnd).ok(); return LRESULT(0); }
                0x0D => { confirm(state); DestroyWindow(hwnd).ok(); return LRESULT(0); }
                _ => {}
            }
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mem_dc = CreateCompatibleDC(hdc);
            let bmp = CreateCompatibleBitmap(hdc, state.phys_w as i32, state.phys_h as i32);
            let old = SelectObject(mem_dc, bmp);
            let bi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: state.phys_w as i32,
                    biHeight: -(state.phys_h as i32),
                    biPlanes: 1, biBitCount: 32, biCompression: 0,
                    ..std::mem::zeroed()
                },
                ..std::mem::zeroed()
            };
            // RGBA→BGRA + 选区外加深遮罩，一次性完成。
            let sel: Option<(i32, i32, i32, i32)> = state.anchor.map(|a| {
                (
                    a.x.min(state.mouse.x),
                    a.y.min(state.mouse.y),
                    a.x.max(state.mouse.x),
                    a.y.max(state.mouse.y),
                )
            });
            let mut bgra: Vec<u8> = Vec::with_capacity(state.rgba.len());
            for (i, px) in state.rgba.chunks_exact(4).enumerate() {
                let x = (i as u32) % state.phys_w;
                let y = (i as u32) / state.phys_w;
                let in_sel = sel.is_some_and(|(sx0, sy0, sx1, sy1)| {
                    (x as i32) >= sx0 && (x as i32) < sx1 && (y as i32) >= sy0 && (y as i32) < sy1
                });
                let factor = if in_sel { 1.0 } else { 0.6 };
                bgra.push((px[2] as f32 * factor) as u8); // B
                bgra.push((px[1] as f32 * factor) as u8); // G
                bgra.push((px[0] as f32 * factor) as u8); // R
                bgra.push(255);
            }
            let _ = SetDIBitsToDevice(
                mem_dc, 0, 0, state.phys_w, state.phys_h, 0, 0, 0, state.phys_h,
                bgra.as_ptr() as *const _, &bi, DIB_RGB_COLORS,
            );
            let mut rc: RECT = std::mem::zeroed();
            let _ = GetClientRect(hwnd, &mut rc);
            let _ = StretchBlt(
                hdc, 0, 0, rc.right, rc.bottom,
                mem_dc, 0, 0, state.phys_w as i32, state.phys_h as i32, SRCCOPY,
            );
            // 白色选区边框
            if let Some((x0, y0, x1, y1)) = sel {
                let pen = CreatePen(PEN_STYLE(0), 2, COLORREF(0x00FFFFFF));
                let old_pen = SelectObject(hdc, pen);
                let _ = SelectObject(hdc, GetStockObject(NULL_BRUSH));
                let _ = Rectangle(hdc, x0, y0, x1, y1);
                let _ = SelectObject(hdc, old_pen);
                let _ = DeleteObject(pen);
            }
            let _ = SelectObject(mem_dc, old);
            let _ = DeleteObject(bmp);
            let _ = DeleteDC(mem_dc);
            let _ = EndPaint(hwnd, &ps);
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 as i16) as i32;
            let y = (lparam.0 >> 16) as i32;
            state.anchor = Some(POINT { x, y });
            state.mouse = POINT { x, y };
            state.dragging = true;
        }
        WM_MOUSEMOVE => {
            if state.dragging {
                state.mouse = POINT { x: (lparam.0 as i16) as i32, y: (lparam.0 >> 16) as i32 };
                let _ = InvalidateRect(hwnd, None, false);
            }
        }
        WM_LBUTTONUP => {
            state.dragging = false;
            confirm(state);
            DestroyWindow(hwnd).ok();
        }
        WM_DESTROY => { PostQuitMessage(0); return LRESULT(0); }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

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
            width: cw as usize, height: ch as usize,
            bytes: Cow::Borrowed(&out),
        });
    }
    *state.last.lock().unwrap() = Some(PasteImage { width: cw, height: ch, rgba: out });
}
