//! Printers on a USB cable, which appear as serial ports.

use std::io::{ErrorKind, Read, Write};
use std::thread::sleep;
use std::time::{Duration, Instant};

use serialport::{SerialPort, SerialPortType};

use crate::error::Kind;
use crate::printer::{Transport, check_stop};
use crate::{Error, Result};

const USB_VENDOR_ID: u16 = 0x3513;
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);

/// Return the serial ports of printers connected with a USB cable.
pub fn find_ports() -> Vec<String> {
    let ports = serialport::available_ports().unwrap_or_default();
    let mut names: Vec<_> = ports
        .into_iter()
        .filter(|port| match &port.port_type {
            SerialPortType::UsbPort(usb) => usb.vid == USB_VENDOR_ID,
            _ => false,
        })
        .map(|port| port.port_name)
        // macOS lists every port twice. The tty one waits for a modem.
        .filter(|name| !name.starts_with("/dev/tty."))
        .collect();
    names.sort();
    names
}

pub struct SerialTransport {
    port: Box<dyn SerialPort>,
}

impl SerialTransport {
    pub fn open(name: &str, lock_timeout: Duration) -> Result<Self> {
        let deadline = Instant::now() + lock_timeout;
        loop {
            let error = match serialport::new(name, 115_200).dtr_on_open(true).open() {
                Ok(mut port) => {
                    // Linux does this by itself. Not every kind of port has it.
                    let _ = port.write_request_to_send(true);
                    return Ok(Self { port });
                }
                Err(error) => error,
            };
            let text = error.to_string().to_lowercase();
            if text.contains("permission") {
                return Err(Error::communication(format!(
                    "No permission to open {name}. On Linux, add yourself to the 'dialout' group \
                     and log in again."
                )));
            }
            // Windows has one error for a missing port and one that is in use.
            let in_use = text.contains("lock") || text.contains("busy") || {
                cfg!(windows) && find_ports().iter().any(|port| port.eq_ignore_ascii_case(name))
            };
            if !in_use {
                let message = format!("Could not open {name}: {error}");
                return Err(Error::new(Kind::PrinterNotFound, message));
            }
            if Instant::now() >= deadline {
                let message = "The printer is in use by another program.";
                return Err(Error::new(Kind::PrinterBusy, message));
            }
            check_stop()?;
            sleep(Duration::from_millis(100));
        }
    }
}

fn lost(error: impl std::fmt::Display) -> Error {
    Error::communication(format!("Lost the connection to the printer: {error}"))
}

impl Transport for SerialTransport {
    fn write(&mut self, data: &[u8]) -> Result<()> {
        self.port.set_timeout(WRITE_TIMEOUT).map_err(lost)?;
        self.port.write_all(data).map_err(lost)
    }

    fn read(&mut self, timeout: Duration) -> Result<Vec<u8>> {
        // Zero would mean to wait forever on some systems.
        self.port.set_timeout(timeout.max(Duration::from_millis(1))).map_err(lost)?;
        let mut data = [0; 1024];
        match self.port.read(&mut data) {
            Ok(0) => Err(lost("it was unplugged")),
            Ok(size) => Ok(data[..size].to_vec()),
            Err(error) if matches!(error.kind(), ErrorKind::TimedOut | ErrorKind::Interrupted) => {
                Ok(Vec::new())
            }
            Err(error) => Err(lost(error)),
        }
    }
}
