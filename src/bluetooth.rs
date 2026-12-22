//! Bluetooth Low Energy connection to a printer.
//!
//! The printer speaks the same protocol as over USB, through one characteristic
//! that takes writes and sends its replies as notifications. No pairing is needed.
//! Printers are told apart by the name they advertise, such as B1-A123456789.

use std::collections::BTreeMap;
use std::fs::{File, TryLockError};
use std::path::Path;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::sleep;
use std::time::{Duration, Instant};

use btleplug::api::{
    Central, CentralEvent, CentralState, Characteristic, Manager as _, Peripheral as _, ScanFilter,
    WriteType,
};
use btleplug::platform::{Adapter, Manager, Peripheral, PeripheralId};
use futures_util::StreamExt;
use tokio::runtime::Runtime;
use tokio::time::{Instant as TokioInstant, sleep_until, timeout, timeout_at};

use crate::error::Kind;
use crate::printer::{Transport, check_stop};
use crate::{Error, Result, store};

const CHARACTERISTIC: &str = "bef8d6c9-9c21-4c9e-b632-bd58c1009f9f";
const NAME_PREFIX: &str = "B1-";

const SCAN_TIMEOUT: Duration = Duration::from_secs(8);
/// Keep looking this long after the first printer, for others.
const SCAN_EXTRA: Duration = Duration::from_millis(1500);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_ATTEMPTS: usize = 3;
const CONNECT_PAUSE: Duration = Duration::from_millis(500);
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
/// The pace niimbluelib uses.
const WRITE_INTERVAL: Duration = Duration::from_millis(10);
/// Most writes are not acknowledged, which is fast but lets data pile up on this
/// side. An acknowledged one now and then waits until the printer has caught up.
const ACKNOWLEDGE_EVERY: usize = 16;
/// Bytes that every write carries on top of its data.
const WRITE_OVERHEAD: u16 = 3;

/// Return the names of the printers in range.
pub fn find_names(lock_timeout: Duration) -> Result<Vec<String>> {
    let _lock = Lock::acquire(lock_timeout)?;
    let found = runtime()?.block_on(async { scan(&adapter().await?, None).await })?;
    let mut names: Vec<_> = found.into_iter().map(|(name, _)| name).collect();
    names.sort();
    Ok(names)
}

/// The error for when there is more than one printer to choose from.
pub fn several_found(ports: &[String]) -> Error {
    let ports = ports.join(", ");
    let message = format!("Several printers found ({ports}). Choose one with --printer.");
    Error::new(Kind::PrinterNotFound, message)
}

fn runtime() -> Result<Runtime> {
    let mut builder = tokio::runtime::Builder::new_multi_thread();
    builder.worker_threads(1).enable_all().build().map_err(|error| Error::other(error.to_string()))
}

/// Something that happens on the radio while connected.
enum Event {
    Data(Vec<u8>),
    Lost,
}

pub struct BluetoothTransport {
    pub name: String,
    device: Peripheral,
    // Windows only reports a lost connection for as long as this is kept.
    _adapter: Adapter,
    channel: Characteristic,
    events: Receiver<Event>,
    lost: bool,
    writes: usize,
    next_write: TokioInstant,
    // Bluetooth runs in the background here, so that the rest of the program can
    // use the same blocking calls as for USB. Released in this order.
    runtime: Runtime,
    _lock: Lock,
}

impl BluetoothTransport {
    /// Connect to the printer with this name or address, or to the only one.
    pub fn connect(wanted: Option<&str>, lock_timeout: Duration) -> Result<Self> {
        let lock = Lock::acquire(lock_timeout)?;
        let runtime = runtime()?;
        let (sender, events) = channel();
        let (name, adapter, device, channel) = runtime.block_on(async {
            let adapter = adapter().await?;
            let (name, mut device) = choose(scan(&adapter, wanted).await?, wanted)?;
            let mut attempt = 1;
            loop {
                match open(&adapter, &device, &name, &sender).await {
                    Ok(channel) => return Ok((name, adapter, device, channel)),
                    Err(error) => {
                        disconnect(&device).await;
                        // Radio links often fail at first and work a moment later.
                        if attempt == CONNECT_ATTEMPTS {
                            return Err(error);
                        }
                    }
                }
                check_stop()?;
                attempt += 1;
                tokio::time::sleep(CONNECT_PAUSE).await;
                if cfg!(target_os = "macos") {
                    // A device that was disconnected has to be found again there.
                    device = choose(scan(&adapter, Some(&name)).await?, Some(&name))?.1;
                }
            }
        })?;
        Ok(Self {
            name,
            device,
            _adapter: adapter,
            channel,
            events,
            lost: false,
            writes: 0,
            next_write: TokioInstant::now(),
            runtime,
            _lock: lock,
        })
    }

    fn take(&mut self, event: Event, data: &mut Vec<u8>) {
        match event {
            Event::Data(bytes) => data.extend(bytes),
            Event::Lost => self.lost = true,
        }
    }
}

fn connection_lost() -> Error {
    Error::communication("Lost the Bluetooth connection to the printer.")
}

impl Transport for BluetoothTransport {
    fn write(&mut self, data: &[u8]) -> Result<()> {
        if self.lost {
            return Err(connection_lost());
        }
        let size = usize::from(self.device.mtu().saturating_sub(WRITE_OVERHEAD)).max(1);
        let deadline = TokioInstant::now() + WRITE_TIMEOUT;
        for part in data.chunks(size) {
            self.writes += 1;
            let kind = write_type(self.writes);
            self.runtime.block_on(async {
                sleep_until(self.next_write).await;
                let write = self.device.write(&self.channel, part, kind);
                timeout_at(deadline, write).await.map_err(|_| no_answer())?.map_err(problem)
            })?;
            self.next_write = TokioInstant::now() + WRITE_INTERVAL;
        }
        Ok(())
    }

    fn read(&mut self, timeout: Duration) -> Result<Vec<u8>> {
        let mut data = Vec::new();
        match self.events.recv_timeout(timeout) {
            Ok(event) => self.take(event, &mut data),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => self.lost = true,
        }
        while let Ok(event) = self.events.try_recv() {
            self.take(event, &mut data);
        }
        if self.lost && data.is_empty() {
            return Err(connection_lost());
        }
        Ok(data)
    }
}

impl Drop for BluetoothTransport {
    fn drop(&mut self) {
        self.runtime.block_on(disconnect(&self.device));
    }
}

fn write_type(number: usize) -> WriteType {
    if number.is_multiple_of(ACKNOWLEDGE_EVERY) {
        WriteType::WithResponse
    } else {
        WriteType::WithoutResponse
    }
}

async fn disconnect(device: &Peripheral) {
    // Errors do not matter, the connection is gone either way.
    let _ = timeout(CONNECT_TIMEOUT, device.disconnect()).await;
}

/// Connect once, and pass on what the printer sends from then on.
async fn open(
    adapter: &Adapter,
    device: &Peripheral,
    name: &str,
    sender: &Sender<Event>,
) -> Result<Characteristic> {
    let connect = async {
        device.connect().await?;
        device.discover_services().await
    };
    timeout(CONNECT_TIMEOUT, connect).await.map_err(|_| no_answer())?.map_err(problem)?;
    let channel = device
        .characteristics()
        .into_iter()
        .find(|channel| channel.uuid.to_string() == CHARACTERISTIC)
        .ok_or_else(|| {
            Error::communication(format!("{name} does not offer the Niimbot print service."))
        })?;
    let mut changes = adapter.events().await.map_err(problem)?;
    let mut notifications = device.notifications().await.map_err(problem)?;
    timeout(CONNECT_TIMEOUT, device.subscribe(&channel))
        .await
        .map_err(|_| no_answer())?
        .map_err(problem)?;
    let (id, data, lost) = (device.id(), sender.clone(), sender.clone());
    tokio::spawn(async move {
        while let Some(notification) = notifications.next().await {
            if data.send(Event::Data(notification.value)).is_err() {
                return;
            }
        }
    });
    tokio::spawn(async move {
        while let Some(event) = changes.next().await {
            if matches!(event, CentralEvent::DeviceDisconnected(gone) if gone == id) {
                let _ = lost.send(Event::Lost);
                return;
            }
        }
    });
    Ok(channel)
}

async fn adapter() -> Result<Adapter> {
    let unavailable = || {
        let hint = if cfg!(target_os = "macos") {
            " Also check System Settings > Privacy & Security > Bluetooth."
        } else {
            ""
        };
        let message = format!("Bluetooth is switched off or not available.{hint}");
        Error::new(Kind::BluetoothUnavailable, message)
    };
    let manager = Manager::new().await.map_err(|_| unavailable())?;
    let adapters = manager.adapters().await.map_err(|_| unavailable())?;
    // Some systems need a moment before they know, or ask for permission first.
    let patience = if cfg!(target_os = "macos") { 20 } else { 3 };
    let deadline = Instant::now() + Duration::from_secs(patience);
    loop {
        let mut undecided = false;
        for adapter in &adapters {
            match adapter.adapter_state().await {
                Ok(CentralState::PoweredOn) => return Ok(adapter.clone()),
                Ok(CentralState::Unknown) => undecided = true,
                _ => {}
            }
        }
        if !undecided || Instant::now() >= deadline {
            return Err(unavailable());
        }
        check_stop()?;
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Look for one printer by name or address, or for all of them.
async fn scan(adapter: &Adapter, wanted: Option<&str>) -> Result<Vec<(String, Peripheral)>> {
    let mut events = adapter.events().await.map_err(problem)?;
    adapter.start_scan(ScanFilter::default()).await.map_err(problem)?;
    let mut found = BTreeMap::new();
    let mut deadline = TokioInstant::now() + SCAN_TIMEOUT;
    let result = loop {
        if let Err(error) = check_stop() {
            break Err(error);
        }
        let wake = deadline.min(TokioInstant::now() + Duration::from_millis(100));
        match timeout_at(wake, events.next()).await {
            Ok(Some(event)) => {
                let Some(id) = seen(event) else { continue };
                if found.contains_key(&id) {
                    continue;
                }
                let Ok(device) = adapter.peripheral(&id).await else { continue };
                let Some(name) = matching_name(&device, wanted).await else { continue };
                if found.is_empty() {
                    deadline = TokioInstant::now() + SCAN_EXTRA;
                }
                found.insert(id, (name, device));
                if wanted.is_some() {
                    break Ok(());
                }
            }
            Ok(None) => break Ok(()),
            Err(_) if TokioInstant::now() >= deadline => break Ok(()),
            Err(_) => {}
        }
    };
    let _ = adapter.stop_scan().await;
    result?;
    Ok(found.into_values().collect())
}

/// The device that an event says something new about.
fn seen(event: CentralEvent) -> Option<PeripheralId> {
    match event {
        CentralEvent::DeviceDiscovered(id)
        | CentralEvent::DeviceUpdated(id)
        | CentralEvent::ManufacturerDataAdvertisement { id, .. }
        | CentralEvent::ServiceDataAdvertisement { id, .. }
        | CentralEvent::ServicesAdvertisement { id, .. }
        | CentralEvent::RssiUpdate { id, .. } => Some(id),
        _ => None,
    }
}

async fn matching_name(device: &Peripheral, wanted: Option<&str>) -> Option<String> {
    let properties = device.properties().await.ok()??;
    // Linux also lists devices from earlier. Only those in range have a signal, or
    // are still connected because a program was cut off. Elsewhere all are in range,
    // and macOS gives no signal for devices that advertise only a name.
    if cfg!(target_os = "linux")
        && properties.rssi.is_none()
        && !device.is_connected().await.unwrap_or(false)
    {
        return None;
    }
    let name = properties.local_name.unwrap_or_default();
    let addresses = [device.address().to_string(), device.id().to_string()];
    is_match(&name, &addresses, wanted).then(|| match name.as_str() {
        "" => addresses[0].clone(),
        _ => name,
    })
}

fn is_match(name: &str, addresses: &[String], wanted: Option<&str>) -> bool {
    match wanted {
        Some(wanted) => {
            let same = |text: &str| text.to_lowercase() == wanted.to_lowercase();
            same(name) || addresses.iter().any(|address| same(address))
        }
        None => name.starts_with(NAME_PREFIX),
    }
}

fn choose<T>(mut found: Vec<(String, T)>, wanted: Option<&str>) -> Result<(String, T)> {
    if found.len() > 1 {
        let mut ports: Vec<_> = found.iter().map(|(name, _)| format!("bt:{name}")).collect();
        ports.sort();
        return Err(several_found(&ports));
    }
    found.pop().ok_or_else(|| {
        let subject = match wanted {
            Some(wanted) => format!("The printer {wanted} was not found"),
            None => "No Niimbot printer found".into(),
        };
        let hint = "Is it switched on, and not connected to a phone?";
        Error::new(Kind::PrinterNotFound, format!("{subject} over Bluetooth. {hint}"))
    })
}

fn problem(error: btleplug::Error) -> Error {
    match error {
        btleplug::Error::NotConnected => connection_lost(),
        error if error.to_string().contains("Not connected") => connection_lost(),
        error => Error::communication(format!("Bluetooth problem: {error}")),
    }
}

fn no_answer() -> Error {
    Error::communication("The printer did not answer over Bluetooth in time.")
}

/// Makes programs take turns, like the lock on a serial port does.
///
/// Without it a second program would share the connection of the first, mix up
/// its replies and cut it off when done.
struct Lock(#[allow(dead_code)] File);

impl Lock {
    fn acquire(timeout: Duration) -> Result<Self> {
        Self::acquire_in(&store::config_dir(), timeout)
    }

    fn acquire_in(folder: &Path, timeout: Duration) -> Result<Self> {
        let path = folder.join(".bluetooth.lock");
        // Windows does not lock files that are opened only for adding to them.
        let file = std::fs::create_dir_all(folder)
            .and_then(|()| File::options().create(true).read(true).append(true).open(&path))
            .map_err(|error| Error::file(&path, error))?;
        let deadline = Instant::now() + timeout;
        while let Err(error) = file.try_lock() {
            if let TryLockError::Error(error) = error {
                return Err(Error::file(&path, error));
            }
            if Instant::now() >= deadline {
                let message = "The printer is in use by another program.";
                return Err(Error::new(Kind::PrinterBusy, message));
            }
            check_stop()?;
            sleep(Duration::from_millis(100));
        }
        Ok(Self(file))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ways_to_choose_the_printer() {
        let address = ["AA:00:00:00:00:02".to_owned()];
        for wanted in [None, Some("b1-a1"), Some("aa:00:00:00:00:02")] {
            assert!(is_match("B1-A1", &address, wanted));
            assert!(!is_match("Hue Lamp", &[], wanted));
            assert!(!is_match("", &[], wanted));
        }
    }

    #[test]
    fn there_has_to_be_exactly_one() {
        let found = |names: &[&str]| names.iter().map(|name| (name.to_string(), ())).collect();
        assert_eq!(choose(found(&["B1-A1"]), None).unwrap().0, "B1-A1");
        let error = choose(found(&["B1-B2", "B1-A1"]), None).unwrap_err().to_string();
        assert!(error.contains("bt:B1-A1, bt:B1-B2"), "{error}");
        let error = choose(found(&[]), Some("B1-X")).unwrap_err().to_string();
        assert!(error.contains("B1-X was not found"), "{error}");
    }

    #[test]
    fn programs_take_turns() {
        let folder = tempfile::tempdir().unwrap();
        let first = Lock::acquire_in(folder.path(), Duration::ZERO).unwrap();
        let second = Lock::acquire_in(folder.path(), Duration::ZERO).err().unwrap();
        assert_eq!(second.kind, Kind::PrinterBusy);
        drop(first);
        Lock::acquire_in(folder.path(), Duration::ZERO).unwrap();
    }

    #[test]
    fn some_writes_are_acknowledged() {
        let acknowledged = |n: &usize| write_type(*n) == WriteType::WithResponse;
        assert_eq!((1..50).filter(acknowledged).collect::<Vec<_>>(), [16, 32, 48]);
    }
}
