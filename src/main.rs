//! Snipaste 风格截图工具（MVP）：F1 截图，F3 贴图。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod capture;
mod overlay;
mod paste;

use anyhow::Result;
use log::{error, info};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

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

/// 初始化日志：写到可执行文件（安装）目录下的 logs/snip.log。
/// 调试构建额外把日志镜像到 stderr，方便实时观察热键触发。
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

    // 调试模式下同时输出到 stderr，便于在没打开日志文件时也能看到热键事件。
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
    // 日志必须最先初始化，否则互斥体冲突等早期错误无法记录。
    init_logger()?;
    info!("Snip 已启动。F1 截图，F3 贴图。日志位置: logs/snip.log");

    // 单实例互斥体：若已有实例在运行（仍占用 F1/F3 热键），新实例直接退出，
    // 否则会出现"按 F1 没反应"——其实是旧进程注册了热键、新进程注册失败。
    {
        use windows::Win32::Foundation::GetLastError;
        use windows::Win32::System::Threading::CreateMutexW;
        let mutex_name: Vec<u16> = "Global\\Snip_Screenshot_SingleInstance_9F2A"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let name_pcwstr = windows::core::PCWSTR::from_raw(mutex_name.as_ptr());
        let _mutex = unsafe { CreateMutexW(None, false, name_pcwstr) };
        match _mutex {
            Ok(h) => {
                if unsafe { GetLastError() } == windows::Win32::Foundation::ERROR_ALREADY_EXISTS {
                    error!("Snip 已在运行（互斥体已存在），本实例退出以避免热键冲突");
                    let _ = h;
                    return Ok(());
                }
                info!("获得单实例互斥体，进程唯一");
            }
            Err(e) => {
                error!("创建单实例互斥体失败: {e}（继续运行，但可能存在热键冲突）");
            }
        }
    }

    let (tx, rx) = std::sync::mpsc::channel::<AppEvent>();

    // 全局热键线程：必须在同一线程创建 manager 并跑消息泵（Windows 要求）。
    // RegisterHotKey 的 WM_HOTKEY 会投递到创建窗口的线程队列，
    // 所以 manager 与它所在的消息泵必须在同一个线程上。
    let hot_tx = tx.clone();
    thread::spawn(move || {
        info!("[热键线程] 启动");
        use global_hotkey::hotkey::{Code, HotKey};
        use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager};

        let manager = match GlobalHotKeyManager::new() {
            Ok(m) => {
                info!("[热键线程] GlobalHotKeyManager 创建成功");
                m
            }
            Err(e) => {
                error!("[热键线程] GlobalHotKeyManager 创建失败: {e}");
                return;
            }
        };

        let f1 = HotKey::new(None, Code::F1);
        let f3 = HotKey::new(None, Code::F3);
        info!("[热键线程] 注册 F1 (id={})...", f1.id());
        if let Err(e) = manager.register(f1) {
            error!("[热键线程] F1 注册失败: {e}");
        } else {
            info!("[热键线程] F1 注册成功");
        }
        info!("[热键线程] 注册 F3 (id={})...", f3.id());
        if let Err(e) = manager.register(f3) {
            error!("[热键线程] F3 注册失败: {e}");
        } else {
            info!("[热键线程] F3 注册成功");
        }
        info!("[热键线程] 热键注册完毕，准备启动消息泵");

        // 事件回调跨线程把事件发回主线程。
        let handler_tx = hot_tx.clone();
        GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
            info!("[热键回调] 收到事件: id={}, state={:?}", e.id, e.state);
            if e.state != global_hotkey::HotKeyState::Pressed {
                return;
            }
            let f1 = HotKey::new(None, Code::F1);
            let f3 = HotKey::new(None, Code::F3);
            if e.id == f1.id() {
                info!("[热键回调] F1 -> Capture");
                let _ = handler_tx.send(AppEvent::Capture);
            } else if e.id == f3.id() {
                info!("[热键回调] F3 -> Paste");
                let _ = handler_tx.send(AppEvent::Paste);
            } else {
                info!("[热键回调] 未知热键 id={}", e.id);
            }
        }));

        // 消息泵：与 manager 同一线程。Windows 通过 WM_HOTKEY 投递热键事件到此线程队列。
        use windows::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, GetMessageW, TranslateMessage, MSG,
        };
        info!("[热键线程] 消息泵启动 (GetMessageW loop)");
        let mut msg: MSG = unsafe { std::mem::zeroed() };
        let mut pump_count: u64 = 0;
        loop {
            let got = unsafe { GetMessageW(&mut msg, None, 0, 0) };
            if got.0 == 0 {
                info!("[热键线程] 收到 WM_QUIT，消息泵退出");
                break;
            }
            pump_count += 1;
            if pump_count.is_multiple_of(1000) {
                info!("[热键线程] 消息泵已处理 {} 条消息", pump_count);
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    });

    let capturing = Arc::new(AtomicBool::new(false));
    let last: Arc<Mutex<Option<PasteImage>>> = Arc::new(Mutex::new(None));
    // 主线程事件循环：eframe 必须在主线程运行（Windows 要求），
    // 所以 overlay/paste 直接在主线程启动，关闭后自动回到此循环。
    for ev in rx {
        match ev {
            AppEvent::Capture => {
                if capturing.load(Ordering::SeqCst) {
                    info!("截图进行中，忽略重复触发");
                    continue;
                }
                capturing.store(true, Ordering::SeqCst);
                match capture::capture_monitor_under_cursor() {
                    Ok(screen) => {
                        info!("抓屏成功 {}x{}", screen.phys_w, screen.phys_h);
                        // overlay::run 内部会阻塞在 eframe::run_native，
                        // 直到用户关闭覆盖层后才返回，主线程恢复事件循环。
                        overlay::run(screen, capturing.clone(), last.clone());
                    }
                    Err(e) => {
                        error!("capture failed: {e}");
                    }
                }
                capturing.store(false, Ordering::SeqCst);
            }
            AppEvent::Paste => {
                let img = last.lock().unwrap().clone();
                match img {
                    Some(img) => {
                        info!("贴图 {}x{}", img.width, img.height);
                        paste::run(img);
                    }
                    None => {
                        info!("尚无截图可贴图");
                    }
                }
            }
        }
    }
    info!("Snip 退出");
    Ok(())
}
