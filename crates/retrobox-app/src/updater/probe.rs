// Shared with the standalone Windows installer. Only the new UI event loop returns 42.
use std::{
    io,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

pub fn verify(exe: &Path, version: &str) -> io::Result<()> {
    let mut child = Command::new(exe)
        .args(["--update-ui-probe", version])
        .spawn()?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.code() == Some(42) => return Ok(()),
            Ok(Some(status)) => {
                return Err(io::Error::other(format!("UI probe failed ({status})")))
            }
            Ok(None) if start.elapsed() < Duration::from_secs(45) => {
                std::thread::sleep(Duration::from_millis(100));
            }
            result => {
                child.kill()?;
                child.wait()?;
                return Err(result
                    .err()
                    .unwrap_or_else(|| io::Error::from(io::ErrorKind::TimedOut)));
            }
        }
    }
}
