//! Synthetic workspace server, compiled separately from product targets.
use std::{
    env, fs,
    io::{self, Read, Write},
    net::{Ipv4Addr, TcpListener},
    process::{self, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

fn main() -> io::Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    if args == ["fixture-descendant"] {
        thread::sleep(Duration::from_secs(90));
        return Ok(());
    }
    let [port, quoted, slash, empty] = args.as_slice() else {
        return Err(io::Error::other("unexpected fixture arguments"));
    };
    if quoted != "fragment with \"quotes\"" || slash != "trailing slash \\" || !empty.is_empty() {
        return Err(io::Error::other("Windows argv did not round-trip"));
    }
    let port: u16 = port.parse().map_err(io::Error::other)?;
    // Relative file: success proves the supervisor set the reviewed CWD.
    let bytes = fs::read("reviewed.html")?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
    let child = Command::new(env::current_exe()?)
        .arg("fixture-descendant")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    fs::write(
        "fixture-processes.txt",
        format!("{}\n{}\n", process::id(), child.id()),
    )?;
    listener.set_nonblocking(true)?;
    let end = Instant::now() + Duration::from_secs(90);
    let response_header = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        bytes.len()
    );
    while Instant::now() < end {
        let mut connection = match listener.accept() {
            Ok((socket, _)) => socket,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(10));
                continue;
            }
            Err(e) => return Err(e),
        };
        connection.set_nonblocking(false)?;
        connection.set_read_timeout(Some(Duration::from_secs(7)))?;
        connection.set_write_timeout(Some(Duration::from_secs(3)))?;
        let mut request = Vec::new();
        while request.len() < 2048 && !request.ends_with(b"\r\n\r\n") {
            let mut item = [0];
            if connection.read_exact(&mut item).is_err() {
                break;
            }
            request.push(item[0]);
        }
        if request.starts_with(b"GET /reviewed.html HTTP/1.1\r\n") {
            connection.write_all(response_header.as_bytes())?;
            connection.write_all(&bytes)?;
        }
    }
    Ok(())
}
