//! Dialogs for printing, templates and choosing a printer.

use std::collections::HashMap;

use eframe::egui::text::{CCursor, CCursorRange};
use eframe::egui::{
    self, Align, Button, ComboBox, Context, DragValue, Frame, Grid, Id, Key, Layout, Modal,
    ProgressBar, RichText, ScrollArea, Sense, Stroke, StrokeKind, TextEdit, TextureHandle, Ui,
    vec2,
};

use super::canvas::{PROBLEM, load_texture};
use crate::label::{Fields, Label};
use crate::printer::MAX_PAGES;
use crate::render::render;
use crate::{gallery, store};

/// What to do once the changes to the label are saved or given up.
#[derive(Clone)]
pub enum Next {
    Show(Box<Label>, Option<String>),
    Close,
}

pub enum Dialog {
    Message(String),
    /// The system asks for a file in a window of its own.
    File,
    Unsaved(Next),
    SaveAs(SaveAs),
    Open(Open),
    Designs(Designs),
    Print(Print),
    Printer(ChoosePrinter),
}

/// What the user decided in a dialog.
pub enum Answer {
    Cancel,
    /// Save the label, then go on.
    Save(Option<String>, Option<Next>),
    /// Go on without saving.
    Discard(Next),
    /// Leave this label for another one.
    Leave(Next),
    Print(Label, usize),
    UsePrinter(Option<String>),
    SearchPrinters,
}

impl Dialog {
    pub fn show(&mut self, ctx: &Context) -> Option<Answer> {
        let mut answer = None;
        // Every kind has its own place on the screen, as their sizes differ.
        let id = Id::unique(("dialog", std::mem::discriminant(self)));
        let frame = Frame::popup(&ctx.global_style()).inner_margin(16);
        let modal = Modal::new(id).frame(frame).show(ctx, |ui| {
            answer = match self {
                Self::Message(text) => show_message(ui, text),
                Self::File => show_file(ui),
                Self::Unsaved(next) => show_unsaved(ui, next),
                Self::SaveAs(dialog) => dialog.show(ui),
                Self::Open(dialog) => dialog.show(ui),
                Self::Designs(dialog) => dialog.show(ui),
                Self::Print(dialog) => dialog.show(ui),
                Self::Printer(dialog) => dialog.show(ui),
            };
        });
        // Escape closes it. A click next to it does not, that happens too easily.
        let escaped = modal.should_close() && !modal.backdrop_response.clicked();
        answer.or(escaped.then_some(Answer::Cancel))
    }
}

/// A row of buttons at the end of a dialog. Returns the number of the one that
/// was clicked. The first is the default, for the Enter key.
fn buttons(ui: &mut Ui, titles: &[(&str, bool)]) -> Option<usize> {
    ui.add_space(12.0);
    let mut clicked = None;
    // From right to left.
    let row = vec2(ui.available_width(), 26.0);
    ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
        for (number, (title, enabled)) in titles.iter().enumerate() {
            let mut button = Button::new(*title).min_size(vec2(80.0, 26.0));
            if number == 0 {
                button = button.stroke(Stroke::new(1.0, ui.visuals().strong_text_color()));
            }
            if ui.add_enabled(*enabled, button).clicked() {
                clicked = Some(number);
            }
        }
    });
    let popup = Context::any_popup_open(ui.ctx());
    if !popup && titles[0].1 && ui.input(|input| input.key_pressed(Key::Enter)) {
        clicked = clicked.or(Some(0));
    }
    clicked
}

/// Move the choice in a list with the arrow keys. Returns whether that happened.
fn arrow_keys(ui: &Ui, selected: &mut usize, count: usize, columns: usize) -> bool {
    // With something in focus, the keys go to that.
    if ui.ctx().any_popup_open() || ui.memory(|memory| memory.focused().is_some()) {
        return false;
    }
    let before = *selected;
    ui.input(|input| {
        let last = count.saturating_sub(1);
        if input.key_pressed(Key::ArrowDown) && *selected + columns <= last {
            *selected += columns;
        }
        if input.key_pressed(Key::ArrowUp) && *selected >= columns {
            *selected -= columns;
        }
        if columns > 1 && input.key_pressed(Key::ArrowRight) {
            *selected = (*selected + 1).min(last);
        }
        if columns > 1 && input.key_pressed(Key::ArrowLeft) {
            *selected = selected.saturating_sub(1);
        }
    });
    *selected != before
}

fn title(ui: &mut Ui, text: &str, width: f32) -> Id {
    ui.set_width(width);
    let label = ui.label(RichText::new(text).strong().size(16.0)).id;
    ui.add_space(8.0);
    label
}

fn show_message(ui: &mut Ui, text: &str) -> Option<Answer> {
    title(ui, "OpenNiimbot", 380.0);
    ui.label(text);
    buttons(ui, &[("OK", true)]).map(|_| Answer::Cancel)
}

fn show_file(ui: &mut Ui) -> Option<Answer> {
    title(ui, "OpenNiimbot", 380.0);
    ui.label("Choose a file in the other window.");
    buttons(ui, &[("Cancel", true)]).map(|_| Answer::Cancel)
}

fn show_unsaved(ui: &mut Ui, next: &Next) -> Option<Answer> {
    title(ui, "Unsaved changes", 380.0);
    ui.label("Save the changes to this label first?");
    buttons(ui, &[("Save", true), ("Discard", true), ("Cancel", true)]).map(|button| match button {
        0 => Answer::Save(None, Some(next.clone())),
        1 => Answer::Discard(next.clone()),
        _ => Answer::Cancel,
    })
}

// Templates

pub struct SaveAs {
    name: String,
    /// The name that the label has now, which can be used again.
    current: Option<String>,
    next: Option<Next>,
    opened: bool,
}

impl SaveAs {
    pub fn new(current: Option<String>, next: Option<Next>) -> Self {
        Self { name: current.clone().unwrap_or_default(), current, next, opened: false }
    }

    fn show(&mut self, ui: &mut Ui) -> Option<Answer> {
        title(ui, "Save template", 380.0);
        let label = ui.label("Name (the command line uses it too):");
        let edit = TextEdit::singleline(&mut self.name).desired_width(f32::INFINITY);
        let mut edit = edit.show(ui);
        if !std::mem::replace(&mut self.opened, true) {
            edit.response.request_focus();
            // Typing replaces the old name.
            let all = CCursorRange::two(CCursor::new(0), CCursor::new(self.name.chars().count()));
            edit.state.cursor.set_char_range(Some(all));
            edit.state.store(ui.ctx(), edit.response.id);
        }
        (*edit.response).clone().labelled_by(label.id);
        let name = self.name.trim().to_owned();
        let taken = Some(&name) != self.current.as_ref() && store::list_templates().contains(&name);
        let note = if taken { "There already is a template with this name." } else { "" };
        ui.colored_label(PROBLEM, note);
        let action = if taken { "Replace" } else { "Save" };
        let clicked = buttons(ui, &[(action, !name.is_empty()), ("Cancel", true)])?;
        Some(match clicked {
            0 => Answer::Save(Some(name), self.next.take()),
            _ => Answer::Cancel,
        })
    }
}

pub struct Open {
    names: Vec<String>,
    selected: usize,
    delete: bool,
    problem: String,
}

impl Open {
    pub fn new(names: Vec<String>) -> Self {
        Self { names, selected: 0, delete: false, problem: String::new() }
    }

    fn show(&mut self, ui: &mut Ui) -> Option<Answer> {
        title(ui, "Open template", 380.0);
        let moved = arrow_keys(ui, &mut self.selected, self.names.len(), 1);
        self.delete &= !moved;
        let mut open = false;
        ScrollArea::vertical().max_height(300.0).min_scrolled_height(300.0).show(ui, |ui| {
            ui.with_layout(Layout::top_down_justified(Align::Min), |ui| {
                for (index, name) in self.names.iter().enumerate() {
                    let row = ui.selectable_label(self.selected == index, name);
                    if row.clicked() {
                        (self.selected, self.delete) = (index, false);
                    }
                    if moved && self.selected == index {
                        row.scroll_to_me(None);
                    }
                    open |= row.double_clicked();
                }
            });
        });
        let name = self.names.get(self.selected).cloned();
        ui.colored_label(PROBLEM, &self.problem);
        if let Some(name) = name.as_ref().filter(|_| self.delete) {
            ui.colored_label(PROBLEM, format!("Delete the template \"{name}\" for good?"));
        }
        let some = name.is_some();
        let delete = if self.delete { "Yes, delete" } else { "Delete" };
        let clicked = buttons(ui, &[("Open", some), ("Cancel", true), (delete, some)]);
        let clicked = clicked.or(open.then_some(0))?;
        if clicked == 1 {
            return Some(Answer::Cancel);
        }
        match (clicked, name?) {
            (0, name) => match store::load_template(&name) {
                Ok(label) => return Some(Answer::Leave(Next::Show(Box::new(label), Some(name)))),
                Err(error) => self.problem = error.to_string(),
            },
            (_, name) if self.delete => {
                self.delete = false;
                self.problem = store::delete_template(&name)
                    .map_or_else(|e| e.to_string(), |()| String::new());
                self.names = store::list_templates();
                self.selected = self.selected.min(self.names.len().saturating_sub(1));
            }
            _ => self.delete = true,
        }
        None
    }
}

#[derive(Default)]
pub struct Designs {
    category: Option<&'static str>,
    selected: &'static str,
    /// How many fit next to each other.
    columns: usize,
    pictures: HashMap<&'static str, TextureHandle>,
}

impl Designs {
    const TILE: egui::Vec2 = vec2(210.0, 160.0);

    fn show(&mut self, ui: &mut Ui) -> Option<Answer> {
        let screen = ui.ctx().viewport_rect().size();
        let title = title(ui, "New from design", (screen.x - 80.0).clamp(300.0, 920.0));
        let categories = gallery::categories();
        let name = |category: Option<&str>| category.map_or("All designs".into(), gallery::title);
        let before = self.category;
        let list = ComboBox::from_id_salt("category").selected_text(name(self.category));
        let list = list.show_ui(ui, |ui| {
            ui.selectable_value(&mut self.category, None, name(None));
            for category in &categories {
                ui.selectable_value(
                    &mut self.category,
                    Some(category.name),
                    name(Some(category.name)),
                );
            }
        });
        list.response.labelled_by(title);
        let shown = categories.iter().filter(|c| self.category.is_none_or(|name| name == c.name));
        let names: Vec<_> = shown.flat_map(|category| category.designs.iter().copied()).collect();
        if !names.contains(&self.selected) {
            self.selected = names[0];
        }
        let mut index = names.iter().position(|name| *name == self.selected).unwrap_or(0);
        let moved = arrow_keys(ui, &mut index, names.len(), self.columns.max(1));
        self.selected = names[index];
        ui.add_space(8.0);
        let mut open = false;
        let height = (screen.y - 240.0).clamp(120.0, 480.0);
        let mut area = ScrollArea::vertical().max_height(height).min_scrolled_height(height);
        if self.category != before {
            area = area.vertical_scroll_offset(0.0);
        }
        area.auto_shrink(false).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let top = ui.cursor().top();
                self.columns = 0;
                for name in names {
                    let tile = self.tile(ui, name);
                    if tile.rect.top() == top {
                        self.columns += 1;
                    }
                    if tile.clicked() {
                        self.selected = name;
                    }
                    if moved && self.selected == name {
                        tile.scroll_to_me(None);
                    }
                    open |= tile.double_clicked();
                }
            });
        });
        let clicked = buttons(ui, &[("Open", true), ("Cancel", true)]);
        Some(match clicked.or(open.then_some(0))? {
            0 => Answer::Leave(Next::Show(Box::new(gallery::load(self.selected)?), None)),
            _ => Answer::Cancel,
        })
    }

    fn tile(&mut self, ui: &mut Ui, name: &'static str) -> egui::Response {
        let title = gallery::title(name);
        let (rect, response) = ui.allocate_exact_size(Self::TILE, Sense::click());
        response.widget_info(|| {
            let selected = self.selected == name;
            egui::WidgetInfo::selected(egui::Role::ListBoxOption, true, selected, &title)
        });
        if !ui.is_rect_visible(rect) {
            return response;
        }
        // Drawn once they come into view, as there are many.
        let picture = self.pictures.entry(name).or_insert_with(|| {
            let label = gallery::load(name).expect("the name comes from the list").fill_samples();
            load_texture(ui.ctx(), name, &render(&label).expect("the designs are tested"))
        });
        let visuals = ui.style().interact_selectable(&response, self.selected == name);
        ui.painter().rect_filled(rect, 4.0, visuals.weak_bg_fill);
        ui.painter().rect_stroke(rect, 4.0, visuals.bg_stroke, StrokeKind::Inside);
        let room = vec2(rect.width() - 16.0, rect.height() - 38.0);
        let size = picture.resolution_vec2();
        let size = size * (room.x / size.x).min(room.y / size.y);
        let center = rect.center_top() + vec2(0.0, 8.0 + room.y / 2.0);
        egui::Image::new(&*picture).paint_at(ui, egui::Rect::from_center_size(center, size));
        ui.painter().text(
            rect.center_bottom() - vec2(0.0, 14.0),
            egui::Align2::CENTER_CENTER,
            title,
            egui::TextStyle::Body.resolve(ui.style()),
            visuals.text_color(),
        );
        response
    }
}

// Printing

/// Asks for field values and copies, then prints.
pub struct Print {
    label: Label,
    pub fields: Fields,
    pub copies: usize,
    pub printing: bool,
    /// Labels done and in total.
    pub progress: (usize, usize),
    pub message: String,
    opened: bool,
}

impl Print {
    pub fn new(label: Label) -> Self {
        Self {
            fields: label.field_names().into_iter().map(|name| (name, String::new())).collect(),
            label,
            copies: 1,
            printing: false,
            progress: (0, 0),
            message: String::new(),
            opened: false,
        }
    }

    fn show(&mut self, ui: &mut Ui) -> Option<Answer> {
        title(ui, "Print", 380.0);
        let opened = std::mem::replace(&mut self.opened, true);
        ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
            Grid::new("fields").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                for (index, (name, value)) in self.fields.iter_mut().enumerate() {
                    let label = ui.label(name).id;
                    let edit = TextEdit::singleline(value).hint_text("leave empty for blank");
                    let edit = ui.add(edit.desired_width(220.0)).labelled_by(label);
                    if index == 0 && !opened {
                        edit.request_focus();
                    }
                    ui.end_row();
                }
                let label = ui.label("Copies").id;
                let copies = DragValue::new(&mut self.copies).range(1..=MAX_PAGES).speed(0.1);
                let copies = ui.add(copies).labelled_by(label);
                if self.fields.is_empty() && !opened {
                    copies.request_focus();
                }
                ui.end_row();
            });
        });
        ui.add_space(4.0);
        ui.label(&self.message);
        if self.printing {
            let (done, total) = self.progress;
            ui.add(if done == 0 {
                // Busy, until the first label is out.
                ProgressBar::new(0.0).animate(true)
            } else {
                ProgressBar::new(done as f32 / total as f32).text(format!("{done} of {total}"))
            });
        }
        match buttons(ui, &[("Print", !self.printing), ("Close", true)])? {
            0 => match self.label.fill(&self.fields) {
                Ok(label) => {
                    (self.printing, self.progress) = (true, (0, 0));
                    self.message = "Printing...".into();
                    return Some(Answer::Print(label, self.copies));
                }
                Err(error) => self.message = error.to_string(),
            },
            _ => return Some(Answer::Cancel),
        }
        None
    }
}

/// Lets the user pick a printer on USB or in Bluetooth range.
pub struct ChoosePrinter {
    /// Nothing stands for the automatic choice.
    pub ports: Vec<Option<String>>,
    selected: usize,
    pub searching: bool,
    pub message: String,
}

impl ChoosePrinter {
    pub fn new(port: Option<String>) -> Self {
        let mut ports = vec![None];
        ports.extend(port.map(Some));
        let selected = ports.len() - 1;
        Self { ports, selected, searching: true, message: String::new() }
    }

    pub fn add(&mut self, port: String) {
        if !self.ports.contains(&Some(port.clone())) {
            self.ports.push(Some(port));
        }
    }

    fn show(&mut self, ui: &mut Ui) -> Option<Answer> {
        title(ui, "Choose printer", 420.0);
        let mut accept = false;
        let moved = arrow_keys(ui, &mut self.selected, self.ports.len(), 1);
        ScrollArea::vertical().max_height(200.0).min_scrolled_height(200.0).show(ui, |ui| {
            ui.with_layout(Layout::top_down_justified(Align::Min), |ui| {
                for (index, port) in self.ports.iter().enumerate() {
                    let text = match port {
                        None => "Automatic (USB, or else Bluetooth)".into(),
                        Some(port) => match port.strip_prefix("bt:") {
                            Some(name) => format!("{name} (Bluetooth)"),
                            None => port.clone(),
                        },
                    };
                    let row = ui.selectable_label(self.selected == index, text);
                    if row.clicked() {
                        self.selected = index;
                    }
                    if moved && self.selected == index {
                        row.scroll_to_me(None);
                    }
                    accept |= row.double_clicked();
                }
            });
        });
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.set_min_height(36.0);
            if self.searching {
                ui.spinner();
                ui.label("Searching...");
            } else if self.message.is_empty() {
                ui.label(
                    "Printer missing? Switch it on, and disconnect it from the Niimbot phone app.",
                );
            } else {
                ui.label(&self.message);
            }
        });
        let titles = [("OK", true), ("Cancel", true), ("Search again", !self.searching)];
        Some(match buttons(ui, &titles).or(accept.then_some(0))? {
            0 => Answer::UsePrinter(self.ports[self.selected].clone()),
            1 => Answer::Cancel,
            _ => {
                (self.searching, self.message) = (true, String::new());
                Answer::SearchPrinters
            }
        })
    }
}
