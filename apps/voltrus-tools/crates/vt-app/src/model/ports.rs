//! Whether a port is free for a simulator, asked without listening on it.
//!
//! Windows Firewall asks the user about a program that listens for TCP, or opens a UDP port, on
//! more than the loopback address. Simulators listen on 127.0.0.1, so looking for a free port must
//! not do more: the TCP check binds every address, which finds a port held on any of them, but
//! never listens, and the UDP check binds 127.0.0.1 only.

use std::io;
use std::net::{Ipv4Addr, SocketAddr};

use socket2::{Domain, Socket, Type};

/// Whether no program holds TCP `port`, on any IPv4 address of this computer.
pub fn tcp_free(port: u16) -> bool {
    tcp_probe(port).is_ok()
}

/// Whether UDP `port` can be opened on 127.0.0.1: no program holds it there or on every address.
/// One that holds it only on a network card's address does not get in a simulator's way.
pub fn udp_free(port: u16) -> bool {
    udp_probe(port).is_ok()
}

fn tcp_probe(port: u16) -> io::Result<Socket> {
    let socket = Socket::new(Domain::IPV4, Type::STREAM, None)?;
    // Linux: a connection closed a moment ago does not hold the port, a listener does. On macOS
    // this option would hide a listener on one address, so there it stays off.
    #[cfg(target_os = "linux")]
    socket.set_reuse_address(true)?;
    bind(&socket, Ipv4Addr::UNSPECIFIED, port)?;
    Ok(socket)
}

fn udp_probe(port: u16) -> io::Result<Socket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, None)?;
    bind(&socket, Ipv4Addr::LOCALHOST, port)?;
    Ok(socket)
}

fn bind(socket: &Socket, address: Ipv4Addr, port: u16) -> io::Result<()> {
    // Without it Windows lets one program bind every address while another holds the port on one,
    // and the other way round.
    #[cfg(windows)]
    exclusive(socket)?;
    socket.bind(&SocketAddr::from((address, port)).into())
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

    /// Addresses a program may hold a port on. macOS has no second loopback address.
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
    fn a_udp_port_held_here_or_everywhere_is_busy() {
        for address in ["127.0.0.1", "0.0.0.0"] {
            let held = UdpSocket::bind((address, 0)).expect("a port to hold");
            let port = held.local_addr().expect("its address").port();
            assert!(!udp_free(port), "{port} is held on {address}");
        }
    }

    /// Port 0: the system picks a free one.
    #[test]
    fn the_check_does_not_listen_on_the_network() {
        let tcp = tcp_probe(0).expect("a free TCP port");
        let address = tcp.local_addr().expect("its address");
        let port = address.as_socket().expect("an IP address").port();
        let loopback = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        assert!(
            TcpStream::connect_timeout(&loopback, Duration::from_secs(5)).is_err(),
            "nothing answers on the port while it is checked"
        );

        let udp = udp_probe(0).expect("a free UDP port");
        let address = udp.local_addr().expect("its address");
        let address = address.as_socket().expect("an IP address");
        assert!(address.ip().is_loopback(), "{address}");
    }
}
