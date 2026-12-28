//! Finds web servers already running on this computer, so the empty browser page can list them.
//!
//! Only loopback addresses and a short list of ports development servers use by default are tried,
//! with one `HEAD /` each. A port that does not answer HTTP is left out.

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::thread;
use std::time::Duration;

pub const DEV_PORTS: [u16; 24] = [
    1313, 1420, 3000, 3001, 3002, 3003, 4000, 4173, 4200, 4321, 5000, 5173, 5174, 5175, 5500, 6006,
    8000, 8001, 8080, 8081, 8501, 8888, 9000, 9090,
];
const TIMEOUT: Duration = Duration::from_millis(250);

/// `http://localhost:PORT/` for each of `ports` that answers as a web server, in port order.
pub fn running(ports: &[u16]) -> Vec<String> {
    thread::scope(|scope| {
        let checks: Vec<_> = ports
            .iter()
            .map(|&port| {
                scope.spawn(move || answers(port).then(|| format!("http://localhost:{port}/")))
            })
            .collect();
        checks
            .into_iter()
            .filter_map(|check| check.join().ok().flatten())
            .collect()
    })
}

/// Development servers listen on either loopback family, and `localhost` reaches both.
fn answers(port: u16) -> bool {
    [
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(Ipv6Addr::LOCALHOST),
    ]
    .into_iter()
    .any(|host| speaks_http(SocketAddr::new(host, port), port).unwrap_or(false))
}

fn speaks_http(addr: SocketAddr, port: u16) -> std::io::Result<bool> {
    let mut stream = TcpStream::connect_timeout(&addr, TIMEOUT)?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    write!(
        stream,
        "HEAD / HTTP/1.1\r\nHost: localhost:{port}\r\nConnection: close\r\n\r\n"
    )?;
    let mut head = [0; 1024];
    let read = stream.read(&mut head)?;
    let head = String::from_utf8_lossy(&head[..read]);
    // macOS answers on 5000 for AirPlay, which is not a page to preview.
    Ok(head.starts_with("HTTP/") && !head.contains("AirTunes"))
}
