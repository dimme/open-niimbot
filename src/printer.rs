//! Talking to a printer: discovery, status and the B1 print sequence.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::bluetooth::{self, BluetoothTransport};
use crate::error::Kind;
use crate::label::LabelType;
use crate::protocol::{
    Packet, PacketReader, cmd, describe_fault, encode_rows, info, label_type_code, pack_rows, reply,
};
use crate::render::Bitmap;
use crate::serial::{self, SerialTransport};
use crate::simulator::SimulatedPrinter;
use crate::{Error, Result};

const MODEL_B1: u16 = 4096;
pub const HEAD_DOTS: u32 = 384;
pub const MAX_PAGES: usize = 500;

const REPLY_TIMEOUT: Duration = Duration::from_secs(1);
/// The printer may hold back a reply while it works through earlier pages.
const PAGE_TIMEOUT: Duration = Duration::from_secs(10);
const STATUS_TIMEOUT: Duration = Duration::from_secs(5);
const STALL_TIMEOUT: Duration = Duration::from_secs(15);
const STATUS_INTERVAL: Duration = Duration::from_millis(200);
/// How long to wait for another program that uses the printer.
pub const LOCK_TIMEOUT: Duration = Duration::from_secs(30);

static STOP: AtomicBool = AtomicBool::new(false);

/// Ask the job in progress to end early.
pub fn request_stop() {
    STOP.store(true, Ordering::Relaxed);
}

/// Fails once the user has asked to stop.
pub fn check_stop() -> Result<()> {
    if STOP.load(Ordering::Relaxed) {
        return Err(Error::new(Kind::Stopped, "Stopped."));
    }
    Ok(())
}

/// A connection that carries bytes. Dropping it releases the printer.
pub trait Transport: Send {
    fn write(&mut self, data: &[u8]) -> Result<()>;
    /// Return what has arrived, or nothing once the time is up.
    fn read(&mut self, timeout: Duration) -> Result<Vec<u8>>;
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub port: String,
    pub model: String,
    pub serial: String,
    pub firmware: String,
    pub hardware: String,
    pub battery: Option<u8>,
    pub lid_closed: Option<bool>,
    pub labels_loaded: Option<bool>,
    pub roll_total: Option<u16>,
    pub roll_used: Option<u16>,
}

impl Status {
    pub fn to_value(&self) -> Value {
        json!({
            "port": self.port,
            "model": self.model,
            "serial": self.serial,
            "firmware": self.firmware,
            "hardware": self.hardware,
            "battery": self.battery,
            "lid_closed": self.lid_closed,
            "labels_loaded": self.labels_loaded,
            "roll_total": self.roll_total,
            "roll_used": self.roll_used,
        })
    }
}

/// How to print, apart from what is on the labels.
#[derive(Clone, Copy, Debug)]
pub struct Job {
    pub copies: usize,
    pub density: i64,
    pub label_type: LabelType,
}

impl Default for Job {
    fn default() -> Self {
        Self { copies: 1, density: 3, label_type: LabelType::Gaps }
    }
}

pub struct Printer {
    pub port: String,
    transport: Box<dyn Transport>,
    reader: PacketReader,
    pending: VecDeque<Packet>,
    protocol_version: u8,
}

impl Printer {
    pub fn new(transport: Box<dyn Transport>, port: impl Into<String>) -> Result<Self> {
        let mut printer = Self {
            port: port.into(),
            transport,
            reader: PacketReader::default(),
            pending: VecDeque::new(),
            protocol_version: 0,
        };
        printer.handshake()?;
        Ok(printer)
    }

    // Status

    pub fn status(&mut self) -> Result<Status> {
        let serial = String::from_utf8_lossy(&self.info(info::SERIAL)?).into_owned();
        let firmware = version(&self.info(info::FIRMWARE)?);
        let hardware = version(&self.info(info::HARDWARE)?);
        let state = self.heartbeat()?;
        let roll = self.roll()?;
        Ok(Status {
            port: self.port.clone(),
            model: "B1".into(),
            serial,
            firmware,
            hardware,
            battery: state.map(|state| state.battery),
            lid_closed: state.map(|state| state.lid_closed),
            labels_loaded: state.map(|state| state.labels_loaded),
            roll_total: roll.map(|roll| roll.0),
            roll_used: roll.map(|roll| roll.1),
        })
    }

    fn info(&mut self, item: u8) -> Result<Vec<u8>> {
        self.request(cmd::PRINTER_INFO, &[item], reply::PRINTER_INFO + item, REPLY_TIMEOUT)
    }

    fn heartbeat(&mut self) -> Result<Option<State>> {
        let kind = if self.protocol_version >= 3 { 4 } else { 1 };
        let expect = [reply::HEARTBEAT_V1, reply::HEARTBEAT_V2];
        let packet = self.exchange(cmd::HEARTBEAT, &[kind], &expect, REPLY_TIMEOUT)?;
        let data = packet.data;
        let (battery, lid, paper) = match packet.cmd {
            reply::HEARTBEAT_V2 if data.len() >= 9 => (data[2], data[4], data[5]),
            reply::HEARTBEAT_V1 if data.len() == 13 => (data[10], data[9], data[11]),
            _ => return Ok(None),
        };
        Ok(Some(State {
            battery: if battery <= 4 { battery * 25 } else { battery },
            lid_closed: lid == 0,
            labels_loaded: paper == 0,
        }))
    }

    /// Return (labels on a new roll, labels used) from the RFID tag of the roll.
    fn roll(&mut self) -> Result<Option<(u16, u16)>> {
        let data = self.request(cmd::RFID_INFO, &[1], reply::RFID_INFO, REPLY_TIMEOUT)?;
        let mut position = 8;
        for _ in 0..2 {
            // Barcode and serial number, length prefixed.
            let Some(length) = data.get(position) else { return Ok(None) };
            position += 1 + usize::from(*length);
        }
        let counters = data.get(position..position + 4);
        Ok(counters.map(|data| {
            (u16::from_be_bytes([data[0], data[1]]), u16::from_be_bytes([data[2], data[3]]))
        }))
    }

    // Printing

    /// Print images one after another, each as many times as the job says.
    ///
    /// Returns once every label has left the printer. `progress` receives
    /// (labels done, labels in total).
    pub fn print_pages(
        &mut self,
        images: &[Bitmap],
        job: Job,
        progress: &mut dyn FnMut(usize, usize),
    ) -> Result<()> {
        let total = images.len().saturating_mul(job.copies);
        if total == 0 {
            return Err(Error::label("There is nothing to print."));
        }
        if total > MAX_PAGES {
            return Err(Error::label(format!(
                "A single job is limited to {MAX_PAGES} labels, this one has {total}."
            )));
        }
        if !(1..=5).contains(&job.density) {
            return Err(Error::label("Density must be between 1 and 5."));
        }
        if let Some(state) = self.heartbeat()? {
            if !state.lid_closed {
                return Err(Error::fault("The printer lid is open."));
            }
            if !state.labels_loaded {
                return Err(Error::fault("There are no labels loaded."));
            }
        }
        let density = [job.density as u8];
        self.command(cmd::SET_DENSITY, &density, reply::SET_DENSITY, REPLY_TIMEOUT)?;
        let label_type = [label_type_code(job.label_type)];
        self.command(cmd::SET_LABEL_TYPE, &label_type, reply::SET_LABEL_TYPE, REPLY_TIMEOUT)?;
        let mut start = (total as u16).to_be_bytes().to_vec();
        start.extend([0; 5]);
        let sent = self
            .command(cmd::PRINT_START, &start, reply::PRINT_START, REPLY_TIMEOUT)
            .and_then(|_| self.send_pages(images, job.copies, total, progress));
        if sent.is_err() {
            // Leave the printer ready for the next job, and keep the real error.
            let _ = self.request_unless_lost(cmd::PRINT_END, &[1], reply::PRINT_END);
            return sent;
        }
        self.finish()
    }

    fn send_pages(
        &mut self,
        images: &[Bitmap],
        copies: usize,
        total: usize,
        progress: &mut dyn FnMut(usize, usize),
    ) -> Result<()> {
        for image in images {
            let rows = pack_rows(&fit_head(image));
            self.command(cmd::PAGE_START, &[1], reply::PAGE_START, PAGE_TIMEOUT)?;
            let columns = rows.first().map_or(0, Vec::len) * 8;
            let size: Vec<u8> = [rows.len(), columns, copies]
                .iter()
                .flat_map(|n| (*n as u16).to_be_bytes())
                .collect();
            self.command(cmd::SET_PAGE_SIZE, &size, reply::SET_PAGE_SIZE, PAGE_TIMEOUT)?;
            for packet in encode_rows(&rows, HEAD_DOTS as usize) {
                check_stop()?;
                self.transport.write(&packet.encode())?;
            }
            self.command(cmd::PAGE_END, &[1], reply::PAGE_END, PAGE_TIMEOUT)?;
        }
        self.wait_until_printed(total, progress)
    }

    fn wait_until_printed(
        &mut self,
        total: usize,
        progress: &mut dyn FnMut(usize, usize),
    ) -> Result<()> {
        let mut last: Option<[u8; 4]> = None;
        let mut deadline = Instant::now() + STALL_TIMEOUT;
        loop {
            check_stop()?;
            let data =
                self.request(cmd::PRINT_STATUS, &[1], reply::PRINT_STATUS, STATUS_TIMEOUT)?;
            let Some(state) = data.first_chunk::<4>().copied() else {
                return Err(Error::communication("The printer sent an incomplete status."));
            };
            if data.len() == 10 && data[6] != 0 {
                return Err(Error::fault(format!(
                    "Printing stopped: {}.",
                    describe_fault(data[6])
                )));
            }
            let page = usize::from(u16::from_be_bytes([state[0], state[1]]));
            if last != Some(state) {
                if last.is_none_or(|last| last[..2] != state[..2]) {
                    progress(page.min(total), total);
                }
                last = Some(state);
                deadline = Instant::now() + STALL_TIMEOUT;
            }
            if page >= total {
                return Ok(());
            }
            if Instant::now() > deadline {
                let message = format!("Printing stalled after {page} of {total} labels.");
                return Err(Error::fault(message));
            }
            sleep(STATUS_INTERVAL);
        }
    }

    fn finish(&mut self) -> Result<()> {
        // The reply is 0 while the last label is still feeding out.
        let deadline = Instant::now() + PAGE_TIMEOUT;
        loop {
            // Also after a request to stop, since the labels are out already.
            let expected = [reply::PRINT_END];
            let reply = self.exchange_anyway(cmd::PRINT_END, &[1], &expected, STATUS_TIMEOUT)?;
            if reply.data.first() == Some(&1) {
                return Ok(());
            }
            if Instant::now() > deadline {
                let message = "The printer did not confirm the end of the job.";
                return Err(Error::communication(message));
            }
            sleep(STATUS_INTERVAL);
        }
    }

    // Requests

    fn handshake(&mut self) -> Result<()> {
        let mut answer = None;
        for attempt in 0..3 {
            match self.request(cmd::CONNECT, &[1], reply::CONNECT, REPLY_TIMEOUT / 2) {
                Ok(data) => {
                    answer = Some(data);
                    break;
                }
                Err(error) if error.kind != Kind::Communication => return Err(error),
                Err(_) if attempt == 0 => self.check_switched_on()?,
                Err(_) => {}
            }
        }
        let Some(answer) = answer else {
            return Err(Error::communication(
                "The printer does not respond. Switch it off and on, then try again.",
            ));
        };
        let mut model = self.info(info::MODEL)?;
        model.resize(2, 0);
        let model = u16::from_be_bytes([model[0], model[1]]);
        if model != MODEL_B1 {
            let message = format!("This printer (model id {model}) is not a Niimbot B1.");
            return Err(Error::communication(message));
        }
        if answer.first() == Some(&3) {
            let data = self.request(cmd::STATUS_DATA, &[1], reply::STATUS_DATA, REPLY_TIMEOUT)?;
            if data.len() >= 13 && u32::from(data[11]) * 100 + u32::from(data[12]) >= 204 {
                self.protocol_version = 3;
            }
        }
        Ok(())
    }

    /// Tell a printer that is only charging apart from one that hangs.
    ///
    /// A B1 that is switched off still shows up on USB. It ignores normal
    /// packets then, but answers plain text queries such as this one.
    fn check_switched_on(&mut self) -> Result<()> {
        self.transport.write(b"#10003")?;
        let mut answer = Vec::new();
        let deadline = Instant::now() + Duration::from_millis(500);
        while Instant::now() < deadline {
            answer.extend(self.transport.read(Duration::from_millis(100))?);
            if answer.windows(7).any(|part| part == b"#10003:") {
                return Err(Error::new(
                    Kind::PrinterOff,
                    "The printer is switched off (it is only charging). Press its power button \
                     and try again.",
                ));
            }
        }
        Ok(())
    }

    fn command(&mut self, cmd: u8, data: &[u8], expect: u8, timeout: Duration) -> Result<()> {
        if self.request(cmd, data, expect, timeout)?.first() == Some(&0) {
            return Err(Error::fault(format!("The printer refused command {cmd:#04x}.")));
        }
        Ok(())
    }

    fn request(&mut self, cmd: u8, data: &[u8], expect: u8, timeout: Duration) -> Result<Vec<u8>> {
        Ok(self.exchange(cmd, data, &[expect], timeout)?.data)
    }

    /// Send a packet and wait for one of the expected replies.
    fn exchange(
        &mut self,
        cmd: u8,
        data: &[u8],
        expect: &[u8],
        timeout: Duration,
    ) -> Result<Packet> {
        check_stop()?;
        self.exchange_anyway(cmd, data, expect, timeout)
    }

    /// Like `request`, but also after the user has asked to stop.
    fn request_unless_lost(&mut self, cmd: u8, data: &[u8], expect: u8) -> Result<()> {
        self.exchange_anyway(cmd, data, &[expect], REPLY_TIMEOUT).map(drop)
    }

    fn exchange_anyway(
        &mut self,
        cmd: u8,
        data: &[u8],
        expect: &[u8],
        timeout: Duration,
    ) -> Result<Packet> {
        self.transport.write(&Packet::new(cmd, data).encode())?;
        let deadline = Instant::now() + timeout;
        loop {
            while let Some(packet) = self.pending.pop_front() {
                if packet.cmd == reply::PRINT_ERROR {
                    let fault = describe_fault(packet.data.first().copied().unwrap_or(0));
                    return Err(Error::fault(format!("The printer reports that {fault}.")));
                }
                if expect.contains(&packet.cmd) {
                    return Ok(packet);
                }
                if packet.cmd == reply::NOT_SUPPORTED {
                    let message = format!("The printer does not support command {cmd:#04x}.");
                    return Err(Error::communication(message));
                }
                // Anything else is an unsolicited notice, such as a row check.
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(Error::communication("The printer did not reply in time."));
            }
            let data = self.transport.read(remaining.min(Duration::from_millis(250)))?;
            self.pending.extend(self.reader.feed(&data));
        }
    }
}

#[derive(Clone, Copy)]
struct State {
    /// In percent.
    battery: u8,
    lid_closed: bool,
    labels_loaded: bool,
}

fn version(data: &[u8]) -> String {
    match data {
        [major, minor] => format!("{major}.{minor:02}"),
        _ => data.iter().map(|byte| format!("{byte:02x}")).collect(),
    }
}

/// Trim the sides that lie outside the print head, evenly.
///
/// The head covers 48 mm, so 50 mm labels keep a 1 mm blank edge each side.
fn fit_head(image: &Bitmap) -> Bitmap {
    let excess = image.width.saturating_sub(HEAD_DOTS);
    image.columns(excess / 2, image.width - excess)
}

/// Open the printer for one job. It is released when the result is dropped.
///
/// The printer is locked while open, so the command line and the app can share
/// it and simply wait for each other. `port` is one of:
///
/// * nothing: the printer on USB, or else the one in Bluetooth range
/// * a serial port, such as `/dev/ttyACM0`
/// * `bt:NAME`, a Bluetooth name or address, or `bt` for the only one in range
/// * `sim:DIRECTORY`, a simulated printer that writes PNG files
pub fn open_printer(port: Option<&str>, lock_timeout: Duration) -> Result<Printer> {
    let (port, transport) = connect(port.filter(|port| !port.is_empty()), lock_timeout)?;
    Printer::new(transport, port)
}

fn connect(port: Option<&str>, lock_timeout: Duration) -> Result<(String, Box<dyn Transport>)> {
    let bluetooth = |name: Option<&str>| -> Result<(String, Box<dyn Transport>)> {
        let transport = BluetoothTransport::connect(name, lock_timeout)?;
        Ok((format!("bt:{}", transport.name), Box::new(transport)))
    };
    let serial = |port: &str| -> Result<(String, Box<dyn Transport>)> {
        Ok((port.into(), Box::new(SerialTransport::open(port, lock_timeout)?)))
    };
    if let Some(port) = port {
        if let Some(folder) = port.strip_prefix("sim:") {
            let folder = if folder.is_empty() { "." } else { folder };
            return Ok((port.into(), Box::new(SimulatedPrinter::new(Some(folder.into())))));
        }
        if port == "bt" {
            return bluetooth(None);
        }
        return match port.strip_prefix("bt:") {
            Some(name) => bluetooth(Some(name).filter(|name| !name.is_empty())),
            None => serial(port),
        };
    }
    match serial::find_ports().as_slice() {
        [] => bluetooth(None).map_err(|error| match error.kind {
            Kind::BluetoothUnavailable => {
                Error::new(error.kind, format!("No Niimbot printer found on USB. {error}"))
            }
            _ => error,
        }),
        [port] => serial(port),
        ports => Err(bluetooth::several_found(ports)),
    }
}
