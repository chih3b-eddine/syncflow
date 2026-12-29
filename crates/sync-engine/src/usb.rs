//! Carries TCP connections over one USB byte stream, so the peer protocol works unchanged.
//! Frames are `"SF"`, a kind, a stream number, a length, then the bytes.
//! A stream waits for an ACK after [`WINDOW`] bytes, so a slow one cannot block the others.

use std::collections::{HashMap, HashSet};
use std::io::{self, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;

const HELLO: u8 = 1;
const HELLO_ACK: u8 = 2;
const OPEN: u8 = 3;
const DATA: u8 = 4;
const CLOSE: u8 = 5;
const ACK: u8 = 6;

const HEADER: usize = 9;
/// Android's accessory driver moves at most this much at a time.
const TRANSFER: usize = 16384;
const PAYLOAD: usize = 16000;
const PACKET: usize = 512;
const WINDOW: usize = 256 * 1024;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How much more a stream may send.
struct Credit {
    left: Mutex<(usize, bool)>,
    changed: Condvar,
}

impl Credit {
    fn new() -> Self {
        Credit {
            left: Mutex::new((WINDOW, false)),
            changed: Condvar::new(),
        }
    }

    /// Wait until `count` bytes may be sent; false if the stream has ended.
    fn take(&self, count: usize) -> bool {
        let mut left = lock(&self.left);
        while left.0 < count && !left.1 {
            left = self
                .changed
                .wait(left)
                .unwrap_or_else(PoisonError::into_inner);
        }
        if left.1 {
            return false;
        }
        left.0 -= count;
        true
    }

    fn give(&self, count: usize) {
        lock(&self.left).0 += count;
        self.changed.notify_all();
    }

    fn end(&self) {
        lock(&self.left).1 = true;
        self.changed.notify_all();
    }
}

struct Stream {
    /// Bytes from the other end, on their way to the local socket.
    inbound: Sender<Vec<u8>>,
    socket: Option<TcpStream>,
    credit: Arc<Credit>,
}

/// One end of a cable.
pub struct Link {
    writer: Mutex<Box<dyn Write + Send>>,
    streams: Mutex<HashMap<u32, Stream>>,
    /// The next stream this end opens. The two ends use odd and even numbers.
    next: AtomicU32,
    closed: AtomicBool,
    peer_seen: AtomicBool,
    /// This device's own server.
    server_port: u16,
    /// Where connections to the other device are made.
    port: u16,
}

static LINKS: Mutex<Vec<Arc<Link>>> = Mutex::new(Vec::new());
/// Partners last reached through a cable.
static ON_USB: Mutex<Option<HashSet<String>>> = Mutex::new(None);

/// The loopback ports that lead to a device at the other end of a cable.
pub fn ports() -> Vec<u16> {
    lock(&LINKS)
        .iter()
        .filter(|link| link.is_connected())
        .map(|link| link.port)
        .collect()
}

pub(crate) fn note_route(partner_id: &str, over_usb: bool) {
    let mut set = lock(&ON_USB);
    let set = set.get_or_insert_with(HashSet::new);
    if over_usb {
        set.insert(partner_id.to_string());
    } else {
        set.remove(partner_id);
    }
}

/// Whether this partner was last reached through a cable that is still there.
pub fn is_on_usb(partner_id: &str) -> bool {
    !ports().is_empty()
        && lock(&ON_USB)
            .as_ref()
            .is_some_and(|set| set.contains(partner_id))
}

impl Link {
    /// Run a tunnel over `reader` and `writer`, which lead to the other device.
    /// `first_stream` is 1 at one end of a cable and 2 at the other.
    pub fn start(
        reader: impl Read + Send + 'static,
        writer: impl Write + Send + 'static,
        server_port: u16,
        first_stream: u32,
    ) -> io::Result<Arc<Link>> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let link = Arc::new(Link {
            writer: Mutex::new(Box::new(writer)),
            streams: Mutex::new(HashMap::new()),
            next: AtomicU32::new(first_stream),
            closed: AtomicBool::new(false),
            peer_seen: AtomicBool::new(false),
            server_port,
            port: listener.local_addr()?.port(),
        });
        lock(&LINKS).push(link.clone());

        let accepting = link.clone();
        thread::spawn(move || accepting.accept(listener));
        let reading = link.clone();
        thread::spawn(move || {
            // A large buffer: a USB read must have room for a whole transfer.
            reading.read(BufReader::with_capacity(TRANSFER, reader));
            reading.close();
        });
        let greeting = link.clone();
        thread::spawn(move || greeting.send(HELLO, 0, &[]));
        Ok(link)
    }

    /// The loopback port that leads to the other device.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// The cable is there, whether or not the other app has answered yet.
    pub fn is_open(&self) -> bool {
        !self.closed.load(Ordering::SeqCst)
    }

    /// The other app is there and listening.
    pub fn is_connected(&self) -> bool {
        self.is_open() && self.peer_seen.load(Ordering::SeqCst)
    }

    pub fn close(&self) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        self.close_streams();
        // Let go of the cable. A write under way has to finish or fail first.
        if let Some(link) = lock(&LINKS).iter().find(|link| link.port == self.port) {
            let link = link.clone();
            thread::spawn(move || *lock(&link.writer) = Box::new(io::sink()));
        }
        // Wake the thread waiting for connections, so that it ends.
        let _ = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port));
        lock(&LINKS).retain(|link| link.port != self.port);
    }

    fn close_streams(&self) {
        for (_, stream) in lock(&self.streams).drain() {
            stream.credit.end();
            if let Some(socket) = stream.socket {
                let _ = socket.shutdown(Shutdown::Both);
            }
        }
    }

    fn send(&self, kind: u8, id: u32, payload: &[u8]) {
        let mut frame = Vec::with_capacity(HEADER + payload.len());
        frame.extend_from_slice(b"SF");
        frame.push(kind);
        frame.extend_from_slice(&id.to_le_bytes());
        frame.extend_from_slice(&(payload.len() as u16).to_le_bytes());
        frame.extend_from_slice(payload);
        // A transfer that fills its last packet would leave the other end
        // waiting for more, so such a frame goes in two pieces.
        let split = if frame.len() % PACKET == 0 {
            frame.len() - 1
        } else {
            frame.len()
        };
        let (first, rest) = frame.split_at(split);
        let mut writer = lock(&self.writer);
        let mut write = |piece: &[u8]| writer.write_all(piece).and_then(|()| writer.flush());
        let written =
            write(first).and_then(|()| if rest.is_empty() { Ok(()) } else { write(rest) });
        drop(writer);
        if written.is_err() {
            self.close();
        }
    }

    fn accept(self: Arc<Self>, listener: TcpListener) {
        for socket in listener.incoming() {
            if !self.is_open() {
                return;
            }
            let Ok(socket) = socket else { continue };
            if !self.is_connected() {
                continue; // Dropped: there is nobody to carry it to.
            }
            let id = self.next.fetch_add(2, Ordering::SeqCst);
            let (inbound, received) = channel();
            let credit = self.register(id, inbound);
            self.send(OPEN, id, &[]);
            let link = self.clone();
            thread::spawn(move || link.carry(id, socket, received, credit));
        }
    }

    fn register(&self, id: u32, inbound: Sender<Vec<u8>>) -> Arc<Credit> {
        let credit = Arc::new(Credit::new());
        let stream = Stream {
            inbound,
            socket: None,
            credit: credit.clone(),
        };
        lock(&self.streams).insert(id, stream);
        credit
    }

    fn forget(&self, id: u32) {
        if let Some(stream) = lock(&self.streams).remove(&id) {
            stream.credit.end();
        }
    }

    /// Move bytes both ways between `socket` and stream `id`.
    fn carry(
        self: Arc<Self>,
        id: u32,
        mut socket: TcpStream,
        received: Receiver<Vec<u8>>,
        credit: Arc<Credit>,
    ) {
        let (Ok(mut into), Ok(handle)) = (socket.try_clone(), socket.try_clone()) else {
            self.forget(id);
            self.send(CLOSE, id, &[]);
            return;
        };
        if let Some(stream) = lock(&self.streams).get_mut(&id) {
            stream.socket = Some(handle);
        }
        let link = self.clone();
        thread::spawn(move || {
            // Ends once the stream is forgotten and what arrived is written.
            for data in received {
                if into.write_all(&data).is_err() {
                    break;
                }
                link.send(ACK, id, &(data.len() as u32).to_le_bytes());
            }
            let _ = into.shutdown(Shutdown::Both);
        });
        let mut buffer = vec![0; PAYLOAD];
        while let Ok(count) = socket.read(&mut buffer) {
            if count == 0 || !credit.take(count) {
                break;
            }
            self.send(DATA, id, &buffer[..count]);
        }
        self.forget(id);
        self.send(CLOSE, id, &[]);
    }

    /// Act on what arrives, until the cable fails.
    fn read(self: &Arc<Self>, mut reader: impl Read) {
        let mut header = [0; HEADER];
        loop {
            if reader.read_exact(&mut header).is_err() {
                return;
            }
            // After an app restarts, half a frame may be waiting: skip to the
            // next one.
            while header[..2] != *b"SF" {
                header.rotate_left(1);
                if reader.read_exact(&mut header[HEADER - 1..]).is_err() {
                    return;
                }
            }
            let id = u32::from_le_bytes([header[3], header[4], header[5], header[6]]);
            let length = usize::from(u16::from_le_bytes([header[7], header[8]]));
            if length > PAYLOAD {
                continue;
            }
            let mut payload = vec![0; length];
            if reader.read_exact(&mut payload).is_err() || !self.is_open() {
                return;
            }
            match header[2] {
                HELLO => {
                    // The other app started afresh.
                    self.close_streams();
                    self.peer_seen.store(true, Ordering::SeqCst);
                    let link = self.clone();
                    thread::spawn(move || link.send(HELLO_ACK, 0, &[]));
                }
                HELLO_ACK => self.peer_seen.store(true, Ordering::SeqCst),
                OPEN => {
                    let (inbound, received) = channel();
                    let credit = self.register(id, inbound);
                    let link = self.clone();
                    thread::spawn(move || {
                        match TcpStream::connect((Ipv4Addr::LOCALHOST, link.server_port)) {
                            Ok(socket) => link.carry(id, socket, received, credit),
                            Err(_) => {
                                link.forget(id);
                                link.send(CLOSE, id, &[]);
                            }
                        }
                    });
                }
                DATA => {
                    if let Some(stream) = lock(&self.streams).get(&id) {
                        let _ = stream.inbound.send(payload);
                    }
                }
                CLOSE => self.forget(id),
                ACK => {
                    if let (Some(stream), Ok(count)) =
                        (lock(&self.streams).get(&id), <[u8; 4]>::try_from(payload))
                    {
                        stream.credit.give(u32::from_le_bytes(count) as usize);
                    }
                }
                _ => {}
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;
    use std::time::{Duration, Instant};

    fn wait_for(what: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !what() {
            assert!(Instant::now() < end, "timed out");
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// A server that returns whatever it is sent.
    fn echo() -> u16 {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            for socket in listener.incoming().flatten() {
                thread::spawn(move || {
                    let mut from = socket.try_clone().unwrap();
                    let mut to = socket;
                    let _ = io::copy(&mut from, &mut to);
                });
            }
        });
        port
    }

    /// Reads that look again now and then, as the real ones do (`usb_host::Reading`).
    /// macOS sometimes leaves a read asleep when its socket pair is shut down.
    struct Reading(UnixStream);

    impl Read for Reading {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            loop {
                match self.0.read(buffer) {
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => {}
                    other => return other,
                }
            }
        }
    }

    fn reading(socket: &UnixStream) -> Reading {
        let socket = socket.try_clone().unwrap();
        let often = Some(Duration::from_millis(100));
        socket.set_read_timeout(often).unwrap();
        Reading(socket)
    }

    fn cable(left_server: u16, right_server: u16) -> (Arc<Link>, Arc<Link>, UnixStream) {
        let (a, b) = UnixStream::pair().unwrap();
        let cut = a.try_clone().unwrap();
        let left = Link::start(reading(&a), a, left_server, 1).unwrap();
        let right = Link::start(reading(&b), b, right_server, 2).unwrap();
        wait_for(|| left.is_connected() && right.is_connected());
        (left, right, cut)
    }

    fn round_trip(port: u16, size: usize) {
        let sent: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
        let mut socket = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        let mut writing = socket.try_clone().unwrap();
        let data = sent.clone();
        let writer = thread::spawn(move || writing.write_all(&data).unwrap());
        let mut got = vec![0; size];
        socket.read_exact(&mut got).unwrap();
        writer.join().unwrap();
        assert!(got == sent);
    }

    #[test]
    fn carries_connections_both_ways_at_once() {
        let (left, right, _cut) = cable(echo(), echo());
        // Far more than the window, and sizes that fill whole packets.
        let ports = [left.port(), right.port(), left.port()];
        let sizes = [3 * WINDOW, 2 * WINDOW, PACKET - HEADER];
        let threads: Vec<_> = ports
            .into_iter()
            .zip(sizes)
            .map(|(port, size)| thread::spawn(move || round_trip(port, size)))
            .collect();
        threads.into_iter().for_each(|t| t.join().unwrap());
        left.close();
        right.close();
    }

    #[test]
    fn a_missing_server_and_a_pulled_cable_end_connections() {
        let unused = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let (left, right, cut) = cable(echo(), unused);
        let mut socket = TcpStream::connect((Ipv4Addr::LOCALHOST, left.port())).unwrap();
        assert_eq!(socket.read(&mut [0; 1]).unwrap_or(0), 0);
        cut.shutdown(Shutdown::Both).unwrap();
        wait_for(|| !left.is_open() && !right.is_open());
    }
}
