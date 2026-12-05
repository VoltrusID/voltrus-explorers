//! In-app virtual serial ports: a device simulator and a monitor in this app
//! exchanging bytes in memory, named `virtual:<alias>`.
//!
//! Windows has no pseudo-terminals, so there the serial device simulator
//! listens on one of these instead (macOS and Linux keep their pty, which
//! other programs can open). Only monitors in this app reach an in-app port;
//! to connect an outside program on Windows, use a virtual COM pair such as
//! com0com (see `docs/windows.md`).
//!
//! A port behaves like a real one: opening it while nothing listens is
//! `NotFound` (a monitor keeps trying, as for an unplugged adapter), a second
//! monitor while one has it open is refused as busy (as Windows refuses a
//! second open of a COM port), and bytes written while no monitor is
//! attached are lost, as on a line with nothing plugged in.

use std::collections::HashMap;
use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, ReadBuf};
use tokio::sync::mpsc;

/// Bytes either direction holds before a writer waits: a few seconds of a
/// fast instrument, like a USB adapter's driver queue.
const BUFFER: usize = 64 * 1024;

struct Slot {
    connect: mpsc::UnboundedSender<DuplexStream>,
    /// The monitor that has the port open, while it does.
    opened: Weak<()>,
}

fn ports() -> &'static Mutex<HashMap<String, Slot>> {
    static PORTS: std::sync::OnceLock<Mutex<HashMap<String, Slot>>> = std::sync::OnceLock::new();
    PORTS.get_or_init(Default::default)
}

/// The in-app ports listening now, by name (`virtual:…`), sorted.
pub fn list() -> Vec<String> {
    let mut names: Vec<String> = ports()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .keys()
        .cloned()
        .collect();
    names.sort();
    names
}

/// Open the in-app port `name` the way a monitor opens a device.
pub fn open(name: &str) -> io::Result<PortStream> {
    let mut ports = ports().lock().unwrap_or_else(PoisonError::into_inner);
    let slot = ports.get_mut(name).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "no simulator is playing on this virtual port",
        )
    })?;
    if slot.opened.upgrade().is_some() {
        return Err(io::Error::new(
            io::ErrorKind::ResourceBusy,
            "another monitor has this virtual port open",
        ));
    }
    let (device_end, monitor_end) = tokio::io::duplex(BUFFER);
    slot.connect.send(device_end).map_err(|_| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "the simulator on this virtual port stopped",
        )
    })?;
    let guard = Arc::new(());
    slot.opened = Arc::downgrade(&guard);
    Ok(PortStream {
        inner: monitor_end,
        _guard: guard,
    })
}

/// A monitor's end of an in-app port. Dropping it closes the port, which
/// the device sees as a hang-up.
#[derive(Debug)]
pub struct PortStream {
    inner: DuplexStream,
    _guard: Arc<()>,
}

impl AsyncRead for PortStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for PortStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// The device's end of an in-app port: listening for as long as it lives.
#[derive(Debug)]
pub struct Listener {
    name: String,
    connects: mpsc::UnboundedReceiver<DuplexStream>,
    /// The attached monitor, while one is.
    current: Option<DuplexStream>,
}

impl Listener {
    /// Start listening on `name`. Fails while another simulator in this app
    /// plays on the same name.
    pub fn bind(name: &str) -> io::Result<Self> {
        let mut ports = ports().lock().unwrap_or_else(PoisonError::into_inner);
        if ports.contains_key(name) {
            return Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                format!("another simulator already plays on {name}"),
            ));
        }
        let (connect, connects) = mpsc::unbounded_channel();
        ports.insert(
            name.to_owned(),
            Slot {
                connect,
                opened: Weak::new(),
            },
        );
        Ok(Self {
            name: name.to_owned(),
            connects,
            current: None,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Whether a monitor has the port open.
    pub fn attached(&self) -> bool {
        self.current.is_some()
    }

    /// The next bytes a monitor sends. Waits while none is attached, and
    /// across a monitor closing the port and the next one opening it.
    /// Cancel-safe: use it in `select!`.
    pub async fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            match &mut self.current {
                None => match self.connects.recv().await {
                    Some(stream) => self.current = Some(stream),
                    // The slot (and its sender) lives as long as `self`.
                    None => std::future::pending::<()>().await,
                },
                Some(stream) => match stream.read(buffer).await {
                    Ok(count) if count > 0 => return Ok(count),
                    // The monitor closed the port.
                    Ok(_) | Err(_) => self.current = None,
                },
            }
        }
    }

    /// Send `bytes` to the attached monitor. With none attached they are
    /// lost, as on a line with nothing plugged in, and the write succeeds.
    pub async fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        // A monitor that opened the port since the last read gets the bytes.
        while let Ok(stream) = self.connects.try_recv() {
            self.current = Some(stream);
        }
        let Some(stream) = &mut self.current else {
            return Ok(());
        };
        if stream.write_all(bytes).await.is_err() {
            // The monitor closed the port mid-write: nobody gets the rest.
            self.current = None;
        }
        Ok(())
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        ports()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.name);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn name(test: &str) -> String {
        vt_protocol::in_app_port(&format!("unit-{test}-{}", std::process::id()))
    }

    async fn read_some(stream: &mut PortStream) -> Vec<u8> {
        let mut buffer = [0u8; 64];
        let count = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buffer))
            .await
            .expect("bytes in time")
            .expect("a read");
        buffer[..count].to_vec()
    }

    #[tokio::test]
    async fn a_monitor_and_the_device_exchange_bytes() {
        let name = name("exchange");
        assert_eq!(
            open(&name).expect_err("nothing listens yet").kind(),
            io::ErrorKind::NotFound
        );
        let mut device = Listener::bind(&name).expect("the port");
        assert!(list().contains(&name));
        assert_eq!(
            Listener::bind(&name)
                .expect_err("one device per name")
                .kind(),
            io::ErrorKind::AddrInUse
        );

        // Printed while nobody listens: lost, without an error.
        device.write_all(b"lost\r\n").await.expect("no error");
        assert!(!device.attached());

        let mut monitor = open(&name).expect("the monitor opens it");
        assert_eq!(
            open(&name).expect_err("one monitor at a time").kind(),
            io::ErrorKind::ResourceBusy
        );
        device.write_all(b"T=21.5\r\n").await.expect("written");
        assert!(device.attached());
        assert_eq!(read_some(&mut monitor).await, b"T=21.5\r\n");

        monitor.write_all(b"READ\r\n").await.expect("sent");
        let mut buffer = [0u8; 64];
        let count = device.read(&mut buffer).await.expect("read");
        assert_eq!(&buffer[..count], b"READ\r\n");

        // Closing the monitor frees the port for the next one.
        drop(monitor);
        let mut next = open(&name).expect("free again");
        next.write_all(b"HELP\r\n").await.expect("sent");
        let count = tokio::time::timeout(Duration::from_secs(5), device.read(&mut buffer))
            .await
            .expect("in time")
            .expect("read");
        assert_eq!(&buffer[..count], b"HELP\r\n");

        // Stopping the device takes the port away: the monitor reads its end.
        drop(device);
        assert!(!list().contains(&name));
        let mut rest = Vec::new();
        assert_eq!(next.read_to_end(&mut rest).await.expect("end of file"), 0);
        assert_eq!(
            open(&name).expect_err("gone").kind(),
            io::ErrorKind::NotFound
        );
    }
}
