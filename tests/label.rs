//! The label format and how labels are drawn.

mod common;

use common::{ink_box, label, scan};
use open_niimbot::label::{Fields, Kind, Label, encode_data_uri};
use open_niimbot::render::{Bitmap, render};
use serde_json::{Value, json};

fn draw(element: Value) -> Bitmap {
    render(&label(json!({ "elements": [element] }))).unwrap()
}

fn picture(color: [u8; 4]) -> String {
    let image = image::RgbaImage::from_pixel(40, 20, image::Rgba(color));
    let mut file = std::io::Cursor::new(Vec::new());
    image.write_to(&mut file, image::ImageFormat::Png).unwrap();
    encode_data_uri(&file.into_inner(), "png")
}

fn fields(values: &[(&str, &str)]) -> Fields {
    values.iter().map(|(name, value)| (name.to_string(), value.to_string())).collect()
}

fn text_of(label: &Label) -> &str {
    match &label.elements[0].kind {
        Kind::Text(text) => &text.text,
        _ => panic!("not a text"),
    }
}

#[test]
fn json_round_trip() {
    let original = label(json!({
        "density": 4,
        "samples": { "a": "x" },
        "elements": [
            { "type": "text", "text": "{a}", "size": 9 }, { "type": "qr" }, { "type": "barcode" },
            { "type": "rect" }, { "type": "line" }, { "type": "image", "src": picture([0, 0, 0, 255]) },
        ],
    }));
    assert_eq!(Label::from_json(&original.to_json()).unwrap(), original);
}

#[test]
fn placeholders() {
    let template = label(json!({ "elements": [
        { "type": "text", "text": "{{literal}} {name} {order.id} {not a field} é{" },
        { "type": "qr", "data": "{name}" },
    ]}));
    assert_eq!(template.field_names(), ["name", "order.id"]);
    let filled = template.fill(&fields(&[("name", "{order.id}"), ("order.id", "7")])).unwrap();
    // Values are not expanded again.
    assert_eq!(text_of(&filled), "{literal} {order.id} 7 {not a field} é{");
    let error = template.fill(&fields(&[("name", "x")])).unwrap_err();
    assert_eq!(error.to_string(), "Missing a value for: order.id.");
}

#[test]
fn samples_are_never_used_for_printing() {
    let template = label(json!({
        "samples": { "name": "Anna" }, "elements": [{ "type": "text", "text": "{name}" }],
    }));
    assert_eq!(text_of(&template.fill_samples()), "Anna");
    assert!(template.fill(&Fields::new()).is_err());
}

#[test]
fn numbers_are_accepted_as_text_and_whole_numbers_with_a_point() {
    let label = label(json!({
        "density": 4.0, "samples": { "a": 7 }, "elements": [{ "type": "text", "text": 10042 }],
    }));
    assert_eq!((label.density, label.samples["a"].as_str(), text_of(&label)), (4, "7", "10042"));
}

#[test]
fn invalid_labels() {
    let element = |element: Value| json!({ "elements": [element] });
    for bad in [
        json!([]),
        json!({ "width": 500 }),
        json!({ "width": "wide" }),
        json!({ "width": 1e300 }),
        json!({ "density": 9 }),
        json!({ "density": 2.5 }),
        json!({ "label_type": [] }),
        json!({ "version": 2 }),
        json!({ "surprise": 1 }),
        json!({ "elements": {} }),
        element(json!({ "type": "nope" })),
        element(json!({ "type": [] })),
        element(json!({ "type": "text", "w": -1 })),
        element(json!({ "type": "text", "bold": 1 })),
        element(json!({ "type": "text", "size": 1e8 })),
        element(json!({ "type": "text", "rotation": 45 })),
        element(json!({ "type": "image", "src": "/etc/passwd" })),
        element(json!({ "type": "image", "src": "https://example.com/a.png" })),
        json!({ "elements": vec![json!({ "type": "text" }); 201] }),
    ] {
        assert!(Label::from_json(&bad.to_string()).is_err(), "{bad}");
    }
    assert!(Label::from_json(r#"{"width": NaN}"#).is_err());
}

#[test]
fn qr_codes_scan() {
    let content = "https://shop.example.com/orders/10042?q=åäö";
    for rotation in [0, 90, 180, 270] {
        let image = draw(json!({
            "type": "qr", "x": 5, "y": 3, "w": 20, "h": 24, "data": content, "rotation": rotation,
        }));
        assert_eq!(scan(&image), [content]);
    }
}

#[test]
fn barcodes_scan() {
    for (format, data, expected) in [
        ("code128", "ABC-12345", "ABC-12345"),
        ("code128", "12345678", "12345678"),
        ("code128", "12", "12"),
        ("code128", "123", "123"),
        ("code128", "x12345y1234", "x12345y1234"),
        ("code128", "A\tb\u{7f}", "A\tb\u{7f}"),
        ("code39", "abc123", "ABC123"),
        ("ean13", "590123412345", "5901234123457"),
        ("ean13", "5901234123457", "5901234123457"),
        ("ean8", "9638507", "96385074"),
        ("upca", "03600029145", "036000291452"),
        ("itf", "123456", "123456"),
        ("itf", "12345", "012345"),
    ] {
        let image = draw(json!({
            "type": "barcode", "x": 1, "y": 2, "w": 48, "h": 20, "data": data, "format": format,
        }));
        let mut found = scan(&image);
        // A scanner may read a UPC code as the EAN code that it also is.
        if format == "upca" {
            found[0] = found[0].trim_start_matches('0').to_owned();
            found[0].insert(0, '0');
        }
        assert_eq!(found, [expected], "{format} {data:?}");
    }
}

#[test]
fn barcodes_scan_even_inside_a_tight_box() {
    let image = render(&label(json!({ "elements": [
        { "type": "rect", "x": 4, "y": 5, "w": 42, "h": 12 },
        { "type": "barcode", "x": 4, "y": 5, "w": 42, "h": 12, "data": "B1-TEST" },
    ]})));
    assert_eq!(scan(&image.unwrap()), ["B1-TEST"]);
}

#[test]
fn content_that_cannot_be_drawn_is_reported() {
    for element in [
        json!({ "type": "barcode", "format": "ean13", "data": "hello" }),
        json!({ "type": "barcode", "format": "ean13", "data": "123" }),
        json!({ "type": "barcode", "format": "ean13", "data": "5901234123450", "w": 48 }),
        json!({ "type": "barcode", "format": "code39", "data": "a_b", "w": 48 }),
        json!({ "type": "barcode", "data": "a very long text that cannot fit", "w": 10 }),
        json!({ "type": "barcode", "data": "naïve ☃", "w": 48 }),
        json!({ "type": "qr", "data": "x".repeat(200), "w": 5, "h": 5 }),
        json!({ "type": "qr", "data": "x".repeat(5000), "w": 40, "h": 40 }),
        json!({ "type": "image", "src": "data:image/png;base64,AAAA" }),
    ] {
        assert!(render(&label(json!({ "elements": [element] }))).is_err(), "{element}");
    }
}

#[test]
fn empty_fields_leave_blank_space() {
    let image = render(&label(json!({ "elements": [
        { "type": "text", "text": "" }, { "type": "text", "text": "", "inverted": true },
        { "type": "qr", "data": "" }, { "type": "image" }, { "type": "barcode", "data": "" },
    ]})));
    assert_eq!(ink_box(&image.unwrap()), None);
}

#[test]
fn text_shrinks_into_its_box() {
    let (left, top, right, bottom) = ink_box(&draw(json!({
        "type": "text", "x": 5, "y": 5, "w": 20, "h": 8, "size": 40,
        "text": "Donaudampfschifffahrt again and again",
    })))
    .unwrap();
    assert!(left >= 40 && top >= 40 && right <= 200 && bottom <= 104);
}

#[test]
fn text_alignment() {
    let start = |setting: &str, value: &str| {
        let mut element = json!({ "type": "text", "w": 50, "h": 30, "text": "Hi" });
        element[setting] = value.into();
        ink_box(&draw(element)).unwrap()
    };
    let (left, middle, right) =
        (start("align", "left"), start("align", "center"), start("align", "right"));
    assert!(left.0 < middle.0 && middle.0 < right.0);
    let (top, middle, bottom) =
        (start("valign", "top"), start("valign", "middle"), start("valign", "bottom"));
    assert!(top.1 < middle.1 && middle.1 < bottom.1);
}

#[test]
fn right_to_left_text_is_drawn_in_order() {
    // Two words in a mixed line: the Latin one stays on the left.
    let width = |text: &str| {
        let element = json!({ "type": "text", "w": 50, "h": 30, "size": 20, "text": text });
        ink_box(&draw(element)).unwrap().2
    };
    assert!(width("ab \u{5d0}\u{5d1}") > width("ab"));
}

fn ink(image: &Bitmap) -> usize {
    image.rows().flatten().filter(|dot| **dot).count()
}

#[test]
fn bold_is_heavier() {
    let ink = |family: &str, bold: bool| {
        let text = json!({
            "type": "text", "w": 50, "h": 30, "text": "Weight", "size": 30, "font": family, "bold": bold,
        });
        ink(&draw(text))
    };
    for family in ["sans", "serif", "monospace"] {
        assert!(ink(family, true) as f64 > ink(family, false) as f64 * 1.1, "{family}");
    }
}

#[test]
fn unknown_fonts_fall_back_to_the_built_in_one() {
    let image = |font: &str| draw(json!({ "type": "text", "w": 50, "h": 30, "font": font }));
    assert_eq!(image("No Such Font"), image("sans"));
}

#[test]
fn pictures() {
    let element = |source: String, fit: &str| json!({ "type": "image", "x": 5, "y": 5, "w": 20, "h": 20, "src": source, "fit": fit });
    let black = picture([0, 0, 0, 255]);
    let kept = draw(element(black.clone(), "contain"));
    assert_eq!(ink_box(&kept), Some((40, 80, 200, 160))); // keeps its proportions
    let stretched = draw(element(black, "stretch"));
    assert_eq!(ink_box(&stretched), Some((40, 40, 200, 200)));
    // Transparent means paper.
    assert_eq!(ink_box(&draw(element(picture([0, 0, 0, 0]), "contain"))), None);
    // Half grey turns into a pattern of about half the dots.
    let mut grey = element(picture([128, 128, 128, 255]), "stretch");
    grey["mode"] = "dither".into();
    let share = ink(&draw(grey)) as f64 / (160.0 * 160.0);
    assert!((0.4..0.6).contains(&share), "{share}");
}

#[test]
fn elements_may_hang_over_the_edge() {
    let image =
        draw(json!({ "type": "rect", "x": -5, "y": -5, "w": 100, "h": 100, "filled": true }));
    assert_eq!((image.width, image.height), (400, 240));
    assert_eq!(ink(&image), 400 * 240);
}

#[test]
fn png_carries_the_resolution() {
    let file = render(&Label::default()).unwrap().to_png();
    let reader = png::Decoder::new(std::io::Cursor::new(file)).read_info().unwrap();
    assert_eq!(reader.info().pixel_dims.unwrap().xppu, 7992); // 203 dots per inch
}

#[test]
fn white_on_black_text() {
    let image = |inverted: bool| {
        render(&label(json!({ "width": 20, "height": 10, "elements": [
            { "type": "text", "text": "Hi", "w": 20, "h": 10, "size": 14, "x": 0, "inverted": inverted },
        ]})))
        .unwrap()
    };
    let (plain, inverted) = (image(false), image(true));
    assert!(!plain.get(0, 0) && inverted.get(0, 0));
    // The same letters, only swapped.
    assert_eq!(ink(&plain) + ink(&inverted), 160 * 80);
}

#[test]
fn round_corners() {
    let image = |radius: i32| {
        draw(json!({ "type": "rect", "w": 20, "h": 10, "filled": true, "radius": radius }))
    };
    let (square, rounded) = (image(0), image(99));
    assert!(square.get(0, 0) && !rounded.get(0, 0));
    assert_eq!(ink_box(&rounded), ink_box(&square));
}

#[test]
fn numbers_that_lost_digits_are_refused() {
    let read = |data: &str| {
        Label::from_json(&format!(r#"{{"elements": [{{"type": "qr", "data": {data}}}]}}"#))
    };
    assert!(read("12345678901234567890").unwrap().to_json().contains("\"12345678901234567890\""));
    assert!(read("123456789012345678901").is_err());
}

#[test]
fn narrow_photos() {
    let src = picture([0, 0, 0, 255]);
    let image = draw(json!({
        "type": "image", "src": src, "mode": "dither", "fit": "stretch", "w": 0.1, "h": 10
    }));
    assert!(ink(&image) > 0);
}

#[test]
fn half_a_jpeg_is_not_printed() {
    let mut data = std::io::Cursor::new(Vec::new());
    let photo = image::RgbImage::from_fn(64, 64, |x, y| image::Rgb([(x * y) as u8, x as u8, 0]));
    photo.write_to(&mut data, image::ImageFormat::Jpeg).unwrap();
    let data = data.into_inner();
    let read = |data: &[u8]| {
        let src = encode_data_uri(data, "jpeg");
        render(&label(json!({"elements": [{"type": "image", "src": src, "w": 20, "h": 20}]})))
    };
    read(&data).unwrap();
    assert!(read(&data[..data.len() * 3 / 4]).is_err());
}
