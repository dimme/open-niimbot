//! Helpers for the tests.
#![allow(dead_code)]

use open_niimbot::label::Label;
use open_niimbot::render::Bitmap;

pub fn label(data: serde_json::Value) -> Label {
    Label::from_value(data).unwrap()
}

/// Read every QR code and barcode in a picture.
pub fn scan(image: &Bitmap) -> Vec<String> {
    // Scanners need white space around a code, as on a real label.
    const SPACE: usize = 40;
    let width = image.width as usize + 2 * SPACE;
    let height = image.height as usize + 2 * SPACE;
    let mut page = vec![255; width * height];
    for (y, row) in image.to_grey().chunks(image.width as usize).enumerate() {
        let start = (y + SPACE) * width + SPACE;
        page[start..start + row.len()].copy_from_slice(row);
    }
    let mut hints = rxing::DecodeHints { TryHarder: Some(true), ..Default::default() };
    let found = rxing::helpers::detect_multiple_in_luma_with_hints(
        page,
        width as u32,
        height as u32,
        &mut hints,
    );
    let mut texts: Vec<_> =
        found.unwrap_or_default().iter().map(|result| result.getText().to_owned()).collect();
    texts.sort();
    texts.dedup();
    texts
}

/// The smallest box around all ink, as left, top, right and bottom.
pub fn ink_box(image: &Bitmap) -> Option<(u32, u32, u32, u32)> {
    let dots = (0..image.height).flat_map(|y| (0..image.width).map(move |x| (x, y)));
    dots.filter(|(x, y)| image.get(*x, *y)).fold(None, |found, (x, y)| {
        let (left, top, right, bottom) = found.unwrap_or((x, y, x, y));
        Some((left.min(x), top.min(y), right.max(x + 1), bottom.max(y + 1)))
    })
}
