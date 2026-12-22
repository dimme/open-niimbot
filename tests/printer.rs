//! Print jobs, against the simulated printer.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use open_niimbot::Result;
use open_niimbot::error::Kind;
use open_niimbot::printer::{Job, Printer, Transport};
use open_niimbot::protocol::cmd;
use open_niimbot::render::Bitmap;
use open_niimbot::simulator::SimulatedPrinter;

type Device = Arc<Mutex<SimulatedPrinter>>;

fn pattern(width: u32) -> Bitmap {
    let mut image = Bitmap::new(width, 240);
    image.fill(10, 10, 190, 50);
    for x in 0..width as i32 {
        image.set(x, 100 + x * 100 / width as i32);
    }
    for (x, y) in [(width as i32 - 1, 0), (0, 239), (5, 90), (width as i32 - 1, 90)] {
        image.set(x, y);
    }
    image
}

fn connect() -> (Device, Printer) {
    let device = Device::default();
    let printer = Printer::new(Box::new(device.clone()), "").unwrap();
    (device, printer)
}

fn print(printer: &mut Printer, images: &[Bitmap], copies: usize) -> Result<()> {
    printer.print_pages(images, Job { copies, ..Job::default() }, &mut |_, _| {})
}

#[test]
fn printed_dots_equal_the_image() {
    for width in [384, 320, 317] {
        let (device, mut printer) = connect();
        print(&mut printer, &[pattern(width)], 3).unwrap();
        let device = device.lock().unwrap();
        assert_eq!(device.copies, [3]);
        assert_eq!(device.pages[0].columns(0, width), pattern(width));
        assert_eq!(device.pages[0].width % 8, 0);
    }
}

#[test]
fn wide_labels_lose_the_same_on_both_sides() {
    let (device, mut printer) = connect();
    print(&mut printer, &[pattern(400)], 1).unwrap();
    assert_eq!(device.lock().unwrap().pages[0], pattern(400).columns(8, 384));
}

#[test]
fn several_pages_and_progress() {
    let (device, mut printer) = connect();
    let mut seen = Vec::new();
    let job = Job { copies: 2, ..Job::default() };
    let images = [pattern(384), pattern(384)];
    printer.print_pages(&images, job, &mut |done, total| seen.push((done, total))).unwrap();
    let device = device.lock().unwrap();
    assert_eq!(device.copies, [2, 2]);
    assert_eq!(seen, [(1, 4), (2, 4), (3, 4), (4, 4)]);
    assert_eq!(device.commands.last(), Some(&cmd::PRINT_END));
}

#[test]
fn status() {
    let status = connect().1.status().unwrap();
    assert_eq!((status.firmware.as_str(), status.battery), ("6.19", Some(100)));
    assert_eq!((status.roll_total, status.roll_used), (Some(96), Some(5)));
    assert_eq!((status.lid_closed, status.labels_loaded), (Some(true), Some(true)));
}

#[test]
fn switched_off_printer_is_recognised() {
    let device = Device::default();
    device.lock().unwrap().switched_off = true;
    let error = Printer::new(Box::new(device), "").err().unwrap();
    assert_eq!(error.kind, Kind::PrinterOff);
}

#[test]
fn nothing_is_sent_when_the_printer_is_not_ready() {
    for (lid_open, message) in [(true, "lid"), (false, "no labels")] {
        let (device, mut printer) = connect();
        {
            let mut device = device.lock().unwrap();
            (device.lid_open, device.no_labels) = (lid_open, !lid_open);
        }
        let error = print(&mut printer, &[pattern(384)], 1).unwrap_err();
        assert!(error.kind == Kind::PrinterFault && error.to_string().contains(message));
        assert!(!device.lock().unwrap().commands.contains(&cmd::PRINT_START));
    }
}

#[test]
fn fault_while_printing_ends_the_job() {
    let (device, mut printer) = connect();
    device.lock().unwrap().fault_after = Some(1);
    let error = print(&mut printer, &[pattern(384)], 3).unwrap_err();
    assert!(error.to_string().contains("no labels"), "{error}");
    assert_eq!(device.lock().unwrap().commands.last(), Some(&cmd::PRINT_END));
}

#[test]
fn job_limits() {
    let (_, mut printer) = connect();
    for job in [
        Job { copies: 0, ..Job::default() },
        Job { copies: 501, ..Job::default() },
        Job { density: 6, ..Job::default() },
    ] {
        let error = printer.print_pages(&[pattern(384)], job, &mut |_, _| {}).unwrap_err();
        assert_eq!(error.kind, Kind::Label);
    }
}

#[test]
fn silent_device() {
    struct Silent;
    impl Transport for Silent {
        fn write(&mut self, _: &[u8]) -> Result<()> {
            Ok(())
        }
        fn read(&mut self, timeout: Duration) -> Result<Vec<u8>> {
            std::thread::sleep(timeout);
            Ok(Vec::new())
        }
    }
    let error = Printer::new(Box::new(Silent), "").err().unwrap();
    assert!(error.to_string().contains("does not respond"), "{error}");
}

/// The simulated printer behind a real serial device.
#[cfg(target_os = "linux")]
#[test]
fn printing_and_locking_over_a_serial_port() {
    use open_niimbot::printer::open_printer;
    use serialport::{SerialPort, TTYPort};
    use std::io::{Read, Write};
    use std::sync::atomic::{AtomicBool, Ordering};

    let (mut master, slave) = TTYPort::pair().unwrap();
    let port = slave.name().unwrap();
    drop(slave); // it would keep the port locked
    let (device, done) = (Device::default(), AtomicBool::new(false));
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut device = device.clone();
            master.set_timeout(Duration::from_millis(20)).unwrap();
            let mut data = [0; 4096];
            while !done.load(Ordering::Relaxed) {
                if let Ok(size) = master.read(&mut data) {
                    device.write(&data[..size]).unwrap();
                    let reply = device.read(Duration::ZERO).unwrap();
                    master.write_all(&reply).unwrap();
                } else {
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        });
        let used = (|| {
            let mut printer = open_printer(Some(&port), Duration::ZERO)?;
            print(&mut printer, &[pattern(384)], 1)?;
            let busy = open_printer(Some(&port), Duration::from_millis(200)).err();
            drop(printer);
            let model = open_printer(Some(&port), Duration::ZERO)?.status()?.model;
            Ok::<_, open_niimbot::Error>((busy.map(|error| error.kind), model))
        })();
        done.store(true, Ordering::Relaxed);
        assert_eq!(used.unwrap(), (Some(Kind::PrinterBusy), "B1".into()));
    });
    assert_eq!(device.lock().unwrap().pages, [pattern(384)]);
}

#[test]
fn missing_ports_are_reported() {
    let error = open_niimbot::printer::open_printer(Some("/dev/no-such-port"), Duration::ZERO);
    assert_eq!(error.err().unwrap().kind, Kind::PrinterNotFound);
}
