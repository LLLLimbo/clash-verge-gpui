use std::{
    io,
    net::{Ipv4Addr, SocketAddrV4},
    ptr,
};

use anyhow::{Context as _, Result, ensure};
use ipnet::Ipv4Net;
use serde_json::json;
use serde_yaml_ng::{Mapping, to_value};
use windows_sys::Win32::{
    Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR},
    NetworkManagement::{
        IpHelper::{
            FreeMibTable, GetExtendedTcpTable, GetIfEntry2, GetUnicastIpAddressTable, IF_TYPE_ETHERNET_CSMACD,
            IF_TYPE_IEEE80211, MIB_IF_ROW2, MIB_TCPROW_OWNER_PID, MIB_TCPTABLE_OWNER_PID, MIB_UNICASTIPADDRESS_ROW,
            TCP_TABLE_OWNER_PID_LISTENER,
        },
        Ndis::IfOperStatusUp,
    },
    Networking::WinSock::{AF_INET, IpDadStatePreferred},
};

use crate::LanInterface;

fn private_network(ip: Ipv4Addr, prefix: u8) -> Option<Ipv4Net> {
    let network = Ipv4Net::new(ip, prefix).ok()?;
    (prefix < 32 && network.network().is_private() && network.broadcast().is_private()).then_some(network)
}

fn interface(row: &MIB_UNICASTIPADDRESS_ROW) -> Option<LanInterface> {
    if row.DadState != IpDadStatePreferred || row.SkipAsSource != 0 {
        return None;
    }
    // SAFETY: GetUnicastIpAddressTable(AF_INET) supplies IPv4 rows with initialized interface LUIDs.
    let (ip, luid) = unsafe { (row.Address.Ipv4.sin_addr.S_un.S_addr, row.InterfaceLuid.Value) };
    let address = private_network(Ipv4Addr::from(ip.to_ne_bytes()), row.OnLinkPrefixLength)?;
    let mut adapter = MIB_IF_ROW2 {
        InterfaceLuid: row.InterfaceLuid,
        ..Default::default()
    };
    // SAFETY: The output row has a valid interface identifier and remains writable throughout the call.
    if unsafe { GetIfEntry2(&mut adapter) } != NO_ERROR
        || adapter.OperStatus != IfOperStatusUp
        || !matches!(adapter.Type, IF_TYPE_ETHERNET_CSMACD | IF_TYPE_IEEE80211)
    {
        return None;
    }
    let count = adapter.Alias.iter().position(|&unit| unit == 0)?;
    let name = String::from_utf16_lossy(&adapter.Alias[..count]);
    Some(LanInterface { name, address, luid })
}

pub(crate) fn interfaces() -> Result<Vec<LanInterface>> {
    let mut table = ptr::null_mut();
    // SAFETY: A successful call returns a table with NumEntries contiguous rows. All selected fields
    // are copied before the sole FreeMibTable call, and no reference to the allocation escapes.
    unsafe {
        let status = GetUnicastIpAddressTable(AF_INET, &mut table);
        if status != NO_ERROR {
            return Err(io::Error::from_raw_os_error(status as i32)).context("无法读取本机网卡");
        }
        let rows = std::slice::from_raw_parts(ptr::addr_of!((*table).Table).cast(), (*table).NumEntries as usize);
        let mut items: Vec<_> = rows.iter().filter_map(interface).collect();
        FreeMibTable(table.cast());
        items.sort_by_key(|item| item.address.addr());
        Ok(items)
    }
}

impl LanInterface {
    pub const fn endpoint(&self, port: u16) -> SocketAddrV4 {
        SocketAddrV4::new(self.address.addr(), port)
    }

    pub(crate) fn ensure_available(&self, interfaces: &[Self]) -> Result<()> {
        ensure!(interfaces.contains(self), "局域网地址已变更，请刷新后重新选择网卡");
        Ok(())
    }

    pub(crate) fn allowed(&self) -> [Ipv4Net; 2] {
        [Ipv4Net::from(Ipv4Addr::LOCALHOST), self.address.trunc()]
    }
}

pub(crate) fn prepare(runtime: &mut Mapping, port: u16, lan: Option<&LanInterface>) -> Result<()> {
    runtime.insert("mixed-port".into(), port.into());
    runtime.insert("allow-lan".into(), lan.is_some().into());
    runtime.insert("bind-address".into(), "127.0.0.1".into());
    if let Some(lan) = lan {
        ensure!(port != 0, "请先开启混合端口");
        runtime.insert("lan-allowed-ips".into(), to_value(lan.allowed())?);
        let listener = json!({
            "name": "gpui-lan",
            "type": "mixed",
            "listen": lan.address.addr(),
            "port": port,
            "udp": false
        });
        runtime.insert("listeners".into(), to_value([listener])?);
    }
    Ok(())
}

pub(crate) fn confirm_listener(pid: u32, endpoint: SocketAddrV4) -> Result<()> {
    let mut buffer = vec![0u32; 1024];
    loop {
        let mut size = (buffer.len() * size_of::<u32>()).try_into()?;
        // SAFETY: The buffer is DWORD-aligned with size writable bytes and all reserved arguments are zero.
        let status = unsafe {
            GetExtendedTcpTable(
                buffer.as_mut_ptr().cast(),
                &mut size,
                0,
                AF_INET.into(),
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            )
        };
        if status == ERROR_INSUFFICIENT_BUFFER {
            buffer.resize((size as usize).div_ceil(size_of::<u32>()), 0);
            continue;
        }
        if status != NO_ERROR {
            return Err(io::Error::from_raw_os_error(status as i32)).context("无法检查局域网端口");
        }
        // SAFETY: On success the IPv4 owner table contains dwNumEntries contiguous DWORD-aligned
        // rows. The buffer outlives the slice and all fields are integers.
        let rows = unsafe {
            let table = buffer.as_ptr().cast::<MIB_TCPTABLE_OWNER_PID>();
            std::slice::from_raw_parts(
                ptr::addr_of!((*table).table).cast::<MIB_TCPROW_OWNER_PID>(),
                (*table).dwNumEntries as usize,
            )
        };
        ensure!(
            rows.iter().any(|row| {
                row.dwOwningPid == pid
                    && row.dwLocalAddr.to_ne_bytes() == endpoint.ip().octets()
                    && u16::from_be(row.dwLocalPort as u16) == endpoint.port()
            }),
            "内核未能监听 {endpoint}，请检查网卡和端口占用"
        );
        return Ok(());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn only_private_subnets_are_offered_for_sharing() -> Result<()> {
        for addr in ["192.168.5.7/24", "10.1.2.3/8", "172.24.0.1/12"] {
            let net = addr.parse::<Ipv4Net>()?;
            assert_eq!(private_network(net.addr(), net.prefix_len()), Some(net));
        }
        for addr in [
            "0.0.0.0/0",
            "10.1.2.3/7",
            "172.16.0.1/11",
            "192.168.0.1/15",
            "127.0.0.1/8",
            "192.168.1.2/32",
            "203.0.113.1/24",
        ] {
            let net = addr.parse::<Ipv4Net>()?;
            assert!(private_network(net.addr(), net.prefix_len()).is_none());
        }
        for lan in interfaces()? {
            ensure!(lan.address.addr().is_private() && !lan.name.is_empty());
        }
        Ok(())
    }

    #[test]
    fn confirms_the_exact_ipv4_listener_and_its_owner() -> Result<()> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let endpoint = SocketAddrV4::new(Ipv4Addr::LOCALHOST, listener.local_addr()?.port());
        let pid = std::process::id();
        confirm_listener(pid, endpoint)?;
        assert!(confirm_listener(pid.wrapping_add(1), endpoint).is_err());
        drop(listener);
        assert!(confirm_listener(pid, endpoint).is_err());
        Ok(())
    }
}
