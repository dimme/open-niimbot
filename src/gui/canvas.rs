//! The drawing area: shows the rendered label and lets elements be moved.

use eframe::egui::{
    self, Color32, ColorImage, CursorIcon, Key, Pos2, Rect, Sense, Shape, Stroke, StrokeKind,
    TextureFilter, TextureHandle, TextureOptions, Ui, Vec2, pos2, vec2,
};

use super::document::{Document, Preview};
use crate::label::Element;
use crate::printer::HEAD_DOTS;
use crate::render::{Bitmap, DOTS_PER_MM};

const PADDING: f32 = 24.0;
const HANDLE: f32 = 10.0;
/// In mm.
const MIN_SIZE: f64 = 1.0;
const ACCENT: Color32 = Color32::from_rgb(0x0A, 0x84, 0xFF);
pub const PROBLEM: Color32 = Color32::from_rgb(0xD9, 0x30, 0x25);

/// Dots stay sharp when enlarged, and are blended when made smaller.
const SHARP: TextureOptions = TextureOptions {
    magnification: TextureFilter::Nearest,
    minification: TextureFilter::Linear,
    ..TextureOptions::LINEAR
};

pub fn load_texture(ctx: &egui::Context, name: &str, image: &Bitmap) -> TextureHandle {
    let size = [image.width as usize, image.height as usize];
    ctx.load_texture(name, ColorImage::from_gray(size, &image.to_grey()), SHARP)
}

struct Drag {
    resize: bool,
    start: Pos2,
    /// Position and size of the element at the start.
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

#[derive(Default)]
pub struct Canvas {
    drawn: Option<(u64, TextureHandle, Preview)>,
    drag: Option<Drag>,
}

/// Where the label is on the screen.
#[derive(Clone, Copy)]
struct Paper {
    rect: Rect,
    /// Screen points per millimetre.
    scale: f32,
}

impl Paper {
    fn new(area: Rect, width: f64, height: f64) -> Self {
        let (width, height) = (width as f32, height as f32);
        let room = (area.size() - Vec2::splat(2.0 * PADDING)).max(Vec2::splat(1.0));
        let scale = (room.x / width).min(room.y / height);
        Self { rect: Rect::from_center_size(area.center(), vec2(width, height) * scale), scale }
    }

    fn element(&self, element: &Element) -> Rect {
        let corner = vec2(element.x as f32, element.y as f32) * self.scale;
        let size = vec2(element.w as f32, element.h as f32) * self.scale;
        Rect::from_min_size(self.rect.min + corner, size)
    }

    fn handle(&self, element: &Element) -> Rect {
        Rect::from_center_size(self.element(element).max, Vec2::splat(HANDLE))
    }

    fn element_at(&self, elements: &[Element], point: Pos2) -> Option<usize> {
        elements.iter().rposition(|element| self.element(element).expand(3.0).contains(point))
    }
}

impl Canvas {
    /// Why the label cannot be drawn completely, or nothing.
    pub fn problem(&self) -> &str {
        self.drawn.as_ref().map_or("", |(_, _, preview)| &preview.problem)
    }

    /// Draw the label again if it was changed.
    pub fn refresh(&mut self, ctx: &egui::Context, document: &Document) {
        if self.drawn.as_ref().is_none_or(|(version, ..)| *version != document.version) {
            let preview = Preview::new(&document.label);
            let texture = load_texture(ctx, "label", &preview.image);
            self.drawn = Some((document.version, texture, preview));
        }
    }

    pub fn show(&mut self, ui: &mut Ui, document: &mut Document) {
        let area = ui.available_rect_before_wrap();
        let response = ui.interact(area, ui.scope_id().with("canvas"), Sense::click_and_drag());
        let paper = Paper::new(area, document.label.width, document.label.height);
        if response.contains_pointer() || self.drag.is_some() {
            self.mouse(ui, document, paper, response.contains_pointer());
        }
        self.refresh(ui.ctx(), document);
        let around = if ui.visuals().dark_mode { 45 } else { 215 };
        ui.painter().rect_filled(area, 0.0, Color32::from_gray(around));
        self.paint(ui, document, paper);
    }

    fn paint(&self, ui: &Ui, document: &mut Document, paper: Paper) {
        let Some((_, texture, preview)) = &self.drawn else { return };
        let painter = ui.painter();
        let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        painter.image(texture.id(), paper.rect, whole, Color32::WHITE);

        // The strips outside the print head stay blank.
        let excess = (document.label.width - f64::from(HEAD_DOTS) / DOTS_PER_MM) / 2.0;
        if excess > 0.0 {
            let size = vec2(excess as f32 * paper.scale, paper.rect.height());
            let right = pos2(paper.rect.right() - size.x, paper.rect.top());
            for corner in [paper.rect.min, right] {
                let strip = Rect::from_min_size(corner, size);
                painter.rect_filled(strip, 0.0, PROBLEM.gamma_multiply(0.16));
            }
        }

        for element in preview.broken.iter().filter_map(|i| document.label.elements.get(*i)) {
            let rect = paper.element(element);
            let corners = [
                rect.left_top(),
                rect.right_top(),
                rect.right_bottom(),
                rect.left_bottom(),
                rect.left_top(),
            ];
            painter.extend(Shape::dashed_line(&corners, Stroke::new(1.5, PROBLEM), 6.0, 4.0));
        }
        if let Some(element) = document.selected() {
            let stroke = Stroke::new(1.5, ACCENT);
            painter.rect_stroke(paper.element(element), 0.0, stroke, StrokeKind::Middle);
            painter.rect_filled(paper.handle(element), 0.0, ACCENT);
        }
    }

    fn mouse(&mut self, ui: &Ui, document: &mut Document, paper: Paper, over: bool) {
        let (point, pressed, down, alt) = ui.input(|input| {
            let pointer = &input.pointer;
            let point = pointer.interact_pos();
            (point, pointer.primary_pressed(), pointer.primary_down(), input.modifiers.alt)
        });
        let Some(point) = point else { return };
        if pressed && over {
            // Whatever was typed in is done now.
            ui.memory_mut(egui::Memory::stop_text_input);
            document.remember();
            self.press(document, paper, point);
        }
        if let Some(drag) = &self.drag {
            if let Some(element) = document.selection.map(|i| &document.label.elements[i]) {
                let element = drag.apply(element, point, paper.scale, alt, &document.label);
                let selected = document.selected().expect("it was there just now");
                if *selected != element {
                    *selected = element;
                    document.touch();
                }
            }
            if !down {
                self.drag = None;
                document.remember();
            }
        } else if over {
            let on_handle =
                document.selected().is_some_and(|element| paper.handle(element).contains(point));
            ui.set_cursor_icon(if on_handle {
                CursorIcon::ResizeNwSe
            } else if paper.element_at(&document.label.elements, point).is_some() {
                CursorIcon::Move
            } else {
                CursorIcon::Default
            });
        }
    }

    fn press(&mut self, document: &mut Document, paper: Paper, point: Pos2) {
        let selected = document.selected();
        let resize = selected
            .as_ref()
            .is_some_and(|element| paper.handle(element).expand(HANDLE / 2.0).contains(point));
        // Clicking inside the selection keeps it, even below another element.
        let keep = resize || selected.is_some_and(|e| paper.element(e).contains(point));
        if !keep {
            document.selection = paper.element_at(&document.label.elements, point);
        }
        self.drag = document.selected().map(|element| Drag {
            resize,
            start: point,
            x: element.x,
            y: element.y,
            w: element.w,
            h: element.h,
        });
    }
}

impl Drag {
    /// The element as it is with the mouse at this point.
    fn apply(
        &self,
        element: &Element,
        point: Pos2,
        scale: f32,
        fine: bool,
        label: &crate::label::Label,
    ) -> Element {
        let delta = (point - self.start) / scale;
        let mut element = element.clone();
        if delta == Vec2::ZERO {
            return element;
        }
        let grid = if fine { 1.0 / DOTS_PER_MM } else { 0.5 };
        let snap = |value: f64, delta: f32| ((value + f64::from(delta)) / grid).round() * grid;
        if self.resize {
            element.w = snap(self.w, delta.x).clamp(MIN_SIZE, 2.0 * label.width);
            element.h = snap(self.h, delta.y).clamp(MIN_SIZE, 2.0 * label.height);
        } else {
            // Keep a corner on the label so elements cannot get lost.
            element.x = snap(self.x, delta.x).max(1.0 - self.w).min(label.width - 1.0);
            element.y = snap(self.y, delta.y).max(1.0 - self.h).min(label.height - 1.0);
        }
        element
    }
}

/// Move the selection with the arrow keys. Escape lets go of it.
pub fn keyboard(ctx: &egui::Context, document: &mut Document) {
    let (mut dx, mut dy, mut escape) = (0.0, 0.0, false);
    ctx.input(|input| {
        let step = if input.modifiers.shift { 1.0 } else { 0.25 };
        let presses = |key| input.num_presses(key) as f64 * step;
        dx = presses(Key::ArrowRight) - presses(Key::ArrowLeft);
        dy = presses(Key::ArrowDown) - presses(Key::ArrowUp);
        escape = input.key_pressed(Key::Escape);
    });
    if escape {
        document.selection = None;
    }
    if (dx, dy) != (0.0, 0.0)
        && let Some(element) = document.selected()
    {
        element.x += dx;
        element.y += dy;
        document.touch();
        document.remember();
    }
}
