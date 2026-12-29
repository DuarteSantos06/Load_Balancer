use std::io;
use std::net::{Shutdown, SocketAddr, TcpStream};

pub fn finish(result: &io::Result<u64>, from: &TcpStream, to: &TcpStream) {
    match result {
        Ok(_) => { let _ = to.shutdown(Shutdown::Write); }
        Err(_) => {
            let _ = from.shutdown(Shutdown::Both);
            let _ = to.shutdown(Shutdown::Both);
        }
    }
}

pub fn log(dir: &str, from: SocketAddr, to: SocketAddr, result: &io::Result<u64>) {
    match result {
        Ok(n) => println!("{dir} {from} → {to}: {n} bytes"),
        Err(e) if is_idle(e) => println!("{dir} {from} → {to}: closed: {e}"),
        Err(e) if is_disconnect(e) => println!("{dir} {from} → {to}: closed early ({e})"),
        Err(e) => eprintln!("{dir} {from} → {to}: error ({e})"),
    }
}

/// A read/write timeout expired: WouldBlock on Unix, TimedOut on Windows.
pub fn is_tick(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut)
}

/// Our own idle error; a real TCP timeout carries an OS error code.
fn is_idle(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::TimedOut && e.raw_os_error().is_none()
}

fn is_disconnect(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::ConnectionReset | io::ErrorKind::BrokenPipe)
}
