use std::{
    io::ErrorKind,
    net::{Ipv4Addr, TcpListener, UdpSocket},
};

pub(crate) fn mixed_port() -> anyhow::Result<u16> {
    for _ in 0..64 {
        let port = 49152 | (uuid::Uuid::new_v4().as_u128() as u16);
        let address = (Ipv4Addr::LOCALHOST, port);
        let bind = || {
            let _tcp = TcpListener::bind(address)?;
            UdpSocket::bind(address)
        };
        match bind() {
            Ok(_) => return Ok(port),
            Err(error) if matches!(error.kind(), ErrorKind::AddrInUse | ErrorKind::PermissionDenied) => {}
            Err(error) => return Err(error.into()),
        }
    }
    anyhow::bail!("Could not allocate a loopback port for both TCP and UDP")
}
