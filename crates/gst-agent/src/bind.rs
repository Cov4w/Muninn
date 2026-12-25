use std::{
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener},
};

#[derive(Debug)]
pub enum BindError {
    WildcardForbidden,
    AddressForbidden,
    WhoisDenied,
    Io(io::Error),
}

pub fn validate(ip: IpAddr, allow_loopback: bool) -> Result<(), BindError> {
    if ip.is_unspecified() {
        return Err(BindError::WildcardForbidden);
    }
    if allow_loopback && (ip == Ipv4Addr::LOCALHOST || ip == std::net::Ipv6Addr::LOCALHOST) {
        return Ok(());
    }
    match ip {
        IpAddr::V4(addr) if matches!(addr.octets(), [100, 64..=127, _, _]) => Ok(()),
        _ => Err(BindError::AddressForbidden),
    }
}

pub fn bind(addr: SocketAddr, allow_loopback: bool) -> Result<TcpListener, BindError> {
    validate(addr.ip(), allow_loopback)?;
    let listener = TcpListener::bind(addr).map_err(BindError::Io)?;
    #[cfg(target_os = "linux")]
    if !addr.ip().is_loopback() {
        use std::os::fd::AsRawFd;
        // CGNAT addresses alone cannot distinguish Tailscale from another private network.
        let name = c"tailscale0".to_bytes_with_nul();
        if unsafe {
            libc::setsockopt(
                listener.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_BINDTODEVICE,
                name.as_ptr().cast(),
                name.len() as libc::socklen_t,
            )
        } != 0
        {
            return Err(BindError::Io(io::Error::last_os_error()));
        }
    }
    Ok(listener)
}

pub trait Whois {
    fn is_allowlisted(&self, peer: SocketAddr) -> io::Result<bool>;
}
pub fn check_peer(
    peer: SocketAddr,
    require_tailscale_whois: bool,
    whois: Option<&dyn Whois>,
) -> Result<(), BindError> {
    if !require_tailscale_whois || whois.is_some_and(|w| matches!(w.is_allowlisted(peer), Ok(true)))
    {
        Ok(())
    } else {
        Err(BindError::WhoisDenied)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restricted_addresses() {
        for s in ["0.0.0.0", "::"] {
            assert!(matches!(
                validate(s.parse().unwrap(), true),
                Err(BindError::WildcardForbidden)
            ))
        }
        for s in ["100.64.0.0", "100.127.255.255"] {
            assert!(validate(s.parse().unwrap(), false).is_ok())
        }
        for s in [
            "100.63.255.255",
            "100.128.0.0",
            "127.0.0.2",
            "::ffff:127.0.0.1",
        ] {
            assert!(validate(s.parse().unwrap(), true).is_err())
        }
        for s in ["127.0.0.1", "::1"] {
            let ip = s.parse().unwrap();
            assert!(validate(ip, false).is_err());
            assert!(validate(ip, true).is_ok());
        }
    }
    #[test]
    fn whois_fails_closed() {
        struct Lookup(Option<bool>);
        impl Whois for Lookup {
            fn is_allowlisted(&self, _: SocketAddr) -> io::Result<bool> {
                self.0.ok_or(io::ErrorKind::NotFound.into())
            }
        }
        let peer = "100.64.0.1:19480".parse().unwrap();
        assert!(check_peer(peer, false, None).is_ok());
        assert!(check_peer(peer, true, None).is_err());
        for result in [None, Some(false), Some(true)] {
            assert_eq!(
                check_peer(peer, true, Some(&Lookup(result))).is_ok(),
                result == Some(true)
            );
        }
    }
}
