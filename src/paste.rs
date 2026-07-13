//! 贴图浮动窗口：显示上次截图，可拖拽 / 滚轮缩放 / Esc 关闭。

use crate::PasteImage;
use eframe::egui::{
    self, vec2, Align2, Color32, Event, FontId, Frame, Key, Painter, Pos2, Rect, TextureHandle,
    Vec2,
};

pub struct PasteApp {
    tex: Option<TextureHandle>,
    focus_sent: bool,
    image_w: f32,
    image_h: f32,
    zoom: f32,
    dragging: bool,
    drag_start: Pos2,
    drag_origin: Pos2,
}

impl PasteApp {
    pub fn new(img: &PasteImage) -> Self {
        Self {
            tex: None,
            focus_sent: false,
            image_w: img.width as f32,
            image_h: img.height as f32,
            zoom: 1.0,
            dragging: false,
            drag_start: Pos2::ZERO,
            drag_origin: Pos2::ZERO,
        }
    }

    fn tex_id(&self) -> egui::TextureId {
        self.tex
            .as_ref()
            .map(|t| t.id())
            .unwrap_or_default()
    }
}

impl eframe::App for PasteApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if !self.focus_sent {
            self.focus_sent = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if ctx.input(|i| i.pointer.secondary_pressed()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }

        // 滚轮缩放
        let mut wheel = 0.0;
        ctx.input(|i| {
            for e in &i.events {
                if let Event::MouseWheel { delta, .. } = e {
                    wheel += delta.y;
                }
            }
        });
        if wheel != 0.0 {
            self.zoom = (self.zoom * (1.0 + wheel.signum() * 0.1).max(0.2)).clamp(0.2, 8.0);
            let size = vec2(self.image_w * self.zoom, self.image_h * self.zoom);
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
        }

        // 拖拽移动：用全局光标位置 - 窗口内偏移计算窗口位置。
        if let Some(cur) = ctx.pointer_latest_pos() {
            let down = ctx.input(|i| i.pointer.primary_down());
            if down {
                if !self.dragging {
                    self.dragging = true;
                    self.drag_start = cur;
                    // 全局光标 - 窗口内偏移 = 窗口左上角（逻辑坐标）
                    if let Some(g) = global_cursor_pos() {
                        self.drag_origin = (g - cur).to_pos2();
                    } else {
                        self.drag_origin = Pos2::ZERO;
                    }
                } else {
                    let np = self.drag_origin + (cur - self.drag_start);
                    self.drag_origin = np;
                    ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(np));
                }
            } else {
                self.dragging = false;
            }
        }

        let size = vec2(self.image_w * self.zoom, self.image_h * self.zoom);
        egui::CentralPanel::default()
            .frame(Frame::none().fill(Color32::TRANSPARENT))
            .show(ctx, |ui| {
                ui.painter().image(
                    self.tex_id(),
                    Rect::from_min_size(Pos2::ZERO, size),
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            });

        let hint: Painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Tooltip,
            egui::Id::new("paste-hint"),
        ));
        hint.text(
            Pos2::new(size.x + 4.0, size.y + 4.0),
            Align2::LEFT_BOTTOM,
            "Esc/右键关闭 · 滚轮缩放 · 拖拽移动",
            FontId::proportional(11.0),
            Color32::from_white_alpha(160),
        );
    }
}

/// 居中弹出贴图窗口。
pub fn run(img: PasteImage) {
    let w = img.width as f32;
    let h = img.height as f32;
    let rgba = img.rgba.clone();
    let native = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([w, h])
            .with_decorations(false)
            .with_transparent(true)
            .with_always_on_top()
            .with_taskbar(false)
            .with_resizable(false),
        ..Default::default()
    };
    let _ = eframe::run_native(
        "snip-paste",
        native,
        Box::new(move |cc| {
            let ci = egui::ColorImage::from_rgba_unmultiplied(
                [img.width as usize, img.height as usize],
                &rgba,
            );
            let tex = cc.egui_ctx.load_texture("paste", ci, Default::default());
            let mut app = PasteApp::new(&img);
            app.tex = Some(tex);
            Ok(Box::new(app))
        }),
    );
}

#[allow(dead_code)]
fn _anchor(_v: Vec2) {}

/// 读取全局光标位置（逻辑像素 = 物理 / 系统 DPI 96）。
fn global_cursor_pos() -> Option<Pos2> {
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let mut p = windows::Win32::Foundation::POINT { x: 0, y: 0 };
    if unsafe { GetCursorPos(&mut p) }.is_ok() {
        Some(Pos2::new(p.x as f32, p.y as f32))
    } else {
        None
    }
}
