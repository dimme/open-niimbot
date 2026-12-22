//! A pretend B1 that decodes print jobs into PNG files.
//!
//! It understands the same bytes as the real printer, so jobs can be tested
//! without using up labels. Select it with `--printer sim:DIRECTORY`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, SystemTime};

use crate::printer::Transport;
use crate::protocol::{Packet, PacketReader, cmd, reply};
use crate::render::Bitmap;
use crate::{Error, Result};

#[derive(Default)]
pub struct SimulatedPrinter {
    pub directory: Option<PathBuf>,
    pub pages: Vec<Bitmap>,
    pub copies: Vec<u16>,
    pub commands: Vec<u8>,
    pub switched_off: bool,
    pub lid_open: bool,
    pub no_labels: bool,
    /// Report a fault after this many labels.
    pub fault_after: Option<u16>,
    reader: PacketReader,
    output: Vec<u8>,
    rows: BTreeMap<usize, Vec<u8>>,
    height: usize,
    width: usize,
    page_copies: u16,
    printed: u16,
    total: u16,
}

impl SimulatedPrinter {
    pub fn new(directory: Option<PathBuf>) -> Self {
        Self { directory, ..Self::default() }
    }

    fn reply(&mut self, cmd: u8, data: &[u8]) {
        self.output.extend(Packet::new(cmd, data).encode());
    }

    fn handle(&mut self, packet: &Packet) -> Result<()> {
        let data = &packet.data;
        self.commands.push(packet.cmd);
        let number = |at: usize| u16::from_be_bytes([data[at], data[at + 1]]);
        match packet.cmd {
            cmd::CONNECT => self.reply(reply::CONNECT, &[3]),
            cmd::STATUS_DATA => self.reply(
                reply::STATUS_DATA,
                &[0x30, 0x30, 3, 0x20, 0, 0xC8, 0, 0, 0, 0x0F, 1, 2, 4, 1, 0x98, 0],
            ),
            cmd::PRINTER_INFO => {
                let value: &[u8] = match data[0] {
                    8 => &[0x10, 0],
                    9 => &[6, 0x13],
                    10 => &[4],
                    11 => b"SIMULATED",
                    12 => &[6, 1],
                    _ => &[],
                };
                match value {
                    [] => self.reply(reply::NOT_SUPPORTED, &[1]),
                    _ => self.reply(reply::PRINTER_INFO + data[0], value),
                }
            }
            cmd::HEARTBEAT => {
                let (lid, paper) = (u8::from(self.lid_open), u8::from(self.no_labels));
                self.reply(reply::HEARTBEAT_V2, &[0x20, 0x2B, 4, 0x47, lid, paper, 1, 0, 0]);
            }
            cmd::RFID_INFO => {
                self.reply(reply::RFID_INFO, b"\0\0\0\0\0\0\0\0\x03123\x03ABC\x00\x60\x00\x05\x01");
            }
            cmd::SET_DENSITY => self.reply(reply::SET_DENSITY, &[1]),
            cmd::SET_LABEL_TYPE => self.reply(reply::SET_LABEL_TYPE, &[1]),
            cmd::PRINT_START => {
                (self.total, self.printed) = (number(0), 0);
                self.reply(reply::PRINT_START, &[1]);
            }
            cmd::PAGE_START => {
                self.rows.clear();
                self.reply(reply::PAGE_START, &[1]);
            }
            cmd::SET_PAGE_SIZE => {
                (self.height, self.width) = (number(0).into(), number(2).into());
                self.page_copies = number(4);
                self.reply(reply::SET_PAGE_SIZE, &[1]);
            }
            cmd::ROW_EMPTY | cmd::ROW_BITMAP | cmd::ROW_INDEXED => self.store_row(packet),
            cmd::PAGE_END => {
                self.finish_page()?;
                self.reply(reply::PAGE_END, &[1]);
            }
            cmd::PRINT_STATUS => self.report_progress(),
            cmd::PRINT_END => self.reply(reply::PRINT_END, &[1]),
            _ => self.reply(reply::NOT_SUPPORTED, &[1]),
        }
        Ok(())
    }

    fn store_row(&mut self, packet: &Packet) {
        let data = &packet.data;
        let index = usize::from(u16::from_be_bytes([data[0], data[1]]));
        let mut row = vec![0; self.width / 8];
        let mut repeat = data[2];
        if packet.cmd != cmd::ROW_EMPTY {
            repeat = data[5];
            let content = &data[6..];
            if packet.cmd == cmd::ROW_BITMAP {
                row = content.to_vec();
            } else {
                assert!(content.len() <= 12, "indexed row with more than 6 dots");
                for dot in content.chunks(2) {
                    let dot = usize::from(u16::from_be_bytes([dot[0], dot[1]]));
                    row[dot / 8] |= 0x80 >> (dot % 8);
                }
            }
        }
        for offset in 0..usize::from(repeat) {
            self.rows.insert(index + offset, row.clone());
        }
    }

    fn finish_page(&mut self) -> Result<()> {
        assert!(self.rows.keys().copied().eq(0..self.height), "the page has missing or extra rows");
        let mut page = Bitmap::new(self.width as u32, self.height as u32);
        for (y, row) in &self.rows {
            for x in (0..self.width).filter(|x| row[x / 8] & (0x80 >> (x % 8)) != 0) {
                page.set(x as i32, *y as i32);
            }
        }
        if let Some(folder) = &self.directory {
            let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
            let time = now.unwrap_or_default().as_nanos();
            let file = folder.join(format!("label-{time}-x{}.png", self.page_copies));
            std::fs::create_dir_all(folder)
                .and_then(|()| std::fs::write(&file, page.to_png()))
                .map_err(|error| Error::file(&file, error))?;
        }
        self.pages.push(page);
        self.copies.push(self.page_copies);
        Ok(())
    }

    fn report_progress(&mut self) {
        let mut fault = 0;
        if self.fault_after.is_some_and(|limit| self.printed >= limit) {
            fault = 2;
        } else if self.printed < self.total {
            self.printed += 1;
        }
        let [high, low] = self.printed.to_be_bytes();
        self.reply(reply::PRINT_STATUS, &[high, low, 100, 100, 0, 0, fault, 0, 0, 0]);
    }
}

impl Transport for SimulatedPrinter {
    fn write(&mut self, data: &[u8]) -> Result<()> {
        if self.switched_off {
            if data.windows(6).any(|part| part == b"#10003") {
                self.output.extend(b"#10003:6.19*18#\r\n");
            }
            return Ok(());
        }
        self.reader.feed(data).iter().try_for_each(|packet| self.handle(packet))
    }

    fn read(&mut self, timeout: Duration) -> Result<Vec<u8>> {
        if self.output.is_empty() {
            sleep(timeout.min(Duration::from_millis(10)));
        }
        Ok(std::mem::take(&mut self.output))
    }
}

/// Lets a test look at the printer while it is in use.
impl Transport for Arc<Mutex<SimulatedPrinter>> {
    fn write(&mut self, data: &[u8]) -> Result<()> {
        self.lock().unwrap().write(data)
    }

    fn read(&mut self, timeout: Duration) -> Result<Vec<u8>> {
        self.lock().unwrap().read(timeout)
    }
}
