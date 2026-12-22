//! Draws a label into the exact dots the printer will burn.
//!
//! Previews and prints both use this, so what you see is what comes out.

use std::io::Cursor;
use std::sync::{Arc, Mutex};

use image::{ImageDecoder, ImageReader, imageops};
use qrcodegen::{QrCode, QrCodeEcc};

use crate::label::{
    Align, Barcode, Element, ErrorCorrection, Fit, Kind, Label, Line, Picture, Qr, Rect, Shading,
    Text, Valign, decode_data_uri,
};
use crate::text::Font;
use crate::{Error, Result, barcode};

pub const DPI: f64 = 203.0;
/// 203 dpi is 7.99 dots per mm.
pub const DOTS_PER_MM: f64 = 8.0;
pub const MIN_POINTS: f64 = 4.0;
const MAX_IMAGE_PIXELS: u64 = 50_000_000;
/// Blank margin that scanners need beside a barcode.
const QUIET_MODULES: usize = 10;

pub fn dots(mm: f64) -> i32 {
    (mm * DOTS_PER_MM).round_ties_even() as i32
}

/// A picture of dots that are either ink or paper.
#[derive(Clone, Debug, PartialEq)]
pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    ink: Vec<bool>,
}

impl Bitmap {
    pub fn new(width: u32, height: u32) -> Self {
        Self { width, height, ink: vec![false; width as usize * height as usize] }
    }

    pub fn get(&self, x: u32, y: u32) -> bool {
        self.ink[(y * self.width + x) as usize]
    }

    /// Put ink on a dot. Dots outside the picture are left out.
    pub fn set(&mut self, x: i32, y: i32) {
        if (0..self.width as i32).contains(&x) && (0..self.height as i32).contains(&y) {
            self.ink[(y as u32 * self.width + x as u32) as usize] = true;
        }
    }

    pub fn fill(&mut self, left: i32, top: i32, width: i32, height: i32) {
        for y in top..top + height {
            for x in left..left + width {
                self.set(x, y);
            }
        }
    }

    pub fn rows(&self) -> impl Iterator<Item = &[bool]> {
        self.ink.chunks(self.width as usize)
    }

    /// The columns from `left` on, `width` in total.
    pub fn columns(&self, left: u32, width: u32) -> Self {
        let columns = left as usize..(left + width) as usize;
        let ink = self.rows().flat_map(|row| &row[columns.clone()]).copied().collect();
        Self { width, height: self.height, ink }
    }

    fn invert(&mut self) {
        self.ink.iter_mut().for_each(|dot| *dot = !*dot);
    }

    /// Turn clockwise by a multiple of 90 degrees.
    fn rotate(self, degrees: i64) -> Self {
        let (width, height) = (self.width, self.height);
        let mut turned = match degrees {
            90 | 270 => Self::new(height, width),
            180 => Self::new(width, height),
            _ => return self,
        };
        for y in 0..turned.height {
            for x in 0..turned.width {
                let ink = match degrees {
                    90 => self.get(y, height - 1 - x),
                    180 => self.get(width - 1 - x, height - 1 - y),
                    _ => self.get(width - 1 - y, x),
                };
                turned.ink[(y * turned.width + x) as usize] = ink;
            }
        }
        turned
    }

    /// Add the ink of another picture. Its paper is see-through.
    fn paste(&mut self, other: &Self, left: i32, top: i32) {
        for (y, row) in other.rows().enumerate() {
            for (x, _) in row.iter().enumerate().filter(|(_, ink)| **ink) {
                self.set(left + x as i32, top + y as i32);
            }
        }
    }

    pub fn to_grey(&self) -> Vec<u8> {
        self.ink.iter().map(|ink| if *ink { 0 } else { 255 }).collect()
    }

    pub fn to_png(&self) -> Vec<u8> {
        let mut rows = Vec::new();
        for row in self.rows() {
            rows.extend(row.chunks(8).map(|dots| {
                let bits = dots.iter().enumerate().map(|(i, ink)| u8::from(!ink) << (7 - i));
                bits.sum::<u8>()
            }));
        }
        write_png(self.width, self.height, png::BitDepth::One, &rows)
    }
}

/// Write a greyscale PNG that knows the resolution of the printer.
pub fn write_png(width: u32, height: u32, depth: png::BitDepth, data: &[u8]) -> Vec<u8> {
    let mut file = Vec::new();
    let mut encoder = png::Encoder::new(&mut file, width, height);
    encoder.set_color(png::ColorType::Grayscale);
    encoder.set_depth(depth);
    let per_metre = (DPI / 0.0254).round() as u32;
    let unit = png::Unit::Meter;
    encoder.set_pixel_dims(Some(png::PixelDimensions { xppu: per_metre, yppu: per_metre, unit }));
    let mut writer = encoder.write_header().expect("writing to memory works");
    writer.write_image_data(data).expect("the data has the right size");
    drop(writer);
    file
}

/// Render a label whose placeholders are already filled in.
pub fn render(label: &Label) -> Result<Bitmap> {
    let mut image = Bitmap::new(dots(label.width) as u32, dots(label.height) as u32);
    for element in &label.elements {
        if let Some(tile) = draw(element)? {
            image.paste(&tile, dots(element.x), dots(element.y));
        }
    }
    Ok(image)
}

fn draw(element: &Element) -> Result<Option<Bitmap>> {
    let (mut width, mut height) = (dots(element.w).max(1) as u32, dots(element.h).max(1) as u32);
    if matches!(element.rotation, 90 | 270) {
        (width, height) = (height, width);
    }
    let mut tile = Bitmap::new(width, height);
    let drawn = match &element.kind {
        Kind::Text(text) => draw_text(text, &mut tile),
        Kind::Qr(qr) => draw_qr(qr, &mut tile)?,
        Kind::Barcode(barcode) => draw_barcode(barcode, &mut tile)?,
        Kind::Picture(picture) => draw_picture(picture, &mut tile)?,
        Kind::Rect(rect) => draw_rect(rect, &mut tile),
        Kind::Line(line) => draw_line(line, &mut tile),
    };
    Ok(drawn.then(|| tile.rotate(element.rotation)))
}

// Text

fn wrap(text: &str, font: &Font, width: i32) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.replace("\r\n", "\n").split('\n') {
        let mut line = String::new();
        for mut word in paragraph.split(' ') {
            let candidate =
                if line.is_empty() { word.to_owned() } else { format!("{line} {word}") };
            if font.width(&candidate) <= width {
                line = candidate;
                continue;
            }
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            // A word that is wider than the box has to be broken up.
            while word.chars().count() > 1 && font.width(word) > width {
                let mut ends =
                    word.char_indices().map(|(index, _)| index).skip(1).collect::<Vec<_>>();
                while ends.len() > 1 && font.width(&word[..ends[ends.len() - 1]]) > width {
                    ends.pop();
                }
                let (start, rest) = word.split_at(ends[ends.len() - 1]);
                lines.push(start.to_owned());
                word = rest;
            }
            line = word.to_owned();
        }
        lines.push(line);
    }
    lines
}

fn draw_text(element: &Text, tile: &mut Bitmap) -> bool {
    if element.text.trim().is_empty() {
        return false;
    }
    // Keep letters away from the edge of a black box.
    let inset = if element.inverted { dots(1.0) } else { 0 };
    let (width, height) = ((tile.width as i32 - 2 * inset).max(1), tile.height as i32);
    let mut points = element.size;
    let (font, lines) = loop {
        let font = Font::new(&element.font, points, element.bold, element.italic);
        let lines = wrap(&element.text, &font, width);
        let fits = lines.len() as i32 * font.line_height() <= height
            && element.text.split_whitespace().all(|word| font.width(word) <= width);
        if fits || !element.shrink || points <= MIN_POINTS {
            break (font, lines);
        }
        points = (points - 0.5).max(MIN_POINTS);
    };
    let spare = height - lines.len() as i32 * font.line_height();
    let top = match element.valign {
        Valign::Top => 0,
        Valign::Middle => spare.div_euclid(2),
        Valign::Bottom => spare,
    };
    for (number, line) in lines.iter().enumerate() {
        let gap = width - font.width(line);
        let left = match element.align {
            Align::Left => 0,
            Align::Center => gap.div_euclid(2),
            Align::Right => gap,
        };
        font.draw(tile, inset + left, top + number as i32 * font.line_height(), line);
    }
    if element.inverted {
        tile.invert();
    }
    true
}

// Codes

fn draw_qr(element: &Qr, tile: &mut Bitmap) -> Result<bool> {
    if element.data.is_empty() {
        return Ok(false);
    }
    let level = match element.error_correction {
        ErrorCorrection::Low => QrCodeEcc::Low,
        ErrorCorrection::Medium => QrCodeEcc::Medium,
        ErrorCorrection::Quartile => QrCodeEcc::Quartile,
        ErrorCorrection::High => QrCodeEcc::High,
    };
    let code = QrCode::encode_text(&element.data, level)
        .map_err(|error| Error::label(format!("The QR code cannot hold this content: {error}")))?;
    let size = code.size();
    let (width, height) = (tile.width as i32, tile.height as i32);
    let scale = width.min(height) / size;
    if scale < 1 {
        return Err(Error::label(format!(
            "The QR code is too small for its content. Make it at least {} mm wide, or shorten \
             the content.",
            (f64::from(size) / DOTS_PER_MM).ceil()
        )));
    }
    let (left, top) = ((width - size * scale) / 2, (height - size * scale) / 2);
    for y in 0..size {
        for x in (0..size).filter(|x| code.get_module(*x, y)) {
            tile.fill(left + x * scale, top + y * scale, scale, scale);
        }
    }
    Ok(true)
}

fn draw_barcode(element: &Barcode, tile: &mut Bitmap) -> Result<bool> {
    if element.data.is_empty() {
        return Ok(false);
    }
    let code = barcode::encode(element.format, &element.data).map_err(|reason| {
        let format = element.format.as_str();
        Error::label(format!("Invalid {format} barcode {:?}: {reason}.", element.data))
    })?;
    let needed = code.modules.len() + 2 * QUIET_MODULES;
    let module = (tile.width as usize / needed) as i32;
    if module < 1 {
        return Err(Error::label(format!(
            "The barcode is too narrow for {:?}. Make it at least {} mm wide.",
            element.data,
            (needed as f64 / DOTS_PER_MM).ceil()
        )));
    }
    let (width, height) = (tile.width as i32, tile.height as i32);
    let mut bar_height = height;
    if element.show_text {
        let font = Font::new("sans", 7.0, false, false);
        if height > 2 * font.line_height() {
            bar_height = height - font.line_height();
            let left = (width - font.width(&code.caption)) / 2;
            font.draw(tile, left, bar_height, &code.caption);
        }
    }
    let start = (width - code.modules.len() as i32 * module) / 2;
    for (position, _) in code.modules.iter().enumerate().filter(|(_, bar)| **bar) {
        tile.fill(start + position as i32 * module, 0, module, bar_height);
    }
    Ok(true)
}

// Graphics

/// Whether the end of a JPEG file is missing. Reading it would give half a picture.
fn is_cut_off_jpeg(data: &[u8]) -> bool {
    if !data.starts_with(&[0xff, 0xd8, 0xff]) {
        return false;
    }
    // Skip the parts before the picture, as they may hold a small one of their own.
    let mut rest = &data[2..];
    while let [0xff, marker, high, low, ..] = *rest {
        if marker == 0xda {
            return !rest.windows(2).any(|pair| pair == [0xff, 0xd9]);
        }
        let size =
            if marker == 0xff { 1 } else { 2 + usize::from(u16::from_be_bytes([high, low])) };
        rest = rest.get(size..).unwrap_or_default();
    }
    false // Not as expected, so leave it to the real reader.
}

/// Read a picture as shades of grey on white paper.
fn load_picture(src: &str) -> Result<image::GrayImage> {
    let damaged = |error| Error::label(format!("The image could not be read: {error}"));
    let data = decode_data_uri(src)?;
    if is_cut_off_jpeg(&data) {
        return Err(Error::label("The image could not be read: the end of the file is missing"));
    }
    let reader = ImageReader::new(Cursor::new(data)).with_guessed_format();
    let mut decoder = reader
        .map_err(image::ImageError::from)
        .and_then(ImageReader::into_decoder)
        .map_err(damaged)?;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > MAX_IMAGE_PIXELS {
        return Err(Error::label("The image is too large."));
    }
    let orientation = decoder.orientation().map_err(damaged)?;
    let mut picture = image::DynamicImage::from_decoder(decoder).map_err(damaged)?;
    picture.apply_orientation(orientation);
    let picture = picture.into_rgba8();
    Ok(image::GrayImage::from_fn(picture.width(), picture.height(), |x, y| {
        let [red, green, blue, alpha] = picture.get_pixel(x, y).0.map(f32::from);
        let grey = 0.299 * red + 0.587 * green + 0.114 * blue;
        image::Luma([(255.0 - (255.0 - grey) * alpha / 255.0).round() as u8])
    }))
}

/// The app draws a label again for every change, and reading a photo is slow.
fn cached_picture(src: &str) -> Result<Arc<image::GrayImage>> {
    const SIZE: usize = 4;
    static PICTURES: Mutex<Vec<(String, Arc<image::GrayImage>)>> = Mutex::new(Vec::new());
    let pictures = || PICTURES.lock().unwrap_or_else(|error| error.into_inner());
    if let Some((_, picture)) = pictures().iter().find(|(known, _)| known == src) {
        return Ok(picture.clone());
    }
    let picture = Arc::new(load_picture(src)?);
    let mut pictures = pictures();
    pictures.truncate(SIZE - 1);
    pictures.insert(0, (src.to_owned(), picture.clone()));
    Ok(picture)
}

fn draw_picture(element: &Picture, tile: &mut Bitmap) -> Result<bool> {
    if element.src.is_empty() {
        return Ok(false);
    }
    let picture = cached_picture(&element.src)?;
    let (mut width, mut height) = (tile.width, tile.height);
    if element.fit == Fit::Contain {
        let (w, h) = (f64::from(picture.width()), f64::from(picture.height()));
        let factor = (f64::from(width) / w).min(f64::from(height) / h);
        let scale = |side: f64| ((side * factor).round_ties_even() as u32).max(1);
        (width, height) = (scale(w), scale(h));
    }
    let mut picture = if (width, height) == picture.dimensions() {
        picture.as_ref().clone()
    } else if picture.width() / 4 > width && picture.height() / 4 > height {
        // Much faster for photos, and the difference does not show in print.
        let smaller = imageops::thumbnail(picture.as_ref(), 4 * width, 4 * height);
        imageops::resize(&smaller, width, height, imageops::FilterType::Lanczos3)
    } else {
        imageops::resize(picture.as_ref(), width, height, imageops::FilterType::Lanczos3)
    };
    let threshold = match element.mode {
        Shading::Threshold => element.threshold,
        Shading::Dither => {
            // It needs a neighbour to pass the difference on to.
            if width > 1 {
                imageops::dither(&mut picture, &imageops::BiLevel);
            }
            128
        }
    };
    let left = (tile.width as i32 - width as i32) / 2;
    let top = (tile.height as i32 - height as i32) / 2;
    for (x, y, _) in
        picture.enumerate_pixels().filter(|(_, _, shade)| i64::from(shade.0[0]) < threshold)
    {
        tile.set(left + x as i32, top + y as i32);
    }
    Ok(true)
}

fn draw_rect(element: &Rect, tile: &mut Bitmap) -> bool {
    let (width, height) = (tile.width as i32, tile.height as i32);
    let radius = dots(element.radius).clamp(0, width.min(height) / 2);
    let thickness = dots(element.thickness).max(1);
    // Whether a dot lies in the box after taking `inset` off every side.
    let inside = |x: i32, y: i32, inset: i32| {
        let (right, bottom) = (width - 1 - inset, height - 1 - inset);
        if x < inset || y < inset || x > right || y > bottom {
            return false;
        }
        let radius = f64::from((radius - inset).max(0));
        // How far the middle of the dot is into the corner, along each side.
        let depth = |near: i32| (radius - f64::from(near) - 0.5).max(0.0);
        let (dx, dy) = (depth((x - inset).min(right - x)), depth((y - inset).min(bottom - y)));
        dx * dx + dy * dy <= radius * radius
    };
    for y in 0..height {
        for x in 0..width {
            if inside(x, y, 0) && (element.filled || !inside(x, y, thickness)) {
                tile.set(x, y);
            }
        }
    }
    true
}

fn draw_line(element: &Line, tile: &mut Bitmap) -> bool {
    let thickness = dots(element.thickness).max(1);
    let (width, height) = (tile.width as i32, tile.height as i32);
    if width >= height {
        tile.fill(0, 0, width, thickness.min(height));
    } else {
        tile.fill(0, 0, thickness.min(width), height);
    }
    true
}
