//! Snipaste 风格截图工具（MVP）：F1 截图，F3 贴图。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod capture;
mod overlay;
mod paste;

use anyhow::Result;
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

fn main() -> Result<()> {
    let (tx, rx) = std::sync::mpsc::channel::<AppEvent>();

    // 全局热键线程：注册后需要消息泵来接收 WM_HOTKEY。
    {
        use global_hotkey::hotkey::{Code, HotKey};
        use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager};
        let manager = GlobalHotKeyManager::new().expect("hotkey manager");
        let f1 = HotKey::new(None, Code::F1);
        let f3 = HotKey::new(None, Code::F3);
        let _ = manager.register(f1);
        let _ = manager.register(f3);

        let hot_tx = tx.clone();
        GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
            if e.state != global_hotkey::HotKeyState::Pressed {
                return;
            }
            let f1 = HotKey::new(None, Code::F1);
            let f3 = HotKey::new(None, Code::F3);
            if e.id == f1.id() {
                let _ = hot_tx.send(AppEvent::Capture);
            } else if e.id == f3.id() {
                let _ = hot_tx.send(AppEvent::Paste);
            }
        }));

        // 消息泵：Windows 通过线程消息队列投递 WM_HOTKEY。
        thread::spawn(move || loop {
            use windows::Win32::UI::WindowsAndMessaging::{
                DispatchMessageW, GetMessageW, TranslateMessage, MSG,
            };
            let mut msg: MSG = unsafe { std::mem::zeroed() };
            let got = unsafe { GetMessageW(&mut msg, None, 0, 0) };
            if got.0 == 0 {
                break; // WM_QUIT
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        });
    }

    let capturing = Arc::new(AtomicBool::new(false));
    let last: Arc<Mutex<Option<PasteImage>>> = Arc::new(Mutex::new(None));

    println!("Snip 已启动。F1 截图，F3 贴图。");

    for ev in rx {
        match ev {
            AppEvent::Capture => {
                if capturing.load(Ordering::SeqCst) {
                    continue; // 正在截图，忽略重复触发
                }
                capturing.store(true, Ordering::SeqCst);
                let cap = capturing.clone();
                let last_c = last.clone();
                thread::spawn(move || {
                    match capture::capture_monitor_under_cursor() {
                        Ok(screen) => overlay::run(screen, cap.clone(), last_c),
                        Err(e) => {
                            eprintln!("capture failed: {e}");
                            cap.store(false, Ordering::SeqCst);
                        }
                    }
                    cap.store(false, Ordering::SeqCst);
                });
            }
            AppEvent::Paste => {
                let img = last.lock().unwrap().clone();
                if let Some(img) = img {
                    thread::spawn(move || paste::run(img));
                } else {
                    println!("尚无截图可贴图");
                }
            }
        }
    }

    Ok(())
}
