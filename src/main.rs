//! Snipaste 风格截图工具（MVP）：F1 截图，F3 贴图。系统托盘常驻，右键退出。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod capture;
mod annotate;
mod overlay;
mod paste;

use anyhow::Result;
use log::{error, info, warn};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::*;

/// 贴图图像（已裁剪、RGBA、自上而下）。
#[derive(Clone)]
pub struct PasteImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// 主线程收到的事件。
enum AppEvent {
    Capture,
    Paste,
}

/// 托盘回调消息 ID
const WM_TRAY_CALLBACK: u32 = WM_APP + 1;

/// 退出菜单项 ID
const ID_EXIT: u32 = 1001;

/// 创建一个 32×32 蓝色托盘图标（内含白色矩形 + 蓝色圆点，模拟相机/截图样式）。
unsafe fn create_tray_icon() -> HICON {
    let w = 32i32;
    let h = 32i32;

    // 1) 创建 32bpp 颜色位图
    let screen_dc = GetDC(HWND::default());
    let color_bmp = CreateCompatibleBitmap(screen_dc, w, h);
    let mem_dc = CreateCompatibleDC(screen_dc);
    let old_bmp = SelectObject(mem_dc, color_bmp);
    let _ = ReleaseDC(HWND::default(), screen_dc);

    // 蓝色背景
    let blue = CreateSolidBrush(COLORREF(0x004A7EB5));
    let rc_bg = RECT { left: 0, top: 0, right: w, bottom: h };
    let _ = FillRect(mem_dc, &rc_bg, blue);
    let _ = DeleteObject(blue);

    // 白色内框 ─ 用圆角矩形更美观
    let white_pen = CreatePen(PS_SOLID, 2, COLORREF(0x00FFFFFF));
    let _ = SelectObject(mem_dc, white_pen);
    let _ = SelectObject(mem_dc, GetStockObject(NULL_BRUSH));
    let _ = RoundRect(mem_dc, 4, 7, w - 4, h - 5, 6, 6);
    let _ = DeleteObject(white_pen);

    // 白色填充下半部（约 11~25 行）表示「镜头」
    let white = CreateSolidBrush(COLORREF(0x00FFFFFF));
    let rc_body = RECT {
        left: 6,
        top: 14,
        right: w - 6,
        bottom: h - 4,
    };
    let _ = FillRect(mem_dc, &rc_body, white);
    let _ = DeleteObject(white);

    // 蓝色「镜头」圆点
    let dot = CreateSolidBrush(COLORREF(0x004A7EB5));
    let rc_dot = RECT {
        left: 12,
        top: 16,
        right: w - 12,
        bottom: h - 8,
    };
    let _ = FillRect(mem_dc, &rc_dot, dot);
    let _ = DeleteObject(dot);

    // 清理内存 DC
    let _ = SelectObject(mem_dc, old_bmp);
    let _ = DeleteDC(mem_dc);

    // 2) 创建单色 mask（全 0 = 不透明）
    let mask = CreateBitmap(w, h, 1, 1, None);

    // 3) 组装图标
    let mut ii: ICONINFO = std::mem::zeroed();
    ii.fIcon = true.into();
    ii.xHotspot = 16;
    ii.yHotspot = 16;
    ii.hbmMask = mask;
    ii.hbmColor = color_bmp;

    let icon = CreateIconIndirect(&ii);
    let _ = DeleteObject(color_bmp);
    let _ = DeleteObject(mask);
    icon.unwrap_or_default()
}

/// 托盘窗口过程
unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TRAY_CALLBACK => {
            let lp = lparam.0 as u32;
            info!("[托盘回调] msg=0x{:X} wparam={} lparam=0x{:X}", msg, wparam.0, lp);

            // 右键弹出菜单
            if lp == WM_RBUTTONUP || lp == WM_CONTEXTMENU {
                info!("[托盘] 右键 → 弹出菜单");
                if let Ok(menu) = CreatePopupMenu() {
                    let _ = AppendMenuW(menu, MF_STRING, ID_EXIT as usize, w!("退出"));
                    let mut pt: POINT = std::mem::zeroed();
                    let _ = GetCursorPos(&mut pt);
                    let _ = SetForegroundWindow(hwnd);
                    let _ = TrackPopupMenu(
                        menu,
                        TPM_RIGHTBUTTON | TPM_LEFTALIGN,
                        pt.x, pt.y, 0, hwnd, None,
                    );
                    let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
                    let _ = DestroyMenu(menu);
                    info!("[托盘] 菜单已关闭");
                }
                return LRESULT(0);
            }
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as u32;
            info!("[托盘] WM_COMMAND id={}", id);
            if id == ID_EXIT {
                info!("[托盘] 退出程序");
                let _ = DestroyWindow(hwnd);
                return LRESULT(0);
            }
        }
        WM_DESTROY => {
            info!("[托盘] WM_DESTROY，清理图标");
            let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = hwnd;
            nid.uID = 1;
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            PostQuitMessage(0);
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

/// 初始化日志
fn init_logger() -> Result<()> {
    use simplelog::{CombinedLogger, ConfigBuilder, LevelFilter, LevelPadding, SharedLogger, WriteLogger};

    let exe = std::env::current_exe().unwrap_or_else(|_| "snip.exe".into());
    let exe_dir = exe
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    let log_dir = exe_dir.join("logs");
    std::fs::create_dir_all(&log_dir)?;
    let log_path = log_dir.join("snip.log");
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)?;

    let config = ConfigBuilder::new()
        .set_time_format_rfc3339()
        .set_level_padding(LevelPadding::Right)
        .build();

    #[allow(unused_mut)]
    let mut loggers: Vec<Box<dyn SharedLogger>> =
        vec![WriteLogger::new(LevelFilter::Info, config.clone(), file)];

    #[cfg(debug_assertions)]
    {
        use simplelog::{ColorChoice, TermLogger, TerminalMode};
        let t = TermLogger::new(
            LevelFilter::Info,
            config.clone(),
            TerminalMode::Stderr,
            ColorChoice::Never,
        );
        loggers.push(t);
    }

    CombinedLogger::init(loggers)?;
    info!("日志已初始化，日志文件: {}", log_path.display());
    Ok(())
}

fn main() -> Result<()> {
    init_logger()?;
    info!("Snip 已启动。F1 截图，F3 贴图。");

    // 单实例互斥体
    {
        use windows::Win32::Foundation::GetLastError;
        use windows::Win32::System::Threading::CreateMutexW;
        let mutex_name: Vec<u16> = "Global\\\\Snip_Screenshot_SingleInstance_9F2A"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let name_pcwstr = windows::core::PCWSTR::from_raw(mutex_name.as_ptr());
        let _mutex = unsafe { CreateMutexW(None, false, name_pcwstr) };
        match _mutex {
            Ok(h) => {
                if unsafe { GetLastError() } == windows::Win32::Foundation::ERROR_ALREADY_EXISTS {
                    error!("Snip 已在运行");
                    let _ = h;
                    return Ok(());
                }
                info!("获得单实例互斥体");
            }
            Err(e) => {
                error!("创建互斥体失败: {e}");
            }
        }
    }

    let (tx, rx) = std::sync::mpsc::channel::<AppEvent>();

    // ── 全局热键线程 ──
    let hot_tx = tx.clone();
    thread::spawn(move || {
        info!("[热键线程] 启动");
        use global_hotkey::hotkey::{Code, HotKey};
        use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager};

        let manager = GlobalHotKeyManager::new().expect("GlobalHotKeyManager 创建失败");
        let f1 = HotKey::new(None, Code::F1);
        let f3 = HotKey::new(None, Code::F3);
        manager.register(f1).ok();
        manager.register(f3).ok();
        info!("[热键线程] F1/F3 注册成功");

        let handler_tx = hot_tx.clone();
        GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
            if e.state != global_hotkey::HotKeyState::Pressed {
                return;
            }
            let f1 = HotKey::new(None, Code::F1);
            let f3 = HotKey::new(None, Code::F3);
            if e.id == f1.id() {
                info!("[热键] F1 -> Capture");
                let _ = handler_tx.send(AppEvent::Capture);
            } else if e.id == f3.id() {
                info!("[热键] F3 -> Paste");
                let _ = handler_tx.send(AppEvent::Paste);
            }
        }));

        let mut msg: MSG = unsafe { std::mem::zeroed() };
        loop {
            let got = unsafe { GetMessageW(&mut msg, None, 0, 0) };
            if got.0 == 0 {
                break;
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        info!("[热键线程] 退出");
    });

    // ── 托盘窗口 ──
    unsafe {
        let hi = windows::Win32::System::LibraryLoader::GetModuleHandleW(None).unwrap_or_default();
        let cls = w!("SnipTrayWindow");
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(tray_wnd_proc),
            hInstance: hi.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: cls,
            ..std::mem::zeroed()
        };
        RegisterClassW(&wc);

        // 创建只用于接收消息的隐藏窗口
        let hwnd = CreateWindowExW(
            Default::default(),
            cls,
            w!("Snip"),
            WS_OVERLAPPEDWINDOW,
            0, 0, 0, 0,
            None,
            None,
            hi,
            None,
        ).unwrap_or_default();
        // 确保窗口正确初始化但不显示
        let _ = ShowWindow(hwnd, SW_HIDE);

        // 创建自定义图标
        let icon = create_tray_icon();

        // 添加托盘图标（NOTIFYICON_VERSION_4 在 Win7+ 会导致右键回调异常，不用）
        let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = 1;
        nid.uFlags = NIF_ICON | NIF_MESSAGE;
        nid.uCallbackMessage = WM_TRAY_CALLBACK;
        nid.hIcon = icon;

        if !Shell_NotifyIconW(NIM_ADD, &nid).as_bool() {
            warn!("[托盘] Shell_NotifyIconW(NIM_ADD) 失败");
        } else {
            info!("[托盘] 图标已添加 (hwnd={:?})", hwnd);
        }

        // ── 主线程事件循环 + 消息泵 ──
        let capturing = Arc::new(AtomicBool::new(false));
        let last: Arc<Mutex<Option<PasteImage>>> = Arc::new(Mutex::new(None));

        'main: loop {
            // 泵 Windows 消息（每 100ms 轮询一次）
            let mut msg: MSG = std::mem::zeroed();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    info!("主线程收到 WM_QUIT");
                    break 'main;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            // 检查热键事件（100ms 超时）
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(AppEvent::Capture) => {
                    if capturing.load(Ordering::SeqCst) {
                        continue;
                    }
                    capturing.store(true, Ordering::SeqCst);
                    match capture::capture_monitor_under_cursor() {
                        Ok(screen) => {
                            info!("抓屏成功 {}x{}", screen.phys_w, screen.phys_h);
                            overlay::run(screen, capturing.clone(), last.clone());
                        }
                        Err(e) => error!("capture failed: {e}"),
                    }
                    capturing.store(false, Ordering::SeqCst);
                }
                Ok(AppEvent::Paste) => {
                    let img = last.lock().unwrap().clone();
                    match img {
                        Some(img) => {
                            info!("贴图 {}x{}", img.width, img.height);
                            paste::run(img);
                        }
                        None => info!("尚无截图可贴图"),
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    info!("热键线程已断开，退出");
                    break;
                }
            }
        }

        // 退出前清理托盘图标
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        let _ = DestroyIcon(icon);
    }

    info!("Snip 退出");
    Ok(())
}
