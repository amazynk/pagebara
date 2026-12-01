//! Stream decoded bytes to a local ClamAV daemon. No attachment names are sent or written.
use pagebara_app_core::sharing::ScanResult;
use pagebara_i18n::tr;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

pub(in crate::app) struct Scanner {
    deadline: Instant,
    unavailable: bool,
}

impl Scanner {
    pub fn new() -> Self {
        Self {
            deadline: Instant::now() + Duration::from_secs(30),
            unavailable: false,
        }
    }

    pub fn scan(&mut self, bytes: &[u8], stop: &impl Fn() -> bool) -> ScanResult {
        if stop() || Instant::now() >= self.deadline {
            return ScanResult::Skipped(tr!(
                "The local scan was cancelled or reached its time limit."
            ));
        }
        if !self.unavailable {
            let until = self.deadline.min(Instant::now() + Duration::from_secs(8));
            match connect() {
                Ok(mut stream) => {
                    return match exchange(&mut *stream, bytes, until, stop) {
                        Ok(result) => result,
                        Err(_) => {
                            ScanResult::Skipped(tr!("ClamAV did not finish scanning this item."))
                        }
                    };
                }
                Err(_) => self.unavailable = true,
            }
        }
        ScanResult::Skipped(tr!(
            "Local ClamAV is unavailable. Start clamd and scan again."
        ))
    }
}

/// Whether a ClamAV daemon answers on this device, so the security report can say so
/// before anything is scanned.
pub(in crate::app) fn available() -> bool {
    let Ok(mut s) = connect() else { return false };
    if s.write_all(b"zPING\0").is_err() {
        return false;
    }
    let until = Instant::now() + Duration::from_secs(1);
    let mut reply = Vec::new();
    let mut buf = [0u8; 16];
    while Instant::now() < until && reply.len() < 16 && !reply.contains(&0) {
        match s.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => reply.extend_from_slice(&buf[..n]),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) => {}
            Err(_) => return false,
        }
    }
    reply.starts_with(b"PONG")
}

trait Connection: Read + Write {}
impl<T: Read + Write> Connection for T {}

fn connect() -> io::Result<Box<dyn Connection>> {
    let timeout = Some(Duration::from_millis(400));
    #[cfg(unix)]
    if let Some(path) = std::env::var_os("PAGEBARA_CLAMD_SOCKET") {
        let s = std::os::unix::net::UnixStream::connect(path)?;
        s.set_read_timeout(timeout)?;
        s.set_write_timeout(timeout)?;
        return Ok(Box::new(s));
    }
    let port = match std::env::var("PAGEBARA_CLAMD_PORT") {
        Ok(p) => p
            .parse()
            .map_err(|_| io::Error::other("invalid local port"))?,
        Err(_) => 3310,
    };
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let s = TcpStream::connect_timeout(&addr, Duration::from_millis(400))?;
    s.set_read_timeout(timeout)?;
    s.set_write_timeout(timeout)?;
    Ok(Box::new(s))
}

fn exchange(
    s: &mut dyn Connection,
    bytes: &[u8],
    until: Instant,
    stop: &impl Fn() -> bool,
) -> io::Result<ScanResult> {
    let check = || {
        if stop() || Instant::now() >= until {
            Err(io::Error::from(io::ErrorKind::TimedOut))
        } else {
            Ok(())
        }
    };
    s.write_all(b"zINSTREAM\0")?;
    for chunk in bytes.chunks(64 << 10) {
        check()?;
        s.write_all(&(chunk.len() as u32).to_be_bytes())?;
        s.write_all(chunk)?;
    }
    s.write_all(&0u32.to_be_bytes())?;
    let mut reply = Vec::new();
    let mut buf = [0u8; 256];
    loop {
        check()?;
        match s.read(&mut buf) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => {
                reply.extend_from_slice(&buf[..n]);
                if reply.len() > 4096 {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                if reply.contains(&0) {
                    break;
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) =>
            {
                continue;
            }
            Err(e) => return Err(e),
        }
    }
    let reply = reply
        .strip_suffix(&[0])
        .and_then(|s| std::str::from_utf8(s).ok())
        .and_then(|s| s.strip_prefix("stream: "));
    Ok(match reply {
        Some("OK") => ScanResult::NoMatch,
        Some(s)
            if s.starts_with("Heuristics.Limits.Exceeded")
                || s.starts_with("Heuristics.Encrypted.") =>
        {
            ScanResult::Skipped(tr!("ClamAV reported an encrypted item or a scan limit."))
        }
        Some(s)
            if s.strip_suffix(" FOUND")
                .is_some_and(|name| !name.is_empty() && !name.chars().any(char::is_control)) =>
        {
            ScanResult::Match(s.trim_end_matches(" FOUND").to_owned())
        }
        _ => ScanResult::Skipped(tr!("ClamAV returned an error or an unrecognized response.")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    struct Peer {
        request: Vec<u8>,
        reply: Cursor<Vec<u8>>,
    }
    impl Read for Peer {
        fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
            self.reply.read(b)
        }
    }
    impl Write for Peer {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.request.write(b)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    #[test]
    fn streams_bytes_and_requires_a_complete_recognized_reply() {
        for (reply, verdict) in [
            ("stream: OK\0", "no match"),
            ("stream: Demo.Marker FOUND\0", "match"),
            (
                "stream: Heuristics.Limits.Exceeded.MaxFileSize FOUND\0",
                "skipped",
            ),
            ("stream: failed ERROR\0", "skipped"),
            ("anything else\0", "skipped"),
            ("stream: OK", "skipped"),
        ] {
            let mut peer = Peer {
                request: vec![],
                reply: Cursor::new(reply.as_bytes().to_vec()),
            };
            let result = exchange(
                &mut peer,
                b"demo",
                Instant::now() + Duration::from_secs(1),
                &|| false,
            );
            assert_eq!(peer.request, b"zINSTREAM\0\0\0\0\x04demo\0\0\0\0");
            assert_eq!(
                match result {
                    Ok(ScanResult::Match(_)) => "match",
                    Ok(ScanResult::NoMatch) => "no match",
                    _ => "skipped",
                },
                verdict
            );
        }
    }
}
