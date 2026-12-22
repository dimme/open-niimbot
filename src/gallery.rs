//! The ready-made designs that come with OpenNiimbot.
//!
//! They are ordinary label files in `assets/designs/CATEGORY/NAME.json`. To add
//! one, draw it in the app, export it, and put the file there.

use include_dir::{Dir, include_dir};

use crate::label::Label;
use crate::render::{Bitmap, dots, render, write_png};
use crate::text::Font;

static DESIGNS: Dir = include_dir!("$CARGO_MANIFEST_DIR/assets/designs");

pub struct Category {
    pub name: &'static str,
    pub designs: Vec<&'static str>,
}

pub fn categories() -> Vec<Category> {
    let mut categories: Vec<Category> = DESIGNS
        .dirs()
        .map(|folder| {
            let files = folder.files().filter_map(|file| file.path().file_stem()?.to_str());
            let mut designs: Vec<_> = files.collect();
            designs.sort_unstable();
            Category { name: folder.path().to_str().unwrap_or_default(), designs }
        })
        .collect();
    categories.sort_unstable_by_key(|category| category.name);
    categories
}

/// The name as shown to people: `key-tag` becomes "Key tag".
pub fn title(name: &str) -> String {
    let mut words = name.replace('-', " ");
    if let Some(first) = words.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    words
}

pub fn load(name: &str) -> Option<Label> {
    let file = DESIGNS
        .dirs()
        .flat_map(Dir::files)
        .find(|file| file.path().file_stem().is_some_and(|stem| stem == name))?;
    Some(Label::from_json(file.contents_utf8()?).expect("the designs are tested"))
}

/// Draw the designs, with their example values, on one sheet. Returns a PNG.
pub fn overview(names: &[&str]) -> Vec<u8> {
    const COLUMNS: usize = 6;
    const BACKGROUND: u8 = 215;
    let (gap, caption) = (dots(2.0) as usize, dots(5.0) as usize);
    let font = Font::new("sans", 9.0, false, false);
    let draw = |name: &&str| {
        let label = load(name).expect("the name comes from the list");
        render(&label.fill_samples()).expect("the designs are tested")
    };
    let images: Vec<Bitmap> = names.iter().map(draw).collect();
    let column = images.iter().map(|image| image.width as usize).max().unwrap_or(0) + gap;
    let tallest = |row: &[Bitmap]| row.iter().map(|image| image.height as usize).max().unwrap_or(0);
    let width = gap + column * COLUMNS.min(names.len());
    let height =
        gap + images.chunks(COLUMNS).map(|row| tallest(row) + caption + gap).sum::<usize>();
    let mut sheet = vec![BACKGROUND; width * height];
    let mut top = gap;
    for (row, names) in images.chunks(COLUMNS).zip(names.chunks(COLUMNS)) {
        for (position, (image, name)) in row.iter().zip(names).enumerate() {
            let left = gap + position * column;
            let mut title = Bitmap::new(column as u32, caption as u32);
            font.draw(&mut title, 0, 0, name);
            for (y, dots) in title.rows().enumerate() {
                for (x, _) in dots.iter().enumerate().filter(|(_, ink)| **ink) {
                    sheet[(top + y) * width + left + x] = 0;
                }
            }
            for (y, line) in image.to_grey().chunks(image.width as usize).enumerate() {
                let start = (top + caption + y) * width + left;
                sheet[start..start + line.len()].copy_from_slice(line);
            }
        }
        top += tallest(row) + caption + gap;
    }
    write_png(width as u32, height as u32, png::BitDepth::Eight, &sheet)
}
