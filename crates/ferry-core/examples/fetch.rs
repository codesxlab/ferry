//! Downloads one URL with the engine and prints how long it took.
//!
//! cargo run --release -p ferry-core --example fetch -- <url> <dir> [connections]
//! Set FERRY_VERBOSE=1 to print progress.

use std::path::PathBuf;
use std::time::Instant;

use ferry_core::{Command, DestDirs, DownloadSpec, EngineHandle, Event, Settings, Status};

fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(url), Some(dir)) = (args.next(), args.next()) else {
        eprintln!("usage: fetch <url> <dir> [connections]");
        std::process::exit(2);
    };
    let connections: usize = args.next().and_then(|c| c.parse().ok()).unwrap_or(8);
    let verbose = std::env::var_os("FERRY_VERBOSE").is_some();
    let engine = EngineHandle::start(Settings::default()).expect("engine");
    let events = engine.events();
    let start = Instant::now();
    engine.send(Command::Add {
        id: 1,
        spec: DownloadSpec {
            url,
            dirs: DestDirs::new(PathBuf::from(dir)),
            connections: Some(connections),
            ..Default::default()
        },
        paused: false,
    });
    loop {
        match events.recv_blocking() {
            Ok(Event::Status { status: Status::Completed { path, size, .. }, .. }) => {
                let secs = start.elapsed().as_secs_f64();
                println!("{} | {size} bytes | {secs:.2} s | {:.1} MB/s", path.display(), size as f64 / secs / 1e6);
                break;
            }
            Ok(Event::Status { status: Status::Failed { message, .. }, .. }) => {
                eprintln!("failed: {message}");
                std::process::exit(1);
            }
            Ok(Event::Progress { downloaded, connections, speed, .. }) if verbose => {
                eprintln!(
                    "{:6.2}s {:>6.1} MB  {connections} conn  {:.1} MB/s",
                    start.elapsed().as_secs_f64(),
                    downloaded as f64 / 1e6,
                    speed as f64 / 1e6
                );
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
}
