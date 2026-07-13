//! 抓取鼠标当前所在显示器的物理像素画面（GDI BitBlt）。

use anyhow::{anyhow, Result};
use std::mem::zeroed;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetDC,
    GetMonitorInfoW, HGDIOBJ, HMONITOR, MONITORINFO, MONITORINFOEXW, MONITOR_DEFAULTTONEAREST,
    ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, HDC,
};
use windows::Win32::Graphics::Gdi::MonitorFromPoint;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

/// 一次抓屏结果。rgba 为自上而下、RGBA、已不透明。
pub struct Screen {
    pub phys_w: u32,
    pub phys_h: u32,
    /// 显示器左上角在"逻辑桌面"中的逻辑坐标（供 eframe 视口定位）。
    pub log_left: f32,
    pub log_top: f32,
    /// 该显示器在逻辑坐标系下的尺寸（= 物理 / scale）。
    pub log_w: f32,
    pub log_h: f32,
    /// dpi/96，用于将窗口逻辑坐标映射回物理像素采样。
    pub scale: f32,
    pub rgba: Vec<u8>,
}

/// 取鼠标所在显示器，并抓取它的画面。
pub fn capture_monitor_under_cursor() -> Result<Screen> {
    log::info!("[capture] 获取鼠标位置...");
    let mut cursor = POINT { x: 0, y: 0 };
    unsafe { GetCursorPos(&mut cursor) }?;
    log::info!("[capture] 鼠标位置: ({}, {})", cursor.x, cursor.y);

    log::info!("[capture] MonitorFromPoint...");
    let hmon: HMONITOR = unsafe { MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST) };
    if hmon.is_invalid() {
        return Err(anyhow!("MonitorFromPoint failed"));
    }
    log::info!("[capture] 显示器句柄有效");

    // 读取显示器物理矩形。
    let mut info: MONITORINFOEXW = unsafe { zeroed() };
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    unsafe { GetMonitorInfoW(hmon, &mut info as *mut _ as *mut MONITORINFO) }.ok()?;
    let rc = info.monitorInfo.rcMonitor;
    let left = rc.left;
    let top = rc.top;
    let phys_w = (rc.right - rc.left) as u32;
    let phys_h = (rc.bottom - rc.top) as u32;

    // 有效 DPI -> 逻辑尺寸。
    let mut dpi_x: u32 = 96;
    let mut dpi_y: u32 = 96;
    unsafe { GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }?;
    let scale = dpi_x as f32 / 96.0;
    let log_left = left as f32 / scale;
    let log_top = top as f32 / scale;
    let log_w = phys_w as f32 / scale;
    let log_h = phys_h as f32 / scale;
    log::info!("[capture] 物理: {}x{}, DPI: {}x{}, scale={:.2}, 逻辑: {:.0}x{:.0}", phys_w, phys_h, dpi_x, dpi_y, scale, log_w, log_h);

    // 抓取物理像素。
    let screen_dc = unsafe { GetDC(HWND::default()) };
    if screen_dc.is_invalid() {
        return Err(anyhow!("GetDC(null) failed"));
    }

    let rgba = unsafe {
        let mem_dc: HDC = CreateCompatibleDC(screen_dc);
        let bmp = CreateCompatibleBitmap(screen_dc, phys_w as i32, phys_h as i32);
        let old: HGDIOBJ = SelectObject(mem_dc, bmp);
        log::info!("[capture] BitBlt 抓屏...");
        BitBlt(
            mem_dc,
            0,
            0,
            phys_w as i32,
            phys_h as i32,
            screen_dc,
            left,
            top,
            windows::Win32::Graphics::Gdi::SRCCOPY,
        )?;

        let mut bmi: BITMAPINFO = zeroed();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = phys_w as i32;
        bmi.bmiHeader.biHeight = -(phys_h as i32); // 负：top-down
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = 0; // BI_RGB

        let mut buf = vec![0u8; phys_w as usize * phys_h as usize * 4];
        GetDIBits(
            mem_dc,
            bmp,
            0,
            phys_h,
            Some(buf.as_mut_ptr() as *mut core::ffi::c_void),
            &mut bmi,
            DIB_RGB_COLORS,
        );

        // 释放 GDI 资源
        SelectObject(mem_dc, old);
        let _ = DeleteObject(bmp);
        let _ = DeleteDC(mem_dc);

        log::info!("[capture] GetDIBits 完成，BGRA->RGBA 转换中...");
        // BGRA -> RGBA，并置 alpha=255。
        for px in buf.chunks_exact_mut(4) {
            let (b, g, r) = (px[0], px[1], px[2]);
            px[0] = r;
            px[1] = g;
            px[2] = b;
            px[3] = 255;
        }
        buf
    };

    unsafe {
        ReleaseDC(HWND::default(), screen_dc);
    }

    log::info!("[capture] 抓屏完成 {}x{}", phys_w, phys_h);
    Ok(Screen {
        phys_w,
        phys_h,
        log_left,
        log_top,
        log_w,
        log_h,
        scale,
        rgba,
    })
}
