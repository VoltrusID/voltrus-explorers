//! Whether a port is free for a simulator, asked without listening on it.
//!
//! Windows Firewall asks the user about a program that opens a port on more than the loopback
//! address. Simulators listen on 127.0.0.1, so looking for a free port must not do more. What makes
//! it ask (tried on Windows 11 and Windows Server 2025 in CI, 2026-12-28):
//!
//! - TCP: listening. A bind alone does not, so the check binds every address, which finds a port
//!   held on any of them, and never listens.
//! - UDP: binding a given port on every address, even for a moment and without receiving (port 0,
//!   where the system picks one, does not). So the check binds loopback only.

use std::io;
use std::net::{Ipv4Addr, SocketAddr};

use socket2::{Domain, Socket, Type};

/// Whether no program holds TCP `port`, on any IPv4 address of this computer.
pub fn tcp_free(port: u16) -> bool {
    probe(Type::STREAM, Ipv4Addr::UNSPECIFIED, port).is_ok()
}

/// Whether a simulator can take UDP `port` on loopback. On Windows a program holding it on every
/// address may go unnoticed; the simulator still gets what is sent to loopback.
pub fn udp_free(port: u16) -> bool {
    probe_udp(port).is_ok()
}

fn probe_udp(port: u16) -> io::Result<Socket> {
    probe(Type::DGRAM, Ipv4Addr::LOCALHOST, port)
}

fn probe(kind: Type, address: Ipv4Addr, port: u16) -> io::Result<Socket> {
    let socket = Socket::new(Domain::IPV4, kind, None)?;
    // Linux: a connection closed a moment ago does not hold the port, a listener does. On macOS
    // this option would hide a listener on one address, so there it stays off.
    #[cfg(target_os = "linux")]
    if kind == Type::STREAM {
        socket.set_reuse_address(true)?;
    }
    // Without it Windows lets one program bind every address while another holds the port on one.
    #[cfg(windows)]
    exclusive(&socket)?;
    socket.bind(&SocketAddr::from((address, port)).into())?;
    Ok(socket)
}

/// Sets `SO_EXCLUSIVEADDRUSE`: one Winsock call, hence the `unsafe`.
#[cfg(windows)]
#[allow(unsafe_code)]
fn exclusive(socket: &Socket) -> io::Result<()> {
    use std::os::windows::io::AsRawSocket as _;
    use windows_sys::Win32::Networking::WinSock::{
        SO_EXCLUSIVEADDRUSE, SOCKET, SOCKET_ERROR, SOL_SOCKET, setsockopt,
    };
    let on = 1_i32.to_ne_bytes();
    // SAFETY: the socket is open while borrowed, and `on` is the four bytes the option reads.
    let result = unsafe {
        setsockopt(
            socket.as_raw_socket() as SOCKET,
            SOL_SOCKET,
            SO_EXCLUSIVEADDRUSE,
            on.as_ptr(),
            4,
        )
    };
    if result == SOCKET_ERROR {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::net::{TcpListener, TcpStream, UdpSocket};
    use std::time::Duration;

    use super::*;

    /// Addresses a program may hold a TCP port on. macOS has no second loopback address.
    const HOLDERS: &[&str] = if cfg!(target_os = "macos") {
        &["127.0.0.1", "0.0.0.0"]
    } else {
        &["127.0.0.1", "0.0.0.0", "127.0.0.2"]
    };

    #[test]
    fn a_tcp_port_held_on_any_address_is_busy() {
        for address in HOLDERS {
            let held = TcpListener::bind((*address, 0)).expect("a port to hold");
            let port = held.local_addr().expect("its address").port();
            assert!(!tcp_free(port), "{port} is held on {address}");
        }
    }

    #[test]
    fn a_udp_port_held_on_loopback_is_busy() {
        let held = UdpSocket::bind(("127.0.0.1", 0)).expect("a port to hold");
        let port = held.local_addr().expect("its address").port();
        assert!(!udp_free(port), "{port} is held");
    }

    /// Busy, or (Windows) free and the simulator hears its clients all the same.
    #[test]
    fn a_udp_port_held_on_every_address_does_not_deafen_a_simulator() {
        let held = UdpSocket::bind(("0.0.0.0", 0)).expect("a port to hold");
        let port = held.local_addr().expect("its address").port();
        let free = udp_free(port);
        assert!(!free || cfg!(windows), "{port} is held on every address");
        if !free {
            return;
        }
        let simulator = UdpSocket::bind(("127.0.0.1", port)).expect("the simulator's port");
        simulator
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("a timeout");
        let client = UdpSocket::bind(("127.0.0.1", 0)).expect("a client");
        for _ in 0..3 {
            client
                .send_to(b"who-is", ("127.0.0.1", port))
                .expect("a request");
            let mut request = [0; 16];
            let (length, _) = simulator.recv_from(&mut request).expect("the request");
            assert_eq!(&request[..length], b"who-is");
        }
    }

    /// Binding a UDP port on every address makes Windows Firewall ask, however briefly.
    #[test]
    fn the_udp_check_stays_on_loopback() {
        let udp = probe_udp(0).expect("a free UDP port");
        let address = udp.local_addr().expect("its address");
        let ip = address.as_socket().expect("an IP address").ip();
        assert!(ip.is_loopback(), "the check bound {ip}");
    }

    /// Port 0: the system picks a free one.
    #[test]
    fn the_check_does_not_listen() {
        let tcp = probe(Type::STREAM, Ipv4Addr::UNSPECIFIED, 0).expect("a free TCP port");
        let address = tcp.local_addr().expect("its address");
        let port = address.as_socket().expect("an IP address").port();
        let loopback = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        assert!(
            TcpStream::connect_timeout(&loopback, Duration::from_secs(5)).is_err(),
            "nothing answers on the port while it is checked"
        );
    }
}
