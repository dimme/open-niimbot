//! Every ready-made design has to fit, and its codes have to scan.

mod common;

use std::collections::BTreeSet;

use common::scan;
use open_niimbot::gallery;
use open_niimbot::label::{Fields, Kind};
use open_niimbot::render::{MIN_POINTS, dots, render};
use open_niimbot::text::{BUILT_IN, Font};

fn names() -> Vec<&'static str> {
    gallery::categories().into_iter().flat_map(|category| category.designs).collect()
}

#[test]
fn names_are_unique() {
    let names = names();
    assert!(names.len() > 50);
    assert_eq!(names.iter().collect::<BTreeSet<_>>().len(), names.len());
}

#[test]
fn designs_are_sound() {
    let names = names();
    let parts = names.len().div_ceil(4);
    std::thread::scope(|scope| {
        for names in names.chunks(parts) {
            scope.spawn(|| names.iter().for_each(|name| check(name)));
        }
    });
}

fn check(name: &str) {
    let label = gallery::load(name).unwrap();
    let fields = label.field_names();
    let samples: BTreeSet<_> = label.samples.keys().collect();
    assert_eq!(samples, fields.iter().collect(), "{name}");
    let filled = label.fill_samples();
    let mut codes = Vec::new();
    for element in &filled.elements {
        // The print head leaves 1 mm blank on each side of a 50 mm label.
        assert!(element.x >= 1.0 && element.x + element.w <= label.width - 1.0, "{name}");
        assert!(element.y >= 0.0 && element.y + element.h <= label.height, "{name}");
        match &element.kind {
            Kind::Text(text) => {
                // One line at the smallest size has to fit.
                assert!(BUILT_IN.contains(&text.font.as_str()), "{name}");
                let font = Font::new(&text.font, MIN_POINTS, text.bold, text.italic);
                let turned = matches!(element.rotation, 90 | 270);
                let height = if turned { element.w } else { element.h };
                assert!(font.line_height() <= dots(height), "{name}: {}", text.text);
            }
            Kind::Qr(qr) => codes.push(qr.data.clone()),
            Kind::Barcode(barcode) => codes.push(barcode.data.clone()),
            _ => {}
        }
    }
    let found = scan(&render(&filled).unwrap());
    for code in codes {
        assert!(found.contains(&code), "{name}: {code} is not in {found:?}");
    }
    // Fields may be left blank.
    let blank: Fields = fields.into_iter().map(|field| (field, String::new())).collect();
    render(&label.fill(&blank).unwrap()).unwrap();
}
