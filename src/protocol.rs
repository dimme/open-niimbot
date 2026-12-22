//! Niimbot wire protocol: framing, commands and raster encoding.
//!
//! A frame is `55 55 CMD LEN DATA... XOR AA AA` where XOR covers CMD, LEN and
//! DATA. Multi-byte numbers are big endian. The format was worked out by the
//! community, see <https://printers.niim.blue/interfacing/proto/>

use crate::label::LabelType;
use crate::render::Bitmap;

const HEAD: [u8; 2] = [0x55, 0x55];
const TAIL: [u8; 2] = [0xAA, 0xAA];
const OVERHEAD: usize = 7;

/// Commands to the printer.
pub mod cmd {
    pub const PRINT_START: u8 = 0x01;
    pub const PAGE_START: u8 = 0x03;
    pub const SET_PAGE_SIZE: u8 = 0x13;
    pub const RFID_INFO: u8 = 0x1A;
    pub const SET_DENSITY: u8 = 0x21;
    pub const SET_LABEL_TYPE: u8 = 0x23;
    pub const PRINTER_INFO: u8 = 0x40;
    pub const ROW_INDEXED: u8 = 0x83;
    pub const ROW_EMPTY: u8 = 0x84;
    pub const ROW_BITMAP: u8 = 0x85;
    pub const PRINT_STATUS: u8 = 0xA3;
    pub const STATUS_DATA: u8 = 0xA5;
    pub const CONNECT: u8 = 0xC1;
    pub const HEARTBEAT: u8 = 0xDC;
    pub const PAGE_END: u8 = 0xE3;
    pub const PRINT_END: u8 = 0xF3;
}

/// Replies from the printer.
pub mod reply {
    pub const NOT_SUPPORTED: u8 = 0x00;
    pub const PRINT_START: u8 = 0x02;
    pub const PAGE_START: u8 = 0x04;
    pub const SET_PAGE_SIZE: u8 = 0x14;
    pub const RFID_INFO: u8 = 0x1B;
    pub const SET_DENSITY: u8 = 0x31;
    pub const SET_LABEL_TYPE: u8 = 0x33;
    /// Plus the requested item.
    pub const PRINTER_INFO: u8 = 0x40;
    pub const PRINT_STATUS: u8 = 0xB3;
    pub const STATUS_DATA: u8 = 0xB5;
    pub const CONNECT: u8 = 0xC2;
    pub const HEARTBEAT_V2: u8 = 0xD9;
    pub const PRINT_ERROR: u8 = 0xDB;
    pub const HEARTBEAT_V1: u8 = 0xDD;
    pub const PAGE_END: u8 = 0xE4;
    pub const PRINT_END: u8 = 0xF4;
}

/// Items to ask for with `cmd::PRINTER_INFO`.
pub mod info {
    pub const MODEL: u8 = 0x08;
    pub const FIRMWARE: u8 = 0x09;
    pub const SERIAL: u8 = 0x0B;
    pub const HARDWARE: u8 = 0x0C;
}

pub fn label_type_code(label_type: LabelType) -> u8 {
    match label_type {
        LabelType::Gaps => 1,
        LabelType::BlackMark => 2,
        LabelType::Transparent => 5,
    }
}

pub fn describe_fault(code: u8) -> String {
    let text = match code {
        1 => "the lid is open",
        2 => "there are no labels loaded",
        3 => "the battery is too low",
        4 => "there is a battery problem",
        5 => "printing was cancelled on the printer",
        6 => "the print data was rejected",
        7 => "the print head is too hot, let it cool down",
        8 => "the labels did not feed correctly",
        9 => "the printer is busy",
        10 => "the print head was not detected",
        11 => "the printer is too cold",
        12 => "the print head is loose",
        16 => "this label type is not accepted",
        19 => "the density could not be set",
        50 => "the page was rejected",
        52 => "the printer timed out waiting for data",
        _ => return format!("unknown error {code}"),
    };
    text.into()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Packet {
    pub cmd: u8,
    pub data: Vec<u8>,
}

impl Packet {
    pub fn new(cmd: u8, data: impl Into<Vec<u8>>) -> Self {
        let data = data.into();
        assert!(data.len() <= 0xFF, "packet data is limited to 255 bytes");
        Self { cmd, data }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut body = vec![self.cmd, self.data.len() as u8];
        body.extend(&self.data);
        // The connect packet alone carries an extra leading byte.
        let mut frame = if self.cmd == cmd::CONNECT { vec![0x03] } else { vec![] };
        frame.extend(HEAD);
        frame.extend(&body);
        frame.push(checksum(&body));
        frame.extend(TAIL);
        frame
    }
}

fn checksum(body: &[u8]) -> u8 {
    body.iter().fold(0, |sum, byte| sum ^ byte)
}

/// Reassembles packets from a byte stream, skipping anything damaged.
#[derive(Default)]
pub struct PacketReader {
    buffer: Vec<u8>,
}

impl PacketReader {
    pub fn feed(&mut self, data: &[u8]) -> Vec<Packet> {
        self.buffer.extend(data);
        let mut packets = Vec::new();
        loop {
            let Some(start) = self.buffer.windows(2).position(|pair| pair == HEAD) else {
                // Keep a trailing 0x55, it may be half of the next header.
                let keep = usize::from(self.buffer.ends_with(&HEAD[..1]));
                self.buffer.drain(..self.buffer.len() - keep);
                return packets;
            };
            self.buffer.drain(..start);
            if self.buffer.len() < 4 {
                return packets;
            }
            if self.buffer[2] == 0x55 {
                // No command is 0x55, so a stray byte came before the header.
                self.buffer.remove(0);
                continue;
            }
            let size = usize::from(self.buffer[3]) + OVERHEAD;
            if self.buffer.len() < size {
                return packets;
            }
            let body = &self.buffer[2..size - 3];
            if self.buffer[size - 2..size] == TAIL && self.buffer[size - 3] == checksum(body) {
                packets.push(Packet::new(body[0], &body[2..]));
                self.buffer.drain(..size);
            } else {
                self.buffer.remove(0);
            }
        }
    }
}

/// Return the rows with one bit per dot, set where ink goes.
///
/// Rows are padded to whole bytes, as the printer expects.
pub fn pack_rows(image: &Bitmap) -> Vec<Vec<u8>> {
    let pack = |dots: &[bool]| {
        dots.iter().enumerate().fold(0, |byte, (bit, ink)| byte | u8::from(*ink) << (7 - bit))
    };
    image.rows().map(|row| row.chunks(8).map(pack).collect()).collect()
}

/// Encode raster rows, merging identical neighbours into repeats.
pub fn encode_rows(rows: &[Vec<u8>], head_dots: usize) -> Vec<Packet> {
    let mut packets = Vec::new();
    let mut index = 0;
    while index < rows.len() {
        let row = &rows[index];
        let repeat = rows[index..].iter().take(255).take_while(|other| *other == row).count();
        packets.push(encode_row(index as u16, repeat as u8, row, head_dots));
        index += repeat;
    }
    packets
}

fn encode_row(index: u16, repeat: u8, row: &[u8], head_dots: usize) -> Packet {
    let count = |bytes: &[u8]| bytes.iter().map(|byte| byte.count_ones()).sum::<u32>();
    let mut data = index.to_be_bytes().to_vec();
    let total = count(row);
    if total == 0 {
        data.push(repeat);
        return Packet::new(cmd::ROW_EMPTY, data);
    }
    // Ink dots under each third of the print head.
    let third = head_dots / 8 / 3;
    let mut thirds = row.chunks(third);
    data.extend([0; 3].map(|_: u8| thirds.next().map_or(0, count) as u8));
    data.push(repeat);
    // Sparse rows are sent as dot positions. The limit matters: the printer is
    // reported to switch itself off when an indexed row has more than 6 dots.
    if total <= 6 {
        for dot in 0..row.len() * 8 {
            if row[dot / 8] & (0x80 >> (dot % 8)) != 0 {
                data.extend((dot as u16).to_be_bytes());
            }
        }
        return Packet::new(cmd::ROW_INDEXED, data);
    }
    data.extend(row);
    Packet::new(cmd::ROW_BITMAP, data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packets_match_bytes_captured_from_a_real_b1() {
        let connect = [0x03, 0x55, 0x55, 0xC1, 0x01, 0x01, 0xC1, 0xAA, 0xAA];
        assert_eq!(Packet::new(cmd::CONNECT, [1]).encode(), connect);
        let captured = [
            0x55, 0x55, 0xC2, 0x01, 0x03, 0xC0, 0xAA, 0xAA, 0x55, 0x55, 0x48, 0x02, 0x10, 0x00,
            0x5A, 0xAA, 0xAA,
        ];
        let packets = PacketReader::default().feed(&captured);
        assert_eq!(packets, [Packet::new(0xC2, [3]), Packet::new(0x48, [0x10, 0])]);
    }

    #[test]
    fn reader_handles_fragments_and_noise() {
        let packet = Packet::new(0xB3, [0x55, 0x55, 0xAA, 0xAA]);
        let good = packet.encode();
        let mut damaged = good.clone();
        damaged[4] ^= 1;
        let stream = [b"AT\r\n\x55".as_slice(), &damaged, &good, &[0], &good].concat();
        let mut reader = PacketReader::default();
        let packets: Vec<_> = stream.iter().flat_map(|byte| reader.feed(&[*byte])).collect();
        assert_eq!(packets, [packet.clone(), packet]);
    }

    #[test]
    fn row_encoding() {
        let mut ink = vec![0xFF; 24];
        ink.extend([0; 23]);
        ink.push(0x01);
        let mut sparse = vec![0; 48];
        sparse[0] = 0x80;
        let mut rows = vec![vec![0; 48]; 300];
        rows.extend([ink.clone(), ink, sparse]);
        let packets = encode_rows(&rows, 384);
        let starts: Vec<_> = packets.iter().map(|p| (p.cmd, [p.data[0], p.data[1]])).collect();
        assert_eq!(
            starts,
            [
                (cmd::ROW_EMPTY, [0, 0]),
                (cmd::ROW_EMPTY, [0, 0xFF]),
                (cmd::ROW_BITMAP, [1, 0x2C]),
                (cmd::ROW_INDEXED, [1, 0x2E]),
            ]
        );
        assert_eq!(packets[2].data[2..6], [128, 64, 1, 2]); // ink per third, repeats
        assert_eq!(packets[3].data[6..], [0, 0]);
    }

    #[test]
    fn pack_rows_pads_with_paper() {
        let mut image = Bitmap::new(9, 1);
        image.fill(0, 0, 9, 1);
        assert_eq!(pack_rows(&image), [[0xFF, 0x80]]);
    }
}
