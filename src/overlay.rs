//! 截图覆盖层：全屏透明窗口，显示底图 + 框选 + 放大镜 + 取色。

use crate::PasteImage;
use eframe::egui::{
    self, vec2, Align2, Color32, Frame, Key, Painter, Pos2, Rect, Stroke, TextureHandle, Vec2,
};
use std::sync::{Arc, Mutex};
use std::sync::atomic::AtomicBool;

use crate::capture::Screen;

pub struct CaptureOverlay {
    tex: Option<TextureHandle>,
    scale: f32,
    phys_w: u32,
    phys_h: u32,
    rgba: Vec<u8>,
    anchor: Option<Pos2>,
    pointer: Pos2,
    dragging: bool,
    _capturing: Arc<AtomicBool>,
    last: Arc<Mutex<Option<PasteImage>>>,
}

impl CaptureOverlay {
    pub fn new(
        screen: Screen,
        capturing: Arc<AtomicBool>,
        last: Arc<Mutex<Option<PasteImage>>>,
    ) -> Self {
        let Screen {
            phys_w,
            phys_h,
            scale,
            rgba,
            ..
        } = screen;
        Self {
            tex: None,
            scale,
            phys_w,
            phys_h,
            rgba,
            anchor: None,
            pointer: Pos2::ZERO,
            dragging: false,
            _capturing: capturing,
            last,
        }
    }

    fn tex_id(&self) -> egui::TextureId {
        self.tex.as_ref().map(|t| t.id()).unwrap_or_default()
    }

    fn pixel(&self, x: f32, y: f32) -> [u8; 3] {
        let x = (x.floor().max(0.0) as u32).min(self.phys_w.saturating_sub(1));
        let y = (y.floor().max(0.0) as u32).min(self.phys_h.saturating_sub(1));
        let i = (y * self.phys_w + x) as usize * 4;
        [self.rgba[i], self.rgba[i + 1], self.rgba[i + 2]]
    }

    fn selection(&self) -> Option<Rect> {
        self.anchor.map(|a| Rect::from_two_pos(a, self.pointer))
    }

    fn copy_image_to_clipboard(&self, rgba: &[u8], w: u32, h: u32) {
        match arboard::Clipboard::new() {
            Ok(mut cb) => {
                let _ = cb.set_image(arboard::ImageData {
                    width: w as usize,
                    height: h as usize,
                    bytes: std::borrow::Cow::Borrowed(rgba),
                });
            }
            Err(e) => eprintln!("clipboard error: {e}"),
        }
    }

    fn confirm(&mut self, ctx: &egui::Context) {
        let (x0, y0, x1, y1) = if let Some(r) = self.selection() {
            (
                (r.min.x * self.scale).floor().max(0.0) as u32,
                (r.min.y * self.scale).floor().max(0.0) as u32,
                (r.max.x * self.scale).ceil().min(self.phys_w as f32) as u32,
                (r.max.y * self.scale).ceil().min(self.phys_h as f32) as u32,
            )
        } else {
            (0, 0, self.phys_w, self.phys_h)
        };
        let cw = (x1 - x0).max(1);
        let ch = (y1 - y0).max(1);
        let mut out = Vec::with_capacity(cw as usize * ch as usize * 4);
        for y in y0..y0 + ch {
            let row_start = (y * self.phys_w + x0) as usize * 4;
            out.extend_from_slice(&self.rgba[row_start..row_start + cw as usize * 4]);
        }
        self.copy_image_to_clipboard(&out, cw, ch);
        *self.last.lock().unwrap() = Some(PasteImage {
            width: cw,
            height: ch,
            rgba: out,
        });
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn copy_color(&self) {
        let x = self.pointer.x * self.scale;
        let y = self.pointer.y * self.scale;
        let [r, g, b] = self.pixel(x, y);
        let hex = format!("#{:02X}{:02X}{:02X}", r, g, b);
        if let Ok(mut cb) = arboard::Clipboard::new() {
            let _ = cb.set_text(hex);
        }
    }

    fn draw_magnifier(&self, painter: &Painter, pos: Pos2) {
        let mag_size = 16.0;
        let zoom = 8.0;
        let box_px = mag_size * zoom;

        let cx = self.pointer.x * self.scale;
        let cy = self.pointer.y * self.scale;
        let half = mag_size / 2.0;
        let pw = self.phys_w as f32;
        let ph = self.phys_h as f32;

        let uv_min = Pos2::new(((cx - half).max(0.0)) / pw, ((cy - half).max(0.0)) / ph);
        let uv_max = Pos2::new(((cx + half).min(pw)) / pw, ((cy + half).min(ph)) / ph);

        let draw_rect = Rect::from_min_size(pos + vec2(24.0, 24.0), vec2(box_px, box_px));
        painter.image(self.tex_id(), draw_rect, Rect::from_min_max(uv_min, uv_max), Color32::WHITE);
        painter.rect_stroke(draw_rect, 4.0, Stroke::new(2.0, Color32::WHITE));
        let c = draw_rect.center();
        painter.line_segment(
            [Pos2::new(c.x - 8.0, c.y), Pos2::new(c.x + 8.0, c.y)],
            Stroke::new(1.0, Color32::from_rgb(255, 80, 80)),
        );
        painter.line_segment(
            [Pos2::new(c.x, c.y - 8.0), Pos2::new(c.x, c.y + 8.0)],
            Stroke::new(1.0, Color32::from_rgb(255, 80, 80)),
        );

        let px = cx as i32;
        let py = cy as i32;
        let [r, g, b] = self.pixel(cx, cy);
        let hex = format!("#{:02X}{:02X}{:02X}", r, g, b);
        let label = format!("x:{px} y:{py}\nrgb:{},{},{}\n{}", r, g, b, hex);
        let text_rect = draw_rect.translate(vec2(0.0, box_px + 6.0));
        painter.text(
            text_rect.min,
            Align2::LEFT_TOP,
            label,
            egui::FontId::monospace(14.0),
            Color32::WHITE,
        );
    }
}

impl eframe::App for CaptureOverlay {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if ctx.input(|i| i.key_pressed(Key::Enter)) {
            self.confirm(ctx);
            return;
        }
        if ctx.input(|i| i.key_pressed(Key::C)) {
            self.copy_color();
        }

        if let Some(p) = ctx.pointer_latest_pos() {
            let pressed = ctx.input(|i| i.pointer.primary_pressed());
            let released = ctx.input(|i| i.pointer.primary_released());
            if pressed {
                self.anchor = Some(p);
                self.dragging = true;
                self.pointer = p;
            } else if self.dragging {
                self.pointer = p;
            }
            if released {
                self.dragging = false;
            }
        }

        egui::CentralPanel::default()
            .frame(Frame::none())
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                let painter = ui.painter();
                let tex_id = self.tex_id();

                painter.image(
                    tex_id,
                    rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
                painter.rect_filled(rect, 0.0, Color32::from_black_alpha(120));
                if let Some(sel) = self.selection() {
                    let uv = Rect::from_min_max(
                        Pos2::new(
                            (sel.min.x * self.scale) / self.phys_w as f32,
                            (sel.min.y * self.scale) / self.phys_h as f32,
                        ),
                        Pos2::new(
                            (sel.max.x * self.scale) / self.phys_w as f32,
                            (sel.max.y * self.scale) / self.phys_h as f32,
                        ),
                    );
                    painter.image(tex_id, sel, uv, Color32::WHITE);
                    painter.rect_stroke(sel, 0.0, Stroke::new(2.0, Color32::WHITE));
                }

                self.draw_magnifier(painter, self.pointer);

                painter.text(
                    Pos2::new(12.0, 12.0),
                    Align2::LEFT_TOP,
                    "拖拽框选 · Enter 复制 · C 取色 · Esc 取消",
                    egui::FontId::proportional(16.0),
                    Color32::WHITE,
                );
            });
    }
}

/// 运行覆盖层：传入已抓屏数据。
pub fn run(screen: Screen, capturing: Arc<AtomicBool>, last: Arc<Mutex<Option<PasteImage>>>) {
    let phys_w = screen.phys_w;
    let phys_h = screen.phys_h;
    let scale = screen.scale;
    let log_left = screen.log_left;
    let log_top = screen.log_top;
    let log_w = screen.log_w;
    let log_h = screen.log_h;
    let rgba = screen.rgba.clone();

    let native = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_position([log_left, log_top])
            .with_inner_size([log_w, log_h])
            .with_decorations(false)
            .with_transparent(true)
            .with_always_on_top()
            .with_taskbar(false)
            .with_resizable(false),
        ..Default::default()
    };

    let _ = eframe::run_native(
        "snip-capture",
        native,
        Box::new(move |cc| {
            let color_image =
                egui::ColorImage::from_rgba_unmultiplied([phys_w as usize, phys_h as usize], &rgba);
            let tex = cc.egui_ctx.load_texture("screen", color_image, Default::default());
            let mut app = CaptureOverlay::new(
                Screen {
                    phys_w,
                    phys_h,
                    scale,
                    rgba,
                    log_left,
                    log_top,
                    log_w,
                    log_h,
                },
                capturing,
                last,
            );
            app.tex = Some(tex);
            Ok(Box::new(app))
        }),
    );
}

#[allow(dead_code)]
fn _anchor_v(_: Vec2) {}
