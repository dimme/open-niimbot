//! The label model: what is on a label, independent of how it is drawn.
//!
//! Labels are stored as JSON. Positions and sizes are in millimetres. Text, QR
//! and barcode contents may contain `{field}` placeholders that are filled in
//! when printing. Write `{{` and `}}` for literal braces.

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use indexmap::IndexMap;
use serde_json::{Map, Value, json};

use crate::{Error, Result};

const FORMAT_VERSION: i64 = 1;
pub const MAX_WIDTH: f64 = 60.0;
pub const MAX_HEIGHT: f64 = 300.0;
const MAX_ELEMENTS: usize = 200;

/// Values for the placeholders of a label, by name.
pub type Fields = IndexMap<String, String>;

/// Defines an enum whose variants have a name in the JSON format.
macro_rules! choices {
    ($name:ident { $first:ident = $first_text:literal $(, $variant:ident = $text:literal)* $(,)? }) => {
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
        pub enum $name {
            #[default]
            $first,
            $($variant),*
        }

        impl $name {
            pub const ALL: &'static [Self] = &[Self::$first $(, Self::$variant)*];

            pub fn as_str(self) -> &'static str {
                match self {
                    Self::$first => $first_text,
                    $(Self::$variant => $text),*
                }
            }

            pub fn parse(text: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|choice| choice.as_str() == text)
            }
        }
    };
}

choices!(Align { Left = "left", Center = "center", Right = "right" });
choices!(Valign { Top = "top", Middle = "middle", Bottom = "bottom" });
choices!(ErrorCorrection { Medium = "M", Low = "L", Quartile = "Q", High = "H" });
choices!(BarcodeFormat {
    Code128 = "code128",
    Code39 = "code39",
    Ean13 = "ean13",
    Ean8 = "ean8",
    UpcA = "upca",
    Itf = "itf",
});
choices!(Shading { Threshold = "threshold", Dither = "dither" });
choices!(Fit { Contain = "contain", Stretch = "stretch" });
choices!(LabelType { Gaps = "gaps", BlackMark = "black_mark", Transparent = "transparent" });

#[derive(Clone, Debug, PartialEq)]
pub struct Text {
    pub text: String,
    pub font: String,
    /// In points.
    pub size: f64,
    pub bold: bool,
    pub italic: bool,
    pub align: Align,
    pub valign: Valign,
    /// Reduce the size until the text fits its box.
    pub shrink: bool,
    /// White text on a black box.
    pub inverted: bool,
}

impl Default for Text {
    fn default() -> Self {
        Self {
            text: "Text".into(),
            font: "sans".into(),
            size: 12.0,
            bold: false,
            italic: false,
            align: Align::Left,
            valign: Valign::Top,
            shrink: true,
            inverted: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Qr {
    pub data: String,
    pub error_correction: ErrorCorrection,
}

impl Default for Qr {
    fn default() -> Self {
        Self { data: "https://example.com".into(), error_correction: ErrorCorrection::Medium }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Barcode {
    pub data: String,
    pub format: BarcodeFormat,
    pub show_text: bool,
}

impl Default for Barcode {
    fn default() -> Self {
        Self { data: "123456".into(), format: BarcodeFormat::Code128, show_text: true }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    /// A data URI. Paths and links are refused on purpose: label files may come
    /// from someone else, and must not be able to read files or reach the network.
    pub src: String,
    pub mode: Shading,
    pub threshold: i64,
    pub fit: Fit,
}

impl Default for Picture {
    fn default() -> Self {
        Self { src: String::new(), mode: Shading::Threshold, threshold: 128, fit: Fit::Contain }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rect {
    pub thickness: f64,
    pub filled: bool,
    /// Of the corners.
    pub radius: f64,
}

impl Default for Rect {
    fn default() -> Self {
        Self { thickness: 0.3, filled: false, radius: 0.0 }
    }
}

/// A straight line along the longer side of its box.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub thickness: f64,
}

impl Default for Line {
    fn default() -> Self {
        Self { thickness: 0.3 }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Text(Text),
    Qr(Qr),
    Barcode(Barcode),
    Picture(Picture),
    Rect(Rect),
    Line(Line),
}

impl Kind {
    pub const NAMES: [&'static str; 6] = ["text", "qr", "barcode", "image", "rect", "line"];

    pub fn new(name: &str) -> Option<Self> {
        Some(match name {
            "text" => Self::Text(Text::default()),
            "qr" => Self::Qr(Qr::default()),
            "barcode" => Self::Barcode(Barcode::default()),
            "image" => Self::Picture(Picture::default()),
            "rect" => Self::Rect(Rect::default()),
            "line" => Self::Line(Line::default()),
            _ => return None,
        })
    }

    pub fn name(&self) -> &'static str {
        Self::NAMES[match self {
            Self::Text(_) => 0,
            Self::Qr(_) => 1,
            Self::Barcode(_) => 2,
            Self::Picture(_) => 3,
            Self::Rect(_) => 4,
            Self::Line(_) => 5,
        }]
    }

    /// The part that may hold placeholders.
    fn content(&self) -> Option<&String> {
        match self {
            Self::Text(text) => Some(&text.text),
            Self::Qr(qr) => Some(&qr.data),
            Self::Barcode(barcode) => Some(&barcode.data),
            _ => None,
        }
    }

    fn content_mut(&mut self) -> Option<&mut String> {
        match self {
            Self::Text(text) => Some(&mut text.text),
            Self::Qr(qr) => Some(&mut qr.data),
            Self::Barcode(barcode) => Some(&mut barcode.data),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Element {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    /// 0, 90, 180 or 270 degrees, clockwise.
    pub rotation: i64,
    pub kind: Kind,
}

impl Element {
    pub fn new(x: f64, y: f64, w: f64, h: f64, kind: Kind) -> Self {
        Self { x, y, w, h, rotation: 0, kind }
    }

    pub fn validate(&self) -> Result<()> {
        let name = self.kind.name();
        if ![0, 90, 180, 270].contains(&self.rotation) {
            return Err(Error::label(format!(
                "{name}: 'rotation' must be one of 0, 90, 180, 270."
            )));
        }
        if self.w <= 0.0 || self.h <= 0.0 {
            return Err(Error::label(format!("{name}: width and height must be positive.")));
        }
        if [self.x.abs(), self.y.abs(), self.w, self.h].iter().any(|v| *v > 2.0 * MAX_HEIGHT) {
            return Err(Error::label(format!("{name}: position or size is out of range.")));
        }
        match &self.kind {
            Kind::Text(text) if !(3.0..=400.0).contains(&text.size) => {
                Err(Error::label("text: 'size' must be between 3 and 400 points."))
            }
            Kind::Picture(picture) if !picture.src.is_empty() => {
                decode_data_uri(&picture.src).map(drop)
            }
            _ => Ok(()),
        }
    }

    fn to_value(&self) -> Value {
        let mut value = json!({
            "type": self.kind.name(),
            "x": self.x, "y": self.y, "w": self.w, "h": self.h, "rotation": self.rotation,
        });
        let own = match &self.kind {
            Kind::Text(t) => json!({
                "text": t.text, "font": t.font, "size": t.size, "bold": t.bold,
                "italic": t.italic, "align": t.align.as_str(), "valign": t.valign.as_str(),
                "shrink": t.shrink, "inverted": t.inverted,
            }),
            Kind::Qr(q) => json!({
                "data": q.data, "error_correction": q.error_correction.as_str(),
            }),
            Kind::Barcode(b) => json!({
                "data": b.data, "format": b.format.as_str(), "show_text": b.show_text,
            }),
            Kind::Picture(p) => json!({
                "src": p.src, "mode": p.mode.as_str(), "threshold": p.threshold,
                "fit": p.fit.as_str(),
            }),
            Kind::Rect(r) => json!({
                "thickness": r.thickness, "filled": r.filled, "radius": r.radius,
            }),
            Kind::Line(l) => json!({ "thickness": l.thickness }),
        };
        if let (Value::Object(value), Value::Object(own)) = (&mut value, own) {
            value.extend(own);
        }
        value
    }

    fn from_value(value: Value) -> Result<Self> {
        let Value::Object(mut data) = value else {
            return Err(Error::label("Every element must be a JSON object."));
        };
        let name = data.shift_remove("type").unwrap_or_default();
        let Some(mut kind) = name.as_str().and_then(Kind::new) else {
            return Err(Error::label(format!(
                "Unknown element type {name}. Use {}.",
                Kind::NAMES.join(", ")
            )));
        };
        let mut data = Settings { owner: kind.name(), data };
        let (mut x, mut y, mut w, mut h, mut rotation) = (0.0, 0.0, 10.0, 10.0, 0);
        data.number("x", &mut x)?;
        data.number("y", &mut y)?;
        data.number("w", &mut w)?;
        data.number("h", &mut h)?;
        data.integer("rotation", &mut rotation)?;
        match &mut kind {
            Kind::Text(t) => {
                data.string("text", &mut t.text)?;
                data.string("font", &mut t.font)?;
                data.number("size", &mut t.size)?;
                data.boolean("bold", &mut t.bold)?;
                data.boolean("italic", &mut t.italic)?;
                data.choice("align", &mut t.align, Align::ALL, Align::as_str)?;
                data.choice("valign", &mut t.valign, Valign::ALL, Valign::as_str)?;
                data.boolean("shrink", &mut t.shrink)?;
                data.boolean("inverted", &mut t.inverted)?;
            }
            Kind::Qr(q) => {
                data.string("data", &mut q.data)?;
                let level = &mut q.error_correction;
                let all = ErrorCorrection::ALL;
                data.choice("error_correction", level, all, ErrorCorrection::as_str)?;
            }
            Kind::Barcode(b) => {
                data.string("data", &mut b.data)?;
                data.choice("format", &mut b.format, BarcodeFormat::ALL, BarcodeFormat::as_str)?;
                data.boolean("show_text", &mut b.show_text)?;
            }
            Kind::Picture(p) => {
                data.string("src", &mut p.src)?;
                data.choice("mode", &mut p.mode, Shading::ALL, Shading::as_str)?;
                data.integer("threshold", &mut p.threshold)?;
                data.choice("fit", &mut p.fit, Fit::ALL, Fit::as_str)?;
            }
            Kind::Rect(r) => {
                data.number("thickness", &mut r.thickness)?;
                data.boolean("filled", &mut r.filled)?;
                data.number("radius", &mut r.radius)?;
            }
            Kind::Line(l) => data.number("thickness", &mut l.thickness)?,
        }
        data.finish()?;
        Ok(Self { x, y, w, h, rotation, kind })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Label {
    pub width: f64,
    pub height: f64,
    pub density: i64,
    pub label_type: LabelType,
    pub elements: Vec<Element>,
    /// Example values, used for previews while designing. They are never printed.
    pub samples: Fields,
}

impl Default for Label {
    fn default() -> Self {
        Self::new(50.0, 30.0)
    }
}

impl Label {
    pub fn new(width: f64, height: f64) -> Self {
        Self {
            width,
            height,
            density: 3,
            label_type: LabelType::Gaps,
            elements: Vec::new(),
            samples: Fields::new(),
        }
    }

    pub fn validate(&self) -> Result<()> {
        if !(5.0..=MAX_WIDTH).contains(&self.width) || !(5.0..=MAX_HEIGHT).contains(&self.height) {
            return Err(Error::label(format!(
                "The label must be 5 to {MAX_WIDTH} mm wide and 5 to {MAX_HEIGHT} mm high."
            )));
        }
        if !(1..=5).contains(&self.density) {
            return Err(Error::label("Density must be between 1 and 5."));
        }
        if self.elements.len() > MAX_ELEMENTS {
            return Err(Error::label(format!("A label can hold at most {MAX_ELEMENTS} elements.")));
        }
        self.elements.iter().try_for_each(Element::validate)
    }

    // Placeholders

    /// Names of the placeholders in use, in order of appearance.
    pub fn field_names(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for content in self.elements.iter().filter_map(|element| element.kind.content()) {
            for part in parts(content) {
                if let Part::Field(name) = part
                    && !names.iter().any(|known| known == name)
                {
                    names.push(name.into());
                }
            }
        }
        names
    }

    /// Return a copy with every placeholder replaced.
    ///
    /// A placeholder without a value is an error, so an incomplete label can
    /// never be printed by accident. Pass an empty string to leave it blank.
    pub fn fill(&self, values: &Fields) -> Result<Self> {
        let names = self.field_names();
        let missing: Vec<_> = names.into_iter().filter(|name| !values.contains_key(name)).collect();
        if !missing.is_empty() {
            return Err(Error::label(format!("Missing a value for: {}.", missing.join(", "))));
        }
        let mut filled = self.clone();
        for content in filled.elements.iter_mut().filter_map(|e| e.kind.content_mut()) {
            *content = parts(content)
                .map(|part| match part {
                    Part::Literal(text) => text,
                    Part::Field(name) => values[name].as_str(),
                })
                .collect();
        }
        Ok(filled)
    }

    /// Fill in example values, falling back to the field name itself.
    pub fn fill_samples(&self) -> Self {
        let values = self.field_names().into_iter().map(|name| {
            let sample = self.samples.get(&name).filter(|sample| !sample.is_empty());
            let value = sample.unwrap_or(&name).clone();
            (name, value)
        });
        self.fill(&values.collect()).expect("every field has a value")
    }

    // JSON

    pub fn to_json(&self) -> String {
        let value = json!({
            "version": FORMAT_VERSION,
            "width": self.width,
            "height": self.height,
            "density": self.density,
            "label_type": self.label_type.as_str(),
            "samples": self.samples.iter().map(|(k, v)| (k.clone(), json!(v))).collect::<Map<_, _>>(),
            "elements": self.elements.iter().map(Element::to_value).collect::<Vec<_>>(),
        });
        serde_json::to_string_pretty(&value).expect("labels are plain data") + "\n"
    }

    pub fn from_json(text: &str) -> Result<Self> {
        let value = serde_json::from_str(text)
            .map_err(|error| Error::label(format!("The label is not valid JSON: {error}")))?;
        Self::from_value(value)
    }

    pub fn from_value(value: Value) -> Result<Self> {
        let Value::Object(mut data) = value else {
            return Err(Error::label("A label must be a JSON object."));
        };
        if data.shift_remove("version").is_some_and(|version| version != FORMAT_VERSION) {
            return Err(Error::label("This label was made with a newer version of OpenNiimbot."));
        }
        let elements = data.shift_remove("elements").unwrap_or_else(|| json!([]));
        let samples = data.shift_remove("samples").unwrap_or_else(|| json!({}));
        let (Value::Array(elements), Value::Object(samples)) = (elements, samples) else {
            return Err(Error::label("'elements' must be a list and 'samples' an object."));
        };
        let mut label = Self::default();
        let mut data = Settings { owner: "label", data };
        data.number("width", &mut label.width)?;
        data.number("height", &mut label.height)?;
        data.integer("density", &mut label.density)?;
        data.choice("label_type", &mut label.label_type, LabelType::ALL, LabelType::as_str)?;
        data.finish()?;
        label.elements = elements.into_iter().map(Element::from_value).collect::<Result<_>>()?;
        label.samples = samples.into_iter().map(|(name, value)| (name, plain(&value))).collect();
        label.validate()?;
        Ok(label)
    }
}

/// The value as text, without the quotes around strings.
fn plain(value: &Value) -> String {
    value.as_str().map_or_else(|| value.to_string(), str::to_owned)
}

/// Settings from JSON, checked against the type each one should have.
struct Settings {
    owner: &'static str,
    data: Map<String, Value>,
}

impl Settings {
    fn invalid(&self, name: &str) -> Error {
        Error::label(format!("{}: '{name}' has an invalid value.", self.owner))
    }

    /// Set the target if the setting is there and `convert` accepts it.
    fn take<T>(
        &mut self,
        name: &str,
        target: &mut T,
        convert: impl Fn(&Value) -> Option<T>,
    ) -> Result<()> {
        if let Some(value) = self.data.shift_remove(name) {
            *target = convert(&value).ok_or_else(|| self.invalid(name))?;
        }
        Ok(())
    }

    fn number(&mut self, name: &str, target: &mut f64) -> Result<()> {
        self.take(name, target, |value| value.as_f64().filter(|number| number.abs() < 1e9))
    }

    fn integer(&mut self, name: &str, target: &mut i64) -> Result<()> {
        self.take(name, target, |value| {
            let number = value.as_f64().filter(|n| n.abs() < 1e9 && n.fract() == 0.0)?;
            Some(number as i64)
        })
    }

    fn boolean(&mut self, name: &str, target: &mut bool) -> Result<()> {
        self.take(name, target, Value::as_bool)
    }

    fn string(&mut self, name: &str, target: &mut String) -> Result<()> {
        // Numbers are fine too, people leave out the quotes around order numbers.
        // Very long ones have lost digits by now, which must not go unnoticed.
        let exact = |value: &Value| {
            value.is_i64() || value.is_u64() || value.as_f64().is_some_and(|n| n.abs() < 1e9)
        };
        self.take(name, target, |value| (value.is_string() || exact(value)).then(|| plain(value)))
    }

    fn choice<T: Copy>(
        &mut self,
        name: &str,
        target: &mut T,
        all: &[T],
        text: impl Fn(T) -> &'static str,
    ) -> Result<()> {
        let Some(value) = self.data.shift_remove(name) else { return Ok(()) };
        let found = all.iter().find(|choice| value.as_str() == Some(text(**choice)));
        *target = *found.ok_or_else(|| {
            let options: Vec<_> = all.iter().map(|choice| text(*choice)).collect();
            let options = options.join(", ");
            Error::label(format!("{}: '{name}' must be one of {options}.", self.owner))
        })?;
        Ok(())
    }

    fn finish(self) -> Result<()> {
        if self.data.is_empty() {
            return Ok(());
        }
        let names: Vec<_> = self.data.keys().map(String::as_str).collect();
        Err(Error::label(format!("{}: unknown setting {}.", self.owner, names.join(", "))))
    }
}

enum Part<'a> {
    Literal(&'a str),
    Field(&'a str),
}

/// Split text at its placeholders.
fn parts(text: &str) -> impl Iterator<Item = Part<'_>> {
    let mut rest = text;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let (part, length) = if rest.starts_with("{{") || rest.starts_with("}}") {
            (Part::Literal(&rest[..1]), 2)
        } else if let Some(name) = field_at_start(rest) {
            (Part::Field(name), name.len() + 2)
        } else {
            // Up to the next brace, and at least one character.
            let first = rest.chars().next().map_or(0, char::len_utf8);
            let end = rest[first..].find(['{', '}']).map_or(rest.len(), |index| index + first);
            (Part::Literal(&rest[..end]), end)
        };
        rest = &rest[length..];
        Some(part)
    })
}

fn field_at_start(text: &str) -> Option<&str> {
    let name = text.strip_prefix('{')?.split_once('}')?.0;
    let valid = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c));
    valid.then_some(name)
}

pub fn decode_data_uri(src: &str) -> Result<Vec<u8>> {
    let data = src
        .strip_prefix("data:image/")
        .and_then(|rest| rest.split_once(";base64,"))
        .filter(|(kind, _)| {
            !kind.is_empty() && kind.chars().all(|c| c.is_alphanumeric() || "_.+-".contains(c))
        })
        .ok_or_else(|| Error::label("image: 'src' must be a data:image/...;base64 URI."))?;
    BASE64.decode(data.1).map_err(|_| Error::label("image: 'src' is not valid base64."))
}

pub fn encode_data_uri(data: &[u8], kind: &str) -> String {
    format!("data:image/{kind};base64,{}", BASE64.encode(data))
}
