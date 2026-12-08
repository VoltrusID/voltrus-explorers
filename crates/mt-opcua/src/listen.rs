//! The TCP listener the built-in servers run on.
//!
//! An unspecified address (`::` or `0.0.0.0`) means every interface, IPv4 and IPv6. A plain
//! `[::]` bind does not give that everywhere: Windows (and Linux with `net.ipv6.bindv6only=1`)
//! turns `IPV6_V6ONLY` on for new sockets, so `127.0.0.1` would be refused. The socket is made
//! dual-stack explicitly instead; async-opcua serves one listener, so where IPv6 or dual-stack
//! sockets are missing it falls back to IPv4 alone.

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener};

use socket2::{Domain, Protocol, Socket, Type};

/// A non-blocking listener on `address`:`port` (port 0 picks a free one). An explicit address is
/// bound as given; an unspecified one listens on every IPv4 and IPv6 interface.
pub fn listen(address: IpAddr, port: u16) -> io::Result<TcpListener> {
    let listener = if address.is_unspecified() {
        match dual_stack(port) {
            Ok(listener) => listener,
            // A taken port is taken for IPv4 too; anything else may be a system without IPv6.
            Err(error) if error.kind() == io::ErrorKind::AddrInUse => return Err(error),
            Err(_) => TcpListener::bind((Ipv4Addr::UNSPECIFIED, port))?,
        }
    } else {
        TcpListener::bind((address, port))?
    };
    listener.set_nonblocking(true)?;
    Ok(listener)
}

/// `[::]:port` with `IPV6_V6ONLY` off: IPv4 clients arrive as `::ffff:a.b.c.d`.
fn dual_stack(port: u16) -> io::Result<TcpListener> {
    let socket = Socket::new(Domain::IPV6, Type::STREAM, Some(Protocol::TCP))?;
    socket.set_only_v6(false)?;
    // What std's bind does on Unix, so a restarted server gets its port back at once. Not on
    // Windows, where SO_REUSEADDR would let another program take a port in use.
    #[cfg(not(windows))]
    socket.set_reuse_address(true)?;
    socket.bind(&SocketAddr::from((Ipv6Addr::UNSPECIFIED, port)).into())?;
    socket.listen(1024)?;
    Ok(socket.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpStream;
    use std::time::Duration;

    fn reaches(listener: &TcpListener, ip: IpAddr) -> bool {
        let port = listener.local_addr().unwrap().port();
        TcpStream::connect_timeout(&SocketAddr::new(ip, port), Duration::from_secs(2)).is_ok()
    }

    #[test]
    fn every_interface_takes_ipv4_and_ipv6() {
        for any in [
            IpAddr::V6(Ipv6Addr::UNSPECIFIED),
            IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        ] {
            let listener = listen(any, 0).expect("listen on every interface");
            assert!(
                reaches(&listener, IpAddr::V4(Ipv4Addr::LOCALHOST)),
                "127.0.0.1 via {any}"
            );
            assert!(
                reaches(&listener, IpAddr::V6(Ipv6Addr::LOCALHOST)),
                "[::1] via {any}"
            );
        }
    }

    #[test]
    fn an_explicit_address_is_bound_as_given() {
        let v4 = listen(IpAddr::V4(Ipv4Addr::LOCALHOST), 0).expect("listen on 127.0.0.1");
        assert_eq!(
            v4.local_addr().unwrap().ip(),
            IpAddr::V4(Ipv4Addr::LOCALHOST)
        );
        assert!(reaches(&v4, IpAddr::V4(Ipv4Addr::LOCALHOST)));
        assert!(!reaches(&v4, IpAddr::V6(Ipv6Addr::LOCALHOST)));

        let v6 = listen(IpAddr::V6(Ipv6Addr::LOCALHOST), 0).expect("listen on [::1]");
        assert_eq!(
            v6.local_addr().unwrap().ip(),
            IpAddr::V6(Ipv6Addr::LOCALHOST)
        );
        assert!(reaches(&v6, IpAddr::V6(Ipv6Addr::LOCALHOST)));
        assert!(!reaches(&v6, IpAddr::V4(Ipv4Addr::LOCALHOST)));
    }

    #[test]
    fn a_taken_port_is_reported() {
        let held = listen(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0).expect("listen");
        let port = held.local_addr().unwrap().port();
        let error = listen(IpAddr::V6(Ipv6Addr::UNSPECIFIED), port).expect_err("port in use");
        assert_eq!(error.kind(), io::ErrorKind::AddrInUse);
    }
}
