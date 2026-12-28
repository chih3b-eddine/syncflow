//! The computer's end of the cable.
//!
//! A phone plugged in (charging or file transfer) is asked to restart its USB
//! connection in Android's accessory mode, which needs no developer options.
//! It then offers to open SyncFlow, and the two talk over two bulk endpoints.

use std::collections::HashSet;
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use nusb::io::{EndpointRead, EndpointWrite};
use nusb::transfer::{Bulk, ControlIn, ControlOut, ControlType, Direction, In, Out, Recipient};
use nusb::{DeviceInfo, MaybeFuture};

use crate::usb::Link;

/// Google's identifiers for a phone in accessory mode, with and without adb.
const ACCESSORY_VENDOR: u16 = 0x18d1;
const ACCESSORY_PRODUCTS: [u16; 2] = [0x2d00, 0x2d01];
/// Makers of Android phones. Other devices are left alone.
const PHONE_VENDORS: [u16; 14] = [
    0x04e8, // Samsung
    0x18d1, // Google
    0x2717, // Xiaomi
    0x2a70, // OnePlus
    0x22d9, // Oppo, Realme
    0x2d95, // Vivo
    0x12d1, // Huawei
    0x339b, // Honor
    0x22b8, // Motorola
    0x0fce, // Sony
    0x1004, // LG
    0x0bb4, // HTC
    0x0b05, // Asus
    0x2970, // Nothing
];
/// Must match the Android app's `accessory_filter.xml`.
const IDENTITY: [&str; 6] = [
    "SyncFlow",
    "SyncFlow",
    "Sync over a USB cable",
    "1",
    "https://github.com/chih3b-eddine/syncflow",
    "1",
];
const CONTROL_TIMEOUT: Duration = Duration::from_millis(500);
const BUFFER: usize = 16384;

/// What is at the other end of the cables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phone {
    None,
    /// A phone is there; SyncFlow on it has not answered yet.
    Waiting,
    Connected,
}

#[derive(Default)]
struct Host {
    link: Option<Arc<Link>>,
    /// Devices already asked to switch, so that none is asked twice.
    asked: HashSet<(String, u8)>,
}

static HOST: Mutex<Option<Host>> = Mutex::new(None);

/// Look for a phone and keep a tunnel to it. Call every few seconds.
/// `server_port` is this computer's own server.
pub fn poll(server_port: u16) -> Phone {
    let mut guard = HOST.lock().unwrap_or_else(PoisonError::into_inner);
    let host = guard.get_or_insert_with(Host::default);
    if let Some(link) = &host.link {
        if link.is_connected() {
            return Phone::Connected;
        }
        if link.is_open() {
            return Phone::Waiting;
        }
        host.link = None;
    }
    let Ok(devices) = nusb::list_devices().wait() else {
        return Phone::None;
    };
    let devices: Vec<DeviceInfo> = devices.collect();
    let key = |device: &DeviceInfo| (device.bus_id().to_string(), device.device_address());
    let present: HashSet<_> = devices.iter().map(key).collect();
    host.asked.retain(|device| present.contains(device));

    if let Some(device) = devices.iter().find(|device| is_accessory(device)) {
        host.link = connect(device, server_port).ok();
        return Phone::Waiting;
    }
    let mut found = Phone::None;
    for device in devices.iter().filter(|device| is_phone(device)) {
        if host.asked.insert(key(device)) && switch_to_accessory(device).is_ok() {
            found = Phone::Waiting;
        }
    }
    found
}

fn is_accessory(device: &DeviceInfo) -> bool {
    device.vendor_id() == ACCESSORY_VENDOR && ACCESSORY_PRODUCTS.contains(&device.product_id())
}

fn is_phone(device: &DeviceInfo) -> bool {
    // Phone makers sell drives too (class 8): never touch those.
    PHONE_VENDORS.contains(&device.vendor_id())
        && device.interfaces().all(|interface| interface.class() != 8)
        // File transfer is "still image" (6) or a vendor's own (255).
        && device
            .interfaces()
            .any(|interface| matches!(interface.class(), 6 | 0xff))
}

fn other(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(error.to_string())
}

/// Android Open Accessory: ask for the protocol version, say who we are, and
/// ask the phone to reconnect as an accessory.
fn switch_to_accessory(info: &DeviceInfo) -> io::Result<()> {
    let device = info.open().wait().map_err(other)?;
    let version = device
        .control_in(
            ControlIn {
                control_type: ControlType::Vendor,
                recipient: Recipient::Device,
                request: 51,
                value: 0,
                index: 0,
                length: 2,
            },
            CONTROL_TIMEOUT,
        )
        .wait()
        .map_err(other)?;
    if version.first().copied().unwrap_or(0) == 0 {
        return Err(other("this device has no accessory mode"));
    }
    let send = |request: u8, index: u16, data: &[u8]| {
        device
            .control_out(
                ControlOut {
                    control_type: ControlType::Vendor,
                    recipient: Recipient::Device,
                    request,
                    value: 0,
                    index,
                    data,
                },
                CONTROL_TIMEOUT,
            )
            .wait()
            .map_err(other)
    };
    for (index, text) in IDENTITY.iter().enumerate() {
        let mut bytes = text.as_bytes().to_vec();
        bytes.push(0);
        send(52, index as u16, &bytes)?;
    }
    send(53, 0, &[])
}

/// Reads that give up now and then, to notice that the tunnel was closed.
struct Reading {
    endpoint: EndpointRead<Bulk>,
    stop: Arc<AtomicBool>,
}

impl Read for Reading {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            match self.endpoint.read(buffer) {
                Err(err) if err.kind() == io::ErrorKind::TimedOut => {
                    if self.stop.load(Ordering::SeqCst) {
                        return Err(err);
                    }
                }
                other => return other,
            }
        }
    }
}

struct Writing {
    endpoint: EndpointWrite<Bulk>,
    stop: Arc<AtomicBool>,
}

impl Write for Writing {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.endpoint.write(buffer)
    }

    /// Ends the transfer, so that the phone's read returns.
    fn flush(&mut self) -> io::Result<()> {
        self.endpoint.flush_end()
    }
}

/// The writer goes away with the link: that ends the reader too.
impl Drop for Writing {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

fn connect(info: &DeviceInfo, server_port: u16) -> io::Result<Arc<Link>> {
    let device = info.open().wait().map_err(other)?;
    // macOS may leave a vendor's own device unconfigured.
    if device.active_configuration().is_err() {
        device.set_configuration(1).wait().map_err(other)?;
    }
    let interface = device.claim_interface(0).wait().map_err(other)?;
    let (mut input, mut output) = (None, None);
    if let Some(descriptor) = interface.descriptor() {
        for endpoint in descriptor.endpoints() {
            match endpoint.direction() {
                Direction::In => input = Some(endpoint.address()),
                Direction::Out => output = Some(endpoint.address()),
            }
        }
    }
    let (Some(input), Some(output)) = (input, output) else {
        return Err(other("the accessory has no data endpoints"));
    };
    let stop = Arc::new(AtomicBool::new(false));
    let reader = Reading {
        endpoint: interface
            .endpoint::<Bulk, In>(input)
            .map_err(other)?
            .reader(BUFFER)
            .with_read_timeout(Duration::from_secs(1)),
        stop: stop.clone(),
    };
    let writer = Writing {
        endpoint: interface
            .endpoint::<Bulk, Out>(output)
            .map_err(other)?
            .writer(BUFFER)
            .with_write_timeout(Duration::from_secs(10)),
        stop,
    };
    Link::start(reader, writer, server_port, 1)
}
