//! An encrypted line to one device: the Noise XX handshake over TCP, after
//! which each side knows the other's key and nobody else can read or change
//! what is said.
use super::wire::Message;
use snow::{Builder, StatelessTransportState, params::NoiseParams};
use std::{
    io::{self, Read, Write},
    net::TcpStream,
    sync::Arc,
    time::{Duration, Instant},
};

const PATTERN: &str = "Noise_XX_25519_ChaChaPoly_SHA256";
/// Another one is another protocol: the handshake between the two fails.
const PROLOGUE: &[u8] = b"VK Fast remote 2";
/// A message longer than that goes in several frames, the first byte of each
/// telling whether another follows.
const PART: usize = 16 * 1024;
/// A list of tracks is the longest there is.
const MAX_MESSAGE: usize = 512 * 1024;
const LAST: u8 = 0;
const MORE: u8 = 1;
const TAG: usize = 16;
const HANDSHAKE: Duration = Duration::from_secs(5);
/// Silence for this long ends the link; `PING` breaks it.
const SILENCE: Duration = Duration::from_secs(40);
pub(super) const PING: Duration = Duration::from_secs(15);
/// From a computer: a phone that slept has lost the link without a word, and
/// is called again only once that is noticed.
pub(super) const PING_OFTEN: Duration = Duration::from_secs(3);

fn bad(_: impl Sized) -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn params() -> io::Result<NoiseParams> {
    PATTERN.parse().map_err(bad)
}

/// A device's own key: the private half and the public one.
pub(super) fn new_key() -> io::Result<(Vec<u8>, Vec<u8>)> {
    let pair = Builder::new(params()?).generate_keypair().map_err(bad)?;
    Ok((pair.private, pair.public))
}

pub(super) struct Opened {
    pub reader: Reader,
    pub writer: Writer,
    /// The other device's public key, proved to be its own.
    pub key: Vec<u8>,
    /// The same on both ends of this link, and on no other link.
    pub hash: Vec<u8>,
}

pub(super) struct Reader {
    stream: TcpStream,
    noise: Arc<StatelessTransportState>,
    number: u64,
}

pub(super) struct Writer {
    stream: TcpStream,
    noise: Arc<StatelessTransportState>,
    number: u64,
}

fn write_frame(stream: &mut TcpStream, frame: &[u8]) -> io::Result<()> {
    let length = u16::try_from(frame.len()).map_err(bad)?;
    let mut bytes = Vec::with_capacity(2 + frame.len());
    bytes.extend_from_slice(&length.to_be_bytes());
    bytes.extend_from_slice(frame);
    stream.write_all(&bytes)
}

/// Reads to the end of `bytes`, however slowly they drip, until `deadline`.
fn read_until(stream: &mut TcpStream, bytes: &mut [u8], deadline: Instant) -> io::Result<()> {
    let mut read = 0;
    while read < bytes.len() {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        stream.set_read_timeout(Some(left))?;
        match stream.read(&mut bytes[read..]) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(count) => read += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn read_frame(stream: &mut TcpStream, deadline: Instant) -> io::Result<Vec<u8>> {
    let mut length = [0; 2];
    read_until(stream, &mut length, deadline)?;
    let length = usize::from(u16::from_be_bytes(length));
    if length > 1 + PART + TAG {
        return Err(bad(()));
    }
    let mut frame = vec![0; length];
    read_until(stream, &mut frame, deadline)?;
    Ok(frame)
}

/// Both sides of a fresh connection; `dialed` is the one that made it.
pub(super) fn open(mut stream: TcpStream, private: &[u8], dialed: bool) -> io::Result<Opened> {
    stream.set_nonblocking(false)?;
    stream.set_nodelay(true)?;
    stream.set_write_timeout(Some(HANDSHAKE))?;
    let deadline = Instant::now() + HANDSHAKE;
    let builder = Builder::new(params()?)
        .prologue(PROLOGUE)
        .and_then(|builder| builder.local_private_key(private))
        .map_err(bad)?;
    let mut noise = if dialed {
        builder.build_initiator()
    } else {
        builder.build_responder()
    }
    .map_err(bad)?;
    let mut buffer = vec![0; 1024];
    while !noise.is_handshake_finished() {
        if noise.is_my_turn() {
            let length = noise.write_message(&[], &mut buffer).map_err(bad)?;
            write_frame(&mut stream, &buffer[..length])?;
        } else {
            let frame = read_frame(&mut stream, deadline)?;
            noise.read_message(&frame, &mut buffer).map_err(bad)?;
        }
    }
    let key = noise.get_remote_static().ok_or_else(|| bad(()))?.to_vec();
    let hash = noise.get_handshake_hash().to_vec();
    let noise = Arc::new(noise.into_stateless_transport_mode().map_err(bad)?);
    Ok(Opened {
        reader: Reader {
            stream: stream.try_clone()?,
            noise: noise.clone(),
            number: 0,
        },
        writer: Writer {
            stream,
            noise,
            number: 0,
        },
        key,
        hash,
    })
}

impl Reader {
    /// The next message, or `None` for one this version does not know.
    pub(super) fn read(&mut self) -> io::Result<Option<Message>> {
        let mut message = Vec::new();
        loop {
            let frame = read_frame(&mut self.stream, Instant::now() + SILENCE)?;
            let mut part = vec![0; frame.len()];
            // One left out, repeated or moved does not open with its number.
            let length = self
                .noise
                .read_message(self.number, &frame, &mut part)
                .map_err(bad)?;
            self.number += 1;
            let (follows, text) = part[..length].split_first().ok_or_else(|| bad(()))?;
            if message.len() + text.len() > MAX_MESSAGE {
                return Err(bad(()));
            }
            message.extend_from_slice(text);
            if *follows == LAST {
                return Ok(serde_json::from_slice(&message).ok());
            }
        }
    }
}

impl Writer {
    pub(super) fn write(&mut self, message: &Message) -> io::Result<()> {
        let text = serde_json::to_vec(message).map_err(bad)?;
        if text.len() > MAX_MESSAGE {
            return Err(bad(()));
        }
        let mut parts = text.chunks(PART).peekable();
        while let Some(text) = parts.next() {
            let mut part = Vec::with_capacity(1 + text.len());
            part.push(if parts.peek().is_some() { MORE } else { LAST });
            part.extend_from_slice(text);
            let mut frame = vec![0; part.len() + TAG];
            let length = self
                .noise
                .write_message(self.number, &part, &mut frame)
                .map_err(bad)?;
            self.number += 1;
            write_frame(&mut self.stream, &frame[..length])?;
        }
        Ok(())
    }

    pub(super) fn stream(&self) -> io::Result<TcpStream> {
        self.stream.try_clone()
    }
}
