//! Fonts, and text drawn in the crisp dots that a printer without grey needs.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use harfrust::{Buffer, Direction, ShapeOptions, ShaperFont};
use skrifa::instance::{Location, Size};
use skrifa::outline::{DrawSettings, HintingInstance, OutlinePen, Target};
use skrifa::{FontRef, GlyphId, MetadataProvider};
use unicode_bidi::BidiInfo;
use zeno::{Command, Format, Mask, Point};

use crate::render::{Bitmap, DPI};

/// The fonts that come with the program, so that labels look the same everywhere.
pub const BUILT_IN: [&str; 3] = ["sans", "serif", "monospace"];

macro_rules! font {
    ($name:literal) => {
        include_bytes!(concat!("../assets/fonts/", $name, ".ttf"))
    };
}

fn built_in(family: &str, bold: bool, italic: bool) -> Option<&'static [u8]> {
    Some(match (family, bold, italic) {
        ("sans", false, false) => font!("NotoSans-Regular"),
        ("sans", true, false) => font!("NotoSans-Bold"),
        ("sans", false, true) => font!("NotoSans-Italic"),
        ("sans", true, true) => font!("NotoSans-BoldItalic"),
        ("serif", false, false) => font!("NotoSerif-Regular"),
        ("serif", true, false) => font!("NotoSerif-Bold"),
        ("serif", false, true) => font!("NotoSerif-Italic"),
        ("serif", true, true) => font!("NotoSerif-BoldItalic"),
        ("monospace", false, _) => font!("NotoSansMono-Regular"),
        ("monospace", true, _) => font!("NotoSansMono-Bold"),
        _ => return None,
    })
}

fn system_fonts() -> &'static fontdb::Database {
    static FONTS: OnceLock<fontdb::Database> = OnceLock::new();
    FONTS.get_or_init(|| {
        let mut fonts = fontdb::Database::new();
        fonts.load_system_fonts();
        fonts
    })
}

/// The names of the fonts installed on this computer.
pub fn system_families() -> Vec<String> {
    let mut names: Vec<String> =
        system_fonts().faces().filter_map(|face| Some(face.families.first()?.0.clone())).collect();
    names.sort_by_key(|name| name.to_lowercase());
    names.dedup();
    names
}

/// A font file, set to the wanted weight.
struct Face {
    data: Cow<'static, [u8]>,
    index: u32,
    location: Location,
    shaping: harfrust::Font,
    /// Slant the letters, as the family has no italic font.
    slant: bool,
}

impl Face {
    fn new(data: Cow<'static, [u8]>, index: u32, bold: bool, slant: bool) -> Option<Self> {
        // Variable fonts hold every weight in one file, so pick the right one.
        let weight = [("wght", if bold { 700.0 } else { 400.0 })];
        let location = FontRef::from_index(&data, index).ok()?.axes().location(weight);
        // Some fonts only hold pictures, such as those for emoji.
        FontRef::from_index(&data, index).ok()?.outline_glyphs().format()?;
        let shaping = match &data {
            Cow::Borrowed(data) => harfrust::Font::new(*data, index),
            Cow::Owned(data) => harfrust::Font::new(data.clone(), index),
        }?;
        let shaping = shaping.instance_builder().variations(weight).build();
        Some(Self { data, index, location, shaping, slant })
    }

    fn font(&self) -> FontRef<'_> {
        FontRef::from_index(&self.data, self.index).expect("checked when it was loaded")
    }

    fn load(family: &str, bold: bool, italic: bool) -> Option<Self> {
        if let Some(data) = built_in(family, bold, italic) {
            let slant = italic && family == "monospace";
            return Self::new(Cow::Borrowed(data), 0, bold, slant);
        }
        let weight = if bold { 700 } else { 400 };
        let of_family = |face: &&fontdb::FaceInfo| {
            face.families.iter().any(|(name, _)| name.eq_ignore_ascii_case(family))
        };
        // Such as "Lato Light", which is one weight of the family "Lato".
        let named = |face: &&fontdb::FaceInfo| {
            let name = simplified(&face.post_script_name);
            name.strip_suffix("regular").unwrap_or(&name) == simplified(family)
        };
        let best = system_fonts()
            .faces()
            .filter(of_family)
            .min_by_key(|face| {
                let upright = face.style == fontdb::Style::Normal;
                let normal = fontdb::Stretch::Normal.to_number();
                let stretch = face.stretch.to_number().abs_diff(normal);
                (upright == italic, stretch, face.weight.0.abs_diff(weight))
            })
            .or_else(|| system_fonts().faces().find(named));
        let Some(best) = best else {
            return match common_name(family) {
                Some(family) => Self::load(family, bold, italic),
                None => None,
            };
        };
        let slant = italic && best.style == fontdb::Style::Normal;
        let (data, index) =
            system_fonts().with_face_data(best.id, |data, index| (data.to_vec(), index))?;
        Self::new(Cow::Owned(data), index, bold, slant)
    }
}

fn simplified(name: &str) -> String {
    name.to_lowercase().replace([' ', '-'], "")
}

/// The built-in font to use for a well-known one that is not installed.
fn common_name(family: &str) -> Option<&'static str> {
    Some(match family.to_lowercase().as_str() {
        "mono" | "courier" | "courier new" | "consolas" | "menlo" | "monaco" => "monospace",
        "times" | "times new roman" | "georgia" | "cambria" => "serif",
        _ => return None,
    })
}

fn face(family: &str, bold: bool, italic: bool) -> Arc<Face> {
    type Faces = Mutex<HashMap<(String, bool, bool), Arc<Face>>>;
    static FACES: OnceLock<Faces> = OnceLock::new();
    let mut faces = FACES.get_or_init(Faces::default).lock().unwrap_or_else(|e| e.into_inner());
    let key = (family.to_lowercase(), bold, italic);
    let face = faces.entry(key).or_insert_with_key(|(family, bold, italic)| {
        let face = Face::load(family, *bold, *italic);
        let face = face.or_else(|| Face::load("sans", *bold, *italic));
        Arc::new(face.expect("the built-in font is there"))
    });
    face.clone()
}

struct Glyph {
    id: GlyphId,
    x: i32,
    y: i32,
}

/// A font at one size.
pub struct Font {
    face: Arc<Face>,
    /// Dots per em.
    size: f32,
    pub ascent: i32,
    pub descent: i32,
}

impl Font {
    pub fn new(family: &str, points: f64, bold: bool, italic: bool) -> Self {
        let face = face(family, bold, italic);
        let size = (points * DPI / 72.0).round_ties_even().max(1.0) as f32;
        let metrics = face.font().metrics(Size::new(size), &face.location);
        let (ascent, descent) = (metrics.ascent.ceil() as i32, (-metrics.descent).ceil() as i32);
        Self { face, size, ascent, descent }
    }

    pub fn line_height(&self) -> i32 {
        self.ascent + self.descent
    }

    /// Choose and place the glyphs of one line. Returns them with its width.
    fn shape(&self, line: &str) -> (Vec<Glyph>, i32) {
        let scale = self.size / self.face.shaping.units_per_em() as f32;
        // Whole dots, so that equal letters look equal.
        let dots = |units: i32| (units as f32 * scale).round() as i32;
        let font = ShaperFont::new(&self.face.shaping);
        let (mut glyphs, mut x) = (Vec::new(), 0);
        let bidi = BidiInfo::new(line, None);
        for paragraph in &bidi.paragraphs {
            // Runs of one direction, from left to right as they are seen.
            let (levels, runs) = bidi.visual_runs(paragraph, paragraph.range.clone());
            for run in runs {
                let mut buffer = Buffer::new();
                buffer.push_str(&line[run.clone()]);
                buffer.guess_segment_properties();
                buffer.set_direction(if levels[run.start].is_rtl() {
                    Direction::RightToLeft
                } else {
                    Direction::LeftToRight
                });
                if harfrust::shape(&font, &mut buffer, ShapeOptions::new()).is_err() {
                    continue;
                }
                for (info, position) in buffer.glyph_infos().iter().zip(buffer.glyph_positions()) {
                    let (dx, dy) = (dots(position.x_offset), dots(position.y_offset));
                    glyphs.push(Glyph { id: GlyphId::new(info.glyph_id), x: x + dx, y: -dy });
                    x += dots(position.x_advance);
                }
            }
        }
        (glyphs, x)
    }

    pub fn width(&self, line: &str) -> i32 {
        self.shape(line).1
    }

    /// Draw one line, with the top of its box at `y`.
    pub fn draw(&self, target: &mut Bitmap, x: i32, y: i32, line: &str) {
        let font = self.face.font();
        let outlines = font.outline_glyphs();
        let size = Size::new(self.size);
        let hinting = HintingInstance::new(&outlines, size, &self.face.location, Target::Mono).ok();
        for glyph in self.shape(line).0 {
            let Some(outline) = outlines.get(glyph.id) else { continue };
            let settings = match &hinting {
                Some(hinting) => DrawSettings::hinted(hinting, false),
                None => DrawSettings::unhinted(size, &self.face.location),
            };
            let mut path =
                Path { commands: Vec::new(), slant: if self.face.slant { 0.21 } else { 0.0 } };
            if outline.draw(settings, &mut path).is_err() || path.commands.is_empty() {
                continue;
            }
            let (mask, place) = Mask::new(path.commands.as_slice()).format(Format::Alpha).render();
            let (left, top) = (x + glyph.x + place.left, y + self.ascent + glyph.y + place.top);
            for (index, coverage) in mask.iter().enumerate() {
                if *coverage >= 128 {
                    let (column, row) = (index as u32 % place.width, index as u32 / place.width);
                    target.set(left + column as i32, top + row as i32);
                }
            }
        }
    }
}

/// Collects an outline, turned upside down since y points up in fonts.
struct Path {
    commands: Vec<Command>,
    slant: f32,
}

impl Path {
    fn point(&self, x: f32, y: f32) -> Point {
        Point::new(x + self.slant * y, -y)
    }
}

impl OutlinePen for Path {
    fn move_to(&mut self, x: f32, y: f32) {
        self.commands.push(Command::MoveTo(self.point(x, y)));
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.commands.push(Command::LineTo(self.point(x, y)));
    }

    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.commands.push(Command::QuadTo(self.point(cx, cy), self.point(x, y)));
    }

    fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        self.commands.push(Command::CurveTo(
            self.point(ax, ay),
            self.point(bx, by),
            self.point(x, y),
        ));
    }

    fn close(&mut self) {
        self.commands.push(Command::Close);
    }
}
