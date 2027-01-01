//! What the transfer tests need besides the app: torrent files, a tracker and patience.

use crate::libtorrent::Config;
use parking_lot::Mutex;
use sha1::{Digest, Sha1};
use std::{
    collections::BTreeSet,
    fmt::Write as _,
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

pub const PIECE_SIZE: usize = 16 * 1024;

/// Keeps a client on this computer: loopback only, and found through the test's tracker.
pub fn config() -> Config {
    Config {
        listen: "127.0.0.1:0".into(),
        dht_nodes: String::new(),
        use_local_network: false,
        save_interval: Duration::from_millis(100),
    }
}

/// Makes data in which every piece is different.
pub fn content(pieces: usize) -> Vec<u8> {
    (0..pieces * PIECE_SIZE / 20)
        .flat_map(|block| Sha1::digest(block.to_le_bytes()).to_vec())
        .chain([0; PIECE_SIZE])
        .take(pieces * PIECE_SIZE)
        .collect()
}

pub fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !ready() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(20));
    }
}

/// A torrent, built here so that libtorrent doesn't check its own work.
pub struct Torrent {
    pub name: String,
    pub file: Vec<u8>,
    pub info_hash: [u8; 20],
}

impl Torrent {
    /// A single file.
    pub fn new(name: &str, data: &[u8], tracker: &str, private: bool) -> Self {
        let length = format!("6:lengthi{}e", data.len());
        Self::build(name, &length, data, tracker, private)
    }

    /// A folder with files of one piece each, called `0`, `1` and so on.
    pub fn folder(name: &str, data: &[u8], tracker: &str) -> Self {
        let mut files = String::new();
        for file in 0..data.len() / PIECE_SIZE {
            let file = file.to_string();
            let length = file.len();
            write!(files, "d6:lengthi{PIECE_SIZE}e4:pathl{length}:{file}ee").unwrap();
        }
        Self::build(name, &format!("5:filesl{files}e"), data, tracker, false)
    }

    /// `content` is the part of the info dictionary that says which files there are.
    fn build(name: &str, content: &str, data: &[u8], tracker: &str, private: bool) -> Self {
        let hashes: Vec<u8> = data
            .chunks(PIECE_SIZE)
            .flat_map(|piece| Sha1::digest(piece).to_vec())
            .collect();
        let mut info = format!(
            "d{content}4:name{}:{name}12:piece lengthi{PIECE_SIZE}e6:pieces{}:",
            name.len(),
            hashes.len()
        )
        .into_bytes();
        info.extend(hashes);
        if private {
            info.extend(b"7:privatei1e");
        }
        info.push(b'e');

        let mut file = format!("d8:announce{}:{tracker}4:info", tracker.len()).into_bytes();
        file.extend(&info);
        file.push(b'e');
        Self {
            name: name.into(),
            file,
            info_hash: Sha1::digest(&info).into(),
        }
    }

    pub fn magnet(&self, tracker: &str) -> String {
        let mut link = String::from("magnet:?xt=urn:btih:");
        for byte in self.info_hash {
            write!(link, "{byte:02x}").unwrap();
        }
        let tracker = tracker.replace(':', "%3A").replace('/', "%2F");
        write!(link, "&tr={tracker}").unwrap();
        link
    }
}

/// An HTTP tracker for one torrent. It introduces two clients on this computer to each other.
///
/// More than two don't work: libtorrent keeps one connection per IP address, and here they all
/// have the same one.
pub struct Tracker {
    port: u16,
    peers: Arc<Mutex<BTreeSet<u16>>>,
}

impl Tracker {
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let peers = Arc::new(Mutex::new(BTreeSet::new()));
        let known = Arc::clone(&peers);
        // Ends with the test process.
        thread::spawn(move || {
            for stream in listener.incoming() {
                // A client that hangs up early is not the tracker's problem.
                let _ = stream.and_then(|stream| answer(stream, &known));
            }
        });
        Self { port, peers }
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/announce", self.port)
    }

    pub fn peers(&self) -> usize {
        self.peers.lock().len()
    }

    /// Forgets clients that ended without saying so.
    pub fn forget_peers(&self) {
        self.peers.lock().clear();
    }
}

fn answer(mut stream: TcpStream, peers: &Mutex<BTreeSet<u16>>) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut lines = BufReader::new(stream.try_clone()?).lines();
    let request = lines.next().transpose()?.unwrap_or_default();
    for line in lines {
        if line?.is_empty() {
            break;
        }
    }

    let value = |key: &str| {
        request
            .split(['?', '&', ' '])
            .find_map(|pair| pair.strip_prefix(key)?.strip_prefix('='))
    };
    let port = value("port").and_then(|port| port.parse().ok());
    let mut peers = peers.lock();
    if let Some(port) = port {
        if value("event") == Some("stopped") {
            peers.remove(&port);
        } else {
            peers.insert(port);
        }
    }
    let others: Vec<u16> = peers
        .iter()
        .copied()
        .filter(|&peer| Some(peer) != port)
        .collect();
    let mut body = format!("d8:intervali60e5:peers{}:", others.len() * 6).into_bytes();
    for port in others {
        body.extend([127, 0, 0, 1]);
        body.extend(port.to_be_bytes());
    }
    body.push(b'e');
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(&body)
}
