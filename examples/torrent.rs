//! Spike: downloads a file between two encrypted loopback sessions, with a mid-download "seek".
use anyhow::{Context, Result, ensure};
use rbittorrent::libtorrent as lt;
use std::{fs, thread::sleep, time::{Duration, Instant}};

const FILE_SIZE: usize = 16 * 1024 * 1024;
const LIMIT: i32 = 2 * 1024 * 1024;

fn main() -> Result<()> {
    println!("libtorrent {}", lt::library_version());
    ensure!(lt::library_version().starts_with("2.0."), "expected the 2.0 line");
    let root = std::env::temp_dir().join(format!("rbt-spike-{}", std::process::id()));
    let result = run(&root);
    fs::remove_dir_all(&root).context("cleaning up")?;
    result
}

fn run(root: &std::path::Path) -> Result<()> {
    let (seed_dir, leech_dir) = (root.join("seed"), root.join("leech"));
    fs::create_dir_all(&seed_dir)?;
    fs::create_dir_all(&leech_dir)?;
    let source = seed_dir.join("data.bin");
    let mut x = 0x9E37_79B9_7F4A_7C15_u64;
    let data: Vec<u8> = std::iter::repeat_with(|| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x.to_le_bytes() })
        .take(FILE_SIZE / 8).flatten().collect();
    fs::write(&source, &data)?;
    let torrent = lt::make_torrent(source.to_str().context("path")?)?;

    let mut seeder = lt::new_client()?;
    seeder.pin_mut().add(&torrent, seed_dir.to_str().context("path")?, 0)?;
    wait("seeder ready", || seeder.is_seeding() && seeder.port() != 0)?;

    let mut leecher = lt::new_client()?;
    leecher.pin_mut().set_i2p_router("127.0.0.1", 7656)?;
    wait("I2P setting applied", || leecher.i2p_router() == "127.0.0.1:7656")?;
    leecher.pin_mut().add(&torrent, leech_dir.to_str().context("path")?, LIMIT)?;
    let port = seeder.port();
    leecher.pin_mut().connect(port)?;
    wait("first pieces", || leecher.pieces_done() > 0)?;
    ensure!(leecher.encrypted_peers() == 1, "peer connection is not RC4 encrypted");

    // Pick a missing piece near the end, as a seek in a player would.
    let target = (0..leecher.piece_count()).rev().find(|p| !leecher.have_piece(*p)).context("nothing left")?;
    leecher.pin_mut().prioritise_now(target)?;
    let started = Instant::now();
    wait("seeked piece", || leecher.have_piece(target))?;
    let done = leecher.pieces_done();
    println!("seek: piece {target} arrived in {:?} with {done}/{} pieces done", started.elapsed(), leecher.piece_count());
    ensure!(done < leecher.piece_count() / 2, "seek did not jump the queue");

    wait("download", || leecher.is_seeding())?;
    // Dropping the session flushes and closes its files.
    drop(leecher);
    ensure!(fs::read(leech_dir.join("data.bin"))? == data, "content differs");
    println!("PASS torrent: encrypted, seekable, content identical");
    Ok(())
}

fn wait(what: &str, mut ready: impl FnMut() -> bool) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !ready() {
        ensure!(Instant::now() < deadline, "timed out: {what}");
        sleep(Duration::from_millis(20));
    }
    Ok(())
}
