use crate::IDLE_TIMEOUT;
use crate::activity::Activity;
use crate::helpers::is_tick;
use std::fmt;
use std::io::{self, Read, Write};

/// Which side was blocked when the connection went idle.
#[derive(Debug, Clone, Copy)]
enum Stall { Read, Write }

impl fmt::Display for Stall {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Stall::Read => "read idle",
            Stall::Write => "write stalled",
        })
    }
}

/// Like `read`, but survives read timeouts. Returns 0 at EOF.
pub fn read_chunk(reader: &mut impl Read, buf: &mut [u8], activity: &Activity) -> io::Result<usize> {
    loop {
        match reader.read(buf) {
            Ok(n) => return Ok(n),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) if is_tick(&e) => check_idle(activity, Stall::Read)?,
            Err(e) => return Err(e),
        }
    }
}

/// Like `write_all`, but survives write timeouts: it knows how much is left to send.
pub fn write_chunk(writer: &mut impl Write, mut remaining: &[u8], activity: &Activity) -> io::Result<()> {
    while !remaining.is_empty() {
        match writer.write(remaining) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(k) => { remaining = &remaining[k..]; activity.touch(); }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) if is_tick(&e) => check_idle(activity, Stall::Write)?,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Called on each tick: fails if neither direction moved bytes for IDLE_TIMEOUT.
fn check_idle(activity: &Activity, side: Stall) -> io::Result<()> {
    let idle = activity.idle_for();
    if idle > IDLE_TIMEOUT {
        return Err(io::Error::new(io::ErrorKind::TimedOut, format!("idle for {}s ({side})", idle.as_secs())));
    }
    Ok(())
}
