use crate::{MetricSnapshot, WireMessage};
use std::{
    io::{self, BufRead, BufReader, Write},
    net::TcpStream,
    time::{Duration, Instant},
};

pub const MAX_LINE_BYTES: usize = 131_072;
pub const FRAME_DEADLINE: Duration = Duration::from_secs(5);
pub const READ_TIMEOUT: Duration = Duration::from_secs(5);
pub const HEARTBEAT_LIVENESS: Duration = Duration::from_secs(15);

#[derive(Debug)]
pub enum FrameError {
    LineTooLong,
    Deadline,
    Idle,
    Io(io::Error),
    Json(serde_json::Error),
    UnexpectedMessage,
}

impl From<io::Error> for FrameError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

// LF is the delimiter and does not count towards the payload limit.
// Only Idle (no partial frame) is retryable on a live TCP connection.
fn read_line<R: BufRead>(
    reader: &mut R,
    deadline: Duration,
    prepare: impl Fn(&R, Duration) -> io::Result<()>,
) -> Result<Option<WireMessage>, FrameError> {
    let start = Instant::now();
    let mut line = Vec::new();
    loop {
        let remaining = deadline.saturating_sub(start.elapsed());
        if remaining.is_zero() {
            return Err(FrameError::Deadline);
        }
        prepare(reader, remaining)?;
        let chunk = match reader.fill_buf() {
            Ok(chunk) => chunk,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                ) =>
            {
                return Err(if line.is_empty() {
                    FrameError::Idle
                } else {
                    FrameError::Deadline
                });
            }
            Err(e) => return Err(e.into()),
        };
        if start.elapsed() >= deadline {
            return Err(FrameError::Deadline);
        }
        if chunk.is_empty() {
            return if line.is_empty() {
                Ok(None)
            } else {
                Err(io::Error::from(io::ErrorKind::UnexpectedEof).into())
            };
        }
        let nl = chunk.iter().position(|&b| b == b'\n');
        let n = nl.unwrap_or(chunk.len());
        if n > MAX_LINE_BYTES - line.len() {
            return Err(FrameError::LineTooLong);
        }
        line.extend_from_slice(&chunk[..n]);
        reader.consume(n + usize::from(nl.is_some()));
        if nl.is_some() {
            return serde_json::from_slice(&line)
                .map(Some)
                .map_err(FrameError::Json);
        }
    }
}

pub(crate) fn receive(
    reader: &mut BufReader<TcpStream>,
    deadline: Duration,
) -> Result<WireMessage, FrameError> {
    read_line(reader, deadline, |r, left| {
        r.get_ref().set_read_timeout(Some(left.min(READ_TIMEOUT)))
    })?
    .ok_or_else(|| io::Error::from(io::ErrorKind::UnexpectedEof).into())
}

pub(crate) fn encode(message: &WireMessage) -> Result<Vec<u8>, FrameError> {
    let mut bytes = serde_json::to_vec(message).map_err(FrameError::Json)?;
    if bytes.len() > MAX_LINE_BYTES {
        return Err(FrameError::LineTooLong);
    }
    bytes.push(b'\n');
    Ok(bytes)
}

/// Trusted inherited pipe only. An idle popup may wait indefinitely for input.
pub fn read_snapshot(reader: &mut impl BufRead) -> Result<Option<MetricSnapshot>, FrameError> {
    match read_line(reader, Duration::MAX, |_, _| Ok(()))? {
        Some(WireMessage::MetricSnapshot(s)) => Ok(Some(s)),
        None => Ok(None),
        _ => Err(FrameError::UnexpectedMessage),
    }
}

pub fn write_snapshot(writer: &mut impl Write, snapshot: MetricSnapshot) -> Result<(), FrameError> {
    writer.write_all(&encode(&WireMessage::MetricSnapshot(snapshot))?)?;
    writer.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn boundary_and_eof() {
        let mut bytes = Vec::new();
        write_snapshot(&mut bytes, MetricSnapshot::default()).unwrap();
        bytes.pop();
        bytes.resize(MAX_LINE_BYTES, b' ');
        bytes.push(b'\n');
        let mut input = BufReader::with_capacity(17, &bytes[..]);
        assert_eq!(read_snapshot(&mut input).unwrap(), Some(Default::default()));
        assert_eq!(read_snapshot(&mut input).unwrap(), None);
        bytes[MAX_LINE_BYTES] = b' ';
        assert!(matches!(
            read_snapshot(&mut bytes.as_slice()),
            Err(FrameError::LineTooLong)
        ));
        assert!(matches!(
            read_snapshot(&mut &b"{}\n"[..]),
            Err(FrameError::Json(_))
        ));
        assert!(matches!(
            read_snapshot(&mut &b"{"[..]),
            Err(FrameError::Io(_))
        ));
    }
    #[test]
    fn trickle_cannot_extend_deadline() {
        use std::{net::TcpListener, thread};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut writer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let mut reader = BufReader::new(listener.accept().unwrap().0);
        writer.write_all(b"{").unwrap();
        let task = thread::spawn(move || {
            for _ in 0..10 {
                thread::sleep(Duration::from_millis(10));
                if writer.write_all(b" ").is_err() {
                    break;
                }
            }
        });
        assert!(matches!(
            receive(&mut reader, Duration::from_millis(45)),
            Err(FrameError::Deadline)
        ));
        task.join().unwrap();
    }
}
