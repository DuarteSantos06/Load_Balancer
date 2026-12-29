use std::net::{TcpListener, TcpStream, SocketAddr};
use std::io::{Read, Write};
use std::thread;
use std::net::Shutdown;
use std::io;
use std::sync::atomic::{ AtomicUsize,Ordering};
use std::sync::Arc;
use std::time::Duration;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_ATTEMPTS: usize = 5;
const BUF_SIZE: usize = 8 * 1024;


struct Backend {
    addr: SocketAddr,
    // healthy: AtomicBool, this will be used to implement health_checks to backends
    active_conns: AtomicUsize,
}


impl Backend {
    fn new(addr: &str) -> Self {
        Backend {
            addr: addr.parse().expect("invalid backend address"),
            //healthy: AtomicBool::new(true),
            active_conns: AtomicUsize::new(0),
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Algorithm {
    RoundRobin,
    LeastConnections,
}

/// Reads `--algo rb|lc` from the command line. Defaults to least connections.
fn parse_algorithm() -> Algorithm {
    let args: Vec<String> = std::env::args().collect();
    let value = match args.iter().position(|a| a == "--algo") {
        Some(i) => args.get(i + 1).map(String::as_str),
        None => return Algorithm::LeastConnections,
    };
    match value {
        Some("rb") => Algorithm::RoundRobin,
        Some("lc") => Algorithm::LeastConnections,
        other => {
            eprintln!("invalid value for --algo: {:?} (use rb or lc)", other.unwrap_or(""));
            std::process::exit(1);
        }
    }
}

fn main() -> std::io::Result<()>{
    let algorithm = parse_algorithm();
    let backends: Arc<Vec<Backend>> = Arc::new(vec![
        Backend::new("127.0.0.1:9001"),
        Backend::new("127.0.0.1:9002"),
        Backend::new("127.0.0.1:9003"),
    ]);
    let socket = TcpListener::bind("0.0.0.0:8080")?;
    println!("listening on {} (algorithm: {:?})", socket.local_addr()?, algorithm);
    let mut index=0;
    for client in socket.incoming() {
        let client = match client {
            Ok(c) => c,
            Err(e) => { eprintln!("accept failed: {e}"); continue; }
        };
        let peer = match client.peer_addr() {
            Ok(p) => p,
            Err(e) => { eprintln!("peer_addr failed: {e}"); continue; }
        };
        index = match algorithm {
            Algorithm::RoundRobin => get_index_round_robin(index, backends.len()),
            Algorithm::LeastConnections => get_index_least_connections(&backends, None),
        };
        backends[index].active_conns.fetch_add(1, Ordering::Relaxed);
        let backends = Arc::clone(&backends);
        thread::spawn(move || {
            match connect_with_failover(&backends, algorithm, index) {
                Ok((used_index, backend_fd)) => {
                    if let Err(e) = proxy(client, backend_fd) {
                        eprintln!("client {peer}: {e}");
                    }
                    backends[used_index].active_conns.fetch_sub(1, Ordering::Relaxed);
                }
                Err(e) => eprintln!("client {peer}: {e}"),
            }
        });
    }
    Ok(())
}

/// Retries with the chosen algorithm, never on the backend that just failed.
fn connect_with_failover(backends: &[Backend], algorithm: Algorithm, chosen: usize) -> io::Result<(usize, TcpStream)> {
    let mut index = chosen;
    let mut errors = Vec::new();

    for attempt in 1..=MAX_ATTEMPTS {
        let backend = &backends[index];
        match TcpStream::connect_timeout(&backend.addr, CONNECT_TIMEOUT) {
            Ok(stream) => return Ok((index, stream)),
            Err(e) => {
                backend.active_conns.fetch_sub(1, Ordering::Relaxed);
                eprintln!("connect to backend {} failed: {e} (attempt {attempt}/{MAX_ATTEMPTS})", backend.addr);
                errors.push(format!("{}: {e}", backend.addr));
            }
        }
        if attempt == MAX_ATTEMPTS || backends.len() < 2 {
            break;
        }
        index = match algorithm {
            Algorithm::RoundRobin => get_index_round_robin(index, backends.len()),
            Algorithm::LeastConnections => get_index_least_connections(backends, Some(index)),
        };
        backends[index].active_conns.fetch_add(1, Ordering::Relaxed);
    }
    Err(io::Error::new(
        io::ErrorKind::ConnectionRefused,
        format!("gave up after {} attempts ({})", errors.len(), errors.join("; ")),
    ))
}

fn proxy(client: TcpStream, backend_fd: TcpStream) -> io::Result<()> {
    let client_addr = client.peer_addr()?;
    let backend_addr = backend_fd.peer_addr()?;

    // Client -> backend
    let mut client_read = client.try_clone()?;
    let mut backend_write = backend_fd.try_clone()?;
    let client_to_backend = thread::spawn(move || {
        let result = copy_stream(&mut client_read, &mut backend_write);
        finish(&result, &client_read, &backend_write);
        log("[up]  ", client_addr, backend_addr, &result);
    });

    // Backend -> client
    let mut backend_read = backend_fd;
    let mut client_write = client;
    let result = copy_stream(&mut backend_read, &mut client_write);
    finish(&result, &backend_read, &client_write);
    log("[down]", backend_addr, client_addr, &result);

    

    client_to_backend.join().expect("upstream thread panicked");
    Ok(())
}

/// Like `io::copy`: relays bytes until EOF and returns the total.
fn copy_stream(reader: &mut impl Read, writer: &mut impl Write) -> io::Result<u64> {
    let mut buf = [0u8; BUF_SIZE];
    let mut total = 0;
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => return Ok(total),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        writer.write_all(&buf[..n])?;
        total += n as u64;
    }
}

fn finish(result: &io::Result<u64>, from: &TcpStream, to: &TcpStream) {
    match result {
        Ok(_) => { let _ = to.shutdown(Shutdown::Write); }
        Err(_) => {
            let _ = from.shutdown(Shutdown::Both);
            let _ = to.shutdown(Shutdown::Both);
        }
    }
}

fn log(dir: &str, from: SocketAddr, to: SocketAddr, result: &io::Result<u64>) {
    match result {
        Ok(n) => println!("{dir} {from} → {to}: {n} bytes"),
        Err(e) if is_disconnect(e) => println!("{dir} {from} → {to}: closed early ({e})"),
        Err(e) => eprintln!("{dir} {from} → {to}: error ({e})"),
    }
}

fn is_disconnect(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::ConnectionReset | io::ErrorKind::BrokenPipe)
}

fn get_index_least_connections(backends: &[Backend], skip: Option<usize>) -> usize {
    let mut index = 0;
    let mut min_conns = usize::MAX;

    for (i, backend) in backends.iter().enumerate() {
        if Some(i) == skip {
            continue;
        }
        let conns = backend.active_conns.load(Ordering::Relaxed); // this reads the value of active_conns atomically
                                                            
        if conns < min_conns {
            index = i;
            min_conns=conns;
        }
    }
    return index
}

fn get_index_round_robin(prev_index: usize,n_backends: usize) -> usize {
    if prev_index < n_backends-1 { return prev_index+1 } else {return  0 };
}

