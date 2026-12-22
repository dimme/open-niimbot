//! Barcodes, as patterns of bars and spaces.

use crate::label::BarcodeFormat;

/// The bars of a barcode and the text to show below them.
pub struct Code {
    /// One entry for every module, true for a bar.
    pub modules: Vec<bool>,
    pub caption: String,
}

/// Encode the content. The error says what is wrong with it.
pub fn encode(format: BarcodeFormat, data: &str) -> Result<Code, String> {
    let (bars, caption) = match format {
        BarcodeFormat::Code128 => (code128(data)?, data.to_owned()),
        BarcodeFormat::Code39 => {
            let data = data.to_uppercase();
            (code39(&data)?, data)
        }
        BarcodeFormat::Ean13 => {
            let digits = with_check_digit(data, 13)?;
            (ean13(&digits), to_text(&digits))
        }
        BarcodeFormat::Ean8 => {
            let digits = with_check_digit(data, 8)?;
            (ean8(&digits), to_text(&digits))
        }
        BarcodeFormat::UpcA => {
            let digits = with_check_digit(data, 12)?;
            // The same bars as an EAN-13 that starts with 0.
            (ean13(&[&[0], digits.as_slice()].concat()), to_text(&digits))
        }
        BarcodeFormat::Itf => {
            let mut digits = to_digits(data)?;
            if digits.len() % 2 == 1 {
                digits.insert(0, 0);
            }
            (itf(&digits), to_text(&digits))
        }
    };
    Ok(Code { modules: bars.bytes().map(|bar| bar == b'1').collect(), caption })
}

fn to_digits(data: &str) -> Result<Vec<u8>, String> {
    let digits = data.chars().map(|c| c.to_digit(10).map(|digit| digit as u8));
    digits.collect::<Option<_>>().ok_or_else(|| "it can only hold digits".into())
}

fn to_text(digits: &[u8]) -> String {
    digits.iter().map(|digit| char::from(b'0' + digit)).collect()
}

/// Add the check digit, or make sure that a given one is right.
fn with_check_digit(data: &str, length: usize) -> Result<Vec<u8>, String> {
    let mut digits = to_digits(data)?;
    let given = if digits.len() == length { digits.pop() } else { None };
    if digits.len() != length - 1 {
        return Err(format!("it needs {} digits, or {length} with the check digit", length - 1));
    }
    let weighted = digits.iter().rev().enumerate();
    let sum: u32 = weighted.map(|(i, d)| u32::from(*d) * if i % 2 == 0 { 3 } else { 1 }).sum();
    let check = ((10 - sum % 10) % 10) as u8;
    if given.is_some_and(|given| given != check) {
        return Err(format!("the last digit should be {check}"));
    }
    digits.push(check);
    Ok(digits)
}

// EAN and UPC

const EAN_LEFT: [&str; 10] = [
    "0001101", "0011001", "0010011", "0111101", "0100011", "0110001", "0101111", "0111011",
    "0110111", "0001011",
];
/// Which of the left digits use the mirrored set, by first digit.
const EAN_FIRST: [&str; 10] = [
    "AAAAAA", "AABABB", "AABBAB", "AABBBA", "ABAABB", "ABBAAB", "ABBBAA", "ABABAB", "ABABBA",
    "ABBABA",
];

fn ean_left(digit: u8) -> &'static str {
    EAN_LEFT[usize::from(digit)]
}

fn ean_right(digit: u8) -> String {
    ean_left(digit).chars().map(|bar| if bar == '0' { '1' } else { '0' }).collect()
}

fn ean13(digits: &[u8]) -> String {
    let sets = EAN_FIRST[usize::from(digits[0])].chars();
    let left = digits[1..7].iter().zip(sets).map(|(digit, set)| match set {
        'A' => ean_left(*digit).to_owned(),
        _ => ean_right(*digit).chars().rev().collect(),
    });
    let right = digits[7..].iter().map(|digit| ean_right(*digit));
    format!("101{}01010{}101", left.collect::<String>(), right.collect::<String>())
}

fn ean8(digits: &[u8]) -> String {
    let left: String = digits[..4].iter().map(|digit| ean_left(*digit)).collect();
    let right: String = digits[4..].iter().map(|digit| ean_right(*digit)).collect();
    format!("101{left}01010{right}101")
}

// Interleaved 2 of 5

const ITF: [&str; 10] =
    ["NNWWN", "WNNNW", "NWNNW", "WWNNN", "NNWNW", "WNWNN", "NWWNN", "NNNWW", "WNNWN", "NWNWN"];

fn itf(digits: &[u8]) -> String {
    let width = |size| if size == 'W' { 5 } else { 2 };
    let mut bars = String::from("11001100");
    for pair in digits.chunks(2) {
        let (dark, light) = (ITF[usize::from(pair[0])], ITF[usize::from(pair[1])]);
        for (dark, light) in dark.chars().zip(light.chars()) {
            bars += &"1".repeat(width(dark));
            bars += &"0".repeat(width(light));
        }
    }
    bars + "111110011"
}

// Code 39

fn code39(data: &str) -> Result<String, String> {
    const EDGE: &str = "100010111011101";
    let mut bars = String::from(EDGE);
    for character in data.chars() {
        let found = CODE39.iter().find(|(known, _)| *known == character);
        let (_, code) = found.ok_or_else(|| format!("it cannot hold {character:?}"))?;
        bars.push('0');
        bars += code;
    }
    Ok(bars + "0" + EDGE)
}

// Code 128

#[derive(Clone, Copy, PartialEq)]
enum Set {
    A,
    B,
    C,
}

/// The value of a character in set A (capitals and control characters) or B.
fn code128_value(set: Set, character: u8) -> Option<usize> {
    let value = usize::from(character);
    match (set, character) {
        (Set::A, 0..32) => Some(value + 64),
        (Set::A, 32..96) | (Set::B, 32..128) => Some(value - 32),
        _ => None,
    }
}

fn code128(data: &str) -> Result<String, String> {
    if let Some(character) = data.chars().find(|character| !character.is_ascii()) {
        return Err(format!("it cannot hold {character:?}"));
    }
    let mut rest = data.as_bytes();
    let mut codes: Vec<usize> = Vec::new();
    let mut current = None;
    while let Some(&character) = rest.first() {
        let digits = rest.iter().take_while(|byte| byte.is_ascii_digit()).count();
        // Set C holds two digits in the space of one. Switching to it costs a
        // character, which pays off from four digits on.
        let paired = digits >= 4 || (current == Some(Set::C) && digits >= 2) || {
            digits == 2 && rest.len() == 2 && current.is_none()
        };
        let set = if paired && (digits % 2 == 0 || current == Some(Set::C) || digits > 4) {
            Set::C
        } else {
            let fits = |set: &Set| code128_value(*set, character).is_some();
            let keep = current.filter(|set| *set != Set::C).filter(fits);
            keep.unwrap_or(if fits(&Set::B) { Set::B } else { Set::A })
        };
        if current != Some(set) {
            codes.push(match (current, set) {
                (None, Set::A) => 103,
                (None, Set::B) => 104,
                (None, Set::C) => 105,
                (_, Set::A) => 101,
                (_, Set::B) => 100,
                (_, Set::C) => 99,
            });
            current = Some(set);
        }
        if set == Set::C {
            codes.push(usize::from((rest[0] - b'0') * 10 + rest[1] - b'0'));
            rest = &rest[2..];
        } else {
            codes.push(code128_value(set, character).expect("the set was chosen to fit"));
            rest = &rest[1..];
        }
    }
    let sum: usize = codes.iter().enumerate().map(|(place, code)| place.max(1) * code).sum();
    codes.push(sum % 103);
    let bars: String = codes.iter().map(|code| CODE128[*code]).collect();
    Ok(bars + "1100011101011")
}

/// The bars of every character, from narrow and wide ones.
#[rustfmt::skip]
const CODE39: [(char, &str); 43] = [
    ('0', "101000111011101"), ('1', "111010001010111"), ('2', "101110001010111"),
    ('3', "111011100010101"), ('4', "101000111010111"), ('5', "111010001110101"),
    ('6', "101110001110101"), ('7', "101000101110111"), ('8', "111010001011101"),
    ('9', "101110001011101"), ('A', "111010100010111"), ('B', "101110100010111"),
    ('C', "111011101000101"), ('D', "101011100010111"), ('E', "111010111000101"),
    ('F', "101110111000101"), ('G', "101010001110111"), ('H', "111010100011101"),
    ('I', "101110100011101"), ('J', "101011100011101"), ('K', "111010101000111"),
    ('L', "101110101000111"), ('M', "111011101010001"), ('N', "101011101000111"),
    ('O', "111010111010001"), ('P', "101110111010001"), ('Q', "101010111000111"),
    ('R', "111010101110001"), ('S', "101110101110001"), ('T', "101011101110001"),
    ('U', "111000101010111"), ('V', "100011101010111"), ('W', "111000111010101"),
    ('X', "100010111010111"), ('Y', "111000101110101"), ('Z', "100011101110101"),
    ('-', "100010101110111"), ('.', "111000101011101"), (' ', "100011101011101"),
    ('$', "100010001000101"), ('/', "100010001010001"), ('+', "100010100010001"),
    ('%', "101000100010001"),
];

/// The bars of every value, the last three being the starts of set A, B and C.
#[rustfmt::skip]
const CODE128: [&str; 106] = [
    "11011001100", "11001101100", "11001100110", "10010011000", "10010001100", "10001001100",
    "10011001000", "10011000100", "10001100100", "11001001000", "11001000100", "11000100100",
    "10110011100", "10011011100", "10011001110", "10111001100", "10011101100", "10011100110",
    "11001110010", "11001011100", "11001001110", "11011100100", "11001110100", "11101101110",
    "11101001100", "11100101100", "11100100110", "11101100100", "11100110100", "11100110010",
    "11011011000", "11011000110", "11000110110", "10100011000", "10001011000", "10001000110",
    "10110001000", "10001101000", "10001100010", "11010001000", "11000101000", "11000100010",
    "10110111000", "10110001110", "10001101110", "10111011000", "10111000110", "10001110110",
    "11101110110", "11010001110", "11000101110", "11011101000", "11011100010", "11011101110",
    "11101011000", "11101000110", "11100010110", "11101101000", "11101100010", "11100011010",
    "11101111010", "11001000010", "11110001010", "10100110000", "10100001100", "10010110000",
    "10010000110", "10000101100", "10000100110", "10110010000", "10110000100", "10011010000",
    "10011000010", "10000110100", "10000110010", "11000010010", "11001010000", "11110111010",
    "11000010100", "10001111010", "10100111100", "10010111100", "10010011110", "10111100100",
    "10011110100", "10011110010", "11110100100", "11110010100", "11110010010", "11011011110",
    "11011110110", "11110110110", "10101111000", "10100011110", "10001011110", "10111101000",
    "10111100010", "11110101000", "11110100010", "10111011110", "10111101110", "11101011110",
    "11110101110", "11010000100", "11010010000", "11010011100",
];
