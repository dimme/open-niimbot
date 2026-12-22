//! The side panel that edits the selected element, or the label itself.

use std::ops::RangeInclusive;

use eframe::egui::{ComboBox, DragValue, Grid, Id, RichText, ScrollArea, TextEdit, Ui};

use super::document::Document;
use crate::label::{
    Align, BarcodeFormat, Element, ErrorCorrection, Fit, Kind, Label, LabelType, MAX_HEIGHT,
    MAX_WIDTH, Shading, Valign,
};
use crate::text::{BUILT_IN, system_families};

pub const TITLES: [(&str, &str); 6] = [
    ("text", "Text"),
    ("qr", "QR code"),
    ("barcode", "Barcode"),
    ("image", "Picture"),
    ("rect", "Box"),
    ("line", "Line"),
];

/// Settings of the panel itself.
#[derive(Default)]
pub struct Inspector {
    font_search: String,
    /// What is shown, and how often that has changed.
    shown: (Option<usize>, u64),
}

/// Things that the panel cannot do by itself.
pub enum Request {
    ChoosePicture,
}

impl Inspector {
    /// Returns a request, and notes changes in the document.
    pub fn show(&mut self, ui: &mut Ui, document: &mut Document) -> Option<Request> {
        let mut request = None;
        let selection = document.selection;
        // Typing in one element must not continue in another, nor its undo history.
        if self.shown.0 != selection {
            self.shown = (selection, self.shown.1 + 1);
        }
        ui.push_id(self.shown, |ui| {
            let changed = match document.selected() {
                Some(element) => self.element(ui, element, &mut request),
                None => label_settings(ui, &mut document.label),
            };
            if changed {
                document.touch();
            }
        });
        request
    }

    fn element(
        &mut self,
        ui: &mut Ui,
        element: &mut Element,
        request: &mut Option<Request>,
    ) -> bool {
        let title = TITLES.iter().find(|(name, _)| *name == element.kind.name());
        let title = heading(ui, title.map_or("", |(_, title)| title));
        let mut changed = false;
        if let Kind::Text(text) = &mut element.kind {
            let editor = TextEdit::multiline(&mut text.text).desired_rows(4);
            changed |= ui.add(editor.desired_width(f32::INFINITY)).labelled_by(title).changed();
        }
        Grid::new("settings").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
            match &mut element.kind {
                Kind::Text(text) => {
                    changed |= self.font(ui, &mut text.font);
                    changed |= number(ui, "Size", &mut text.size, 3.0..=400.0, " pt");
                    changed |= check(ui, &mut text.bold, "Bold");
                    changed |= check(ui, &mut text.italic, "Italic");
                    changed |= check(ui, &mut text.shrink, "Shrink to fit");
                    changed |= check(ui, &mut text.inverted, "White on black");
                    changed |=
                        choice(ui, "Align", &mut text.align, Align::ALL, |align| match align {
                            Align::Left => "Left",
                            Align::Center => "Center",
                            Align::Right => "Right",
                        });
                    changed |=
                        choice(
                            ui,
                            "Position",
                            &mut text.valign,
                            Valign::ALL,
                            |valign| match valign {
                                Valign::Top => "Top",
                                Valign::Middle => "Middle",
                                Valign::Bottom => "Bottom",
                            },
                        );
                }
                Kind::Qr(qr) => {
                    changed |= line(ui, "Content", &mut qr.data);
                    let levels = [
                        ErrorCorrection::Low,
                        ErrorCorrection::Medium,
                        ErrorCorrection::Quartile,
                        ErrorCorrection::High,
                    ];
                    let level = &mut qr.error_correction;
                    changed |= choice(ui, "Robustness", level, &levels, |level| match level {
                        ErrorCorrection::Low => "Low",
                        ErrorCorrection::Medium => "Medium",
                        ErrorCorrection::Quartile => "High",
                        ErrorCorrection::High => "Highest",
                    });
                }
                Kind::Barcode(barcode) => {
                    changed |= line(ui, "Content", &mut barcode.data);
                    let format = &mut barcode.format;
                    changed |=
                        choice(ui, "Type", format, BarcodeFormat::ALL, |format| match format {
                            BarcodeFormat::Code128 => "Code 128",
                            BarcodeFormat::Code39 => "Code 39",
                            BarcodeFormat::Ean13 => "EAN-13",
                            BarcodeFormat::Ean8 => "EAN-8",
                            BarcodeFormat::UpcA => "UPC-A",
                            BarcodeFormat::Itf => "ITF",
                        });
                    changed |= check(ui, &mut barcode.show_text, "Show the number");
                }
                Kind::Picture(picture) => {
                    ui.label("Picture");
                    if ui.button("Choose picture...").clicked() {
                        *request = Some(Request::ChoosePicture);
                    }
                    ui.end_row();
                    changed |=
                        choice(ui, "Shading", &mut picture.mode, Shading::ALL, |mode| match mode {
                            Shading::Threshold => "Black and white",
                            Shading::Dither => "Dots (photos)",
                        });
                    changed |= choice(ui, "Fit", &mut picture.fit, Fit::ALL, |fit| match fit {
                        Fit::Contain => "Keep proportions",
                        Fit::Stretch => "Fill the box",
                    });
                    if picture.mode == Shading::Threshold {
                        changed |= whole(ui, "Black level", &mut picture.threshold, 1..=255);
                    }
                }
                Kind::Rect(rect) => {
                    changed |= number(ui, "Thickness", &mut rect.thickness, 0.1..=20.0, " mm");
                    changed |= number(ui, "Round corners", &mut rect.radius, 0.0..=50.0, " mm");
                    changed |= check(ui, &mut rect.filled, "Filled");
                }
                Kind::Line(line) => {
                    changed |= number(ui, "Thickness", &mut line.thickness, 0.1..=20.0, " mm");
                }
            }
            let limit = 2.0 * MAX_HEIGHT;
            changed |= number(ui, "X", &mut element.x, -limit..=limit, " mm");
            changed |= number(ui, "Y", &mut element.y, -limit..=limit, " mm");
            changed |= number(ui, "Width", &mut element.w, 0.25..=limit, " mm");
            changed |= number(ui, "Height", &mut element.h, 0.25..=limit, " mm");
            changed |= choice(ui, "Rotation", &mut element.rotation, &[0, 90, 180, 270], |angle| {
                match angle {
                    0 => "None",
                    90 => "90° clockwise",
                    180 => "Upside down",
                    _ => "90° counterclockwise",
                }
            });
        });
        changed
    }

    fn font(&mut self, ui: &mut Ui, font: &mut String) -> bool {
        let before = font.clone();
        let label = ui.label("Font").id;
        let title = |name: &str| match name {
            "sans" => "Sans (default)".to_owned(),
            "serif" => "Serif".to_owned(),
            "monospace" => "Monospace".to_owned(),
            name => name.to_owned(),
        };
        let list = ComboBox::from_id_salt("font").width(170.0).truncate();
        let list = list
            .close_behavior(eframe::egui::PopupCloseBehavior::CloseOnClickOutside)
            .selected_text(title(font));
        let response = list.show_ui(ui, |ui| {
            for name in BUILT_IN {
                ui.selectable_value(font, name.to_owned(), title(name));
            }
            ui.separator();
            let search = TextEdit::singleline(&mut self.font_search).hint_text("Search fonts");
            ui.add(search);
            let wanted = self.font_search.to_lowercase();
            let names: Vec<_> = families(ui)
                .iter()
                .filter(|name| name.to_lowercase().contains(&wanted))
                .cloned()
                .collect();
            let height = ui.spacing().interact_size.y;
            ScrollArea::vertical().max_height(220.0).show_rows(
                ui,
                height,
                names.len(),
                |ui, rows| {
                    for name in &names[rows] {
                        ui.selectable_value(font, name.clone(), name);
                    }
                },
            );
            if *font != before {
                ui.close();
            }
        });
        response.response.labelled_by(label);
        ui.end_row();
        *font != before
    }
}

/// The fonts of this computer, looked up once.
fn families(ui: &Ui) -> std::sync::Arc<Vec<String>> {
    let id = Id::unique("system font families");
    if let Some(names) = ui.data(|data| data.get_temp(id)) {
        return names;
    }
    let names = std::sync::Arc::new(system_families());
    ui.data_mut(|data| data.insert_temp(id, names.clone()));
    names
}

fn label_settings(ui: &mut Ui, label: &mut Label) -> bool {
    let mut changed = false;
    heading(ui, "Label");
    Grid::new("settings").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
        changed |= number(ui, "Width", &mut label.width, 5.0..=MAX_WIDTH, " mm");
        changed |= number(ui, "Height", &mut label.height, 5.0..=MAX_HEIGHT, " mm");
        changed |=
            choice(ui, "Material", &mut label.label_type, LabelType::ALL, |kind| match kind {
                LabelType::Gaps => "Labels with gaps",
                LabelType::BlackMark => "Black marks",
                LabelType::Transparent => "Transparent labels",
            });
        changed |= whole(ui, "Darkness", &mut label.density, 1..=5);
    });
    ui.add_space(12.0);
    let names = label.field_names();
    if names.is_empty() {
        ui.label("Write {name} in a text or code to make a field that is filled in when printing.");
        return changed;
    }
    ui.label("Example values, for this preview only:");
    Grid::new("samples").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
        for name in names {
            let mut value = label.samples.get(&name).cloned().unwrap_or_default();
            if line(ui, &name, &mut value) {
                label.samples.insert(name, value);
                changed = true;
            }
        }
    });
    changed
}

// Rows. All return whether the value was changed.

fn heading(ui: &mut Ui, title: &str) -> Id {
    let label = ui.label(RichText::new(title).strong().size(16.0)).id;
    ui.add_space(4.0);
    label
}

/// Many people write a comma for the decimals, or repeat the unit.
fn parse(text: &str) -> Option<f64> {
    let text = text.trim().trim_end_matches(|c: char| c.is_alphabetic() || c.is_whitespace());
    let number: f64 = text.replace(',', ".").replace('\u{2212}', "-").parse().ok()?;
    number.is_finite().then_some(number)
}

fn number(
    ui: &mut Ui,
    title: &str,
    value: &mut f64,
    range: RangeInclusive<f64>,
    unit: &str,
) -> bool {
    let label = ui.label(title).id;
    let field = DragValue::new(value).range(range).speed(0.1).max_decimals(2).suffix(unit);
    // Looking at a value must not change it.
    let field = field.clamp_existing_to_range(false).custom_parser(parse);
    let response = ui.add(field).labelled_by(label);
    ui.end_row();
    response.changed()
}

fn whole(ui: &mut Ui, title: &str, value: &mut i64, range: RangeInclusive<i64>) -> bool {
    let label = ui.label(title).id;
    let field = DragValue::new(value).range(range).speed(0.1).clamp_existing_to_range(false);
    let response = ui.add(field).labelled_by(label);
    ui.end_row();
    response.changed()
}

fn check(ui: &mut Ui, value: &mut bool, title: &str) -> bool {
    ui.label("");
    let response = ui.checkbox(value, title);
    ui.end_row();
    response.changed()
}

fn line(ui: &mut Ui, title: &str, value: &mut String) -> bool {
    let label = ui.label(title).id;
    let response = ui.add(TextEdit::singleline(value).desired_width(170.0)).labelled_by(label);
    ui.end_row();
    response.changed()
}

fn choice<T: Copy + PartialEq>(
    ui: &mut Ui,
    title: &str,
    value: &mut T,
    options: &[T],
    text: impl Fn(T) -> &'static str,
) -> bool {
    let before = *value;
    let label = ui.label(title).id;
    let list = ComboBox::from_id_salt(title).width(170.0).selected_text(text(*value));
    let response = list.show_ui(ui, |ui| {
        for option in options {
            ui.selectable_value(value, *option, text(*option));
        }
    });
    response.response.labelled_by(label);
    ui.end_row();
    *value != before
}
