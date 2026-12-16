use std::mem::{offset_of, size_of};
use std::net::{Ipv4Addr, SocketAddrV4};

pub const AF_INET: u8 = 2;
pub const IPPROTO_TCP: u8 = 6;
pub const PF_OUT: u8 = 2;
/// _IOWR('D', 23, struct pfioc_natlook): IOC_INOUT | (84 << 16) | ('D' << 8) | 23.
pub const DIOCNATLOOK: u64 = 0xC054_4417;

/// 주소 하나(`struct pf_addr`)는 16바이트 union이다. IPv4는 앞 4바이트를 쓴다.
pub type PfAddr = [u8; 16];
/// `union pf_state_xport`(4바이트). 포트는 앞 2바이트에 네트워크 바이트 순서로 들어간다.
pub type PfXport = [u8; 4];

/// xnu bsd/net/pfvar.h의 `struct pfioc_natlook`. sshuttle 2.0.0 methods/pf.py(Darwin)와 같은 배치다.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PfiocNatlook {
    pub saddr: PfAddr,
    pub daddr: PfAddr,
    pub rsaddr: PfAddr,
    pub rdaddr: PfAddr,
    pub sxport: PfXport,
    pub dxport: PfXport,
    pub rsxport: PfXport,
    pub rdxport: PfXport,
    pub af: u8,
    pub proto: u8,
    pub proto_variant: u8,
    pub direction: u8,
}

const _: () = assert!(size_of::<PfiocNatlook>() == 84);
const _: () = assert!(offset_of!(PfiocNatlook, sxport) == 64);
const _: () = assert!(offset_of!(PfiocNatlook, rdxport) == 76);
const _: () = assert!(offset_of!(PfiocNatlook, af) == 80);
const _: () = assert!(PF_OUT == 2);
const _: () = assert!(DIOCNATLOOK == 0xC0000000 | (84 << 16) | ((b'D' as u64) << 8) | 23);

fn addr_bytes(ip: Ipv4Addr) -> PfAddr {
    let mut out = [0u8; 16];
    out[..4].copy_from_slice(&ip.octets());
    out
}

fn xport_bytes(port: u16) -> PfXport {
    let mut out = [0u8; 4];
    out[..2].copy_from_slice(&port.to_be_bytes());
    out
}

/// `peer`는 수락한 연결의 상대 주소, `local`은 수락한 소켓의 로컬 주소다.
pub fn query(peer: SocketAddrV4, local: SocketAddrV4) -> PfiocNatlook {
    PfiocNatlook {
        saddr: addr_bytes(*peer.ip()),
        daddr: addr_bytes(*local.ip()),
        sxport: xport_bytes(peer.port()),
        dxport: xport_bytes(local.port()),
        af: AF_INET,
        proto: IPPROTO_TCP,
        direction: PF_OUT,
        ..PfiocNatlook::default()
    }
}

pub fn original_dst(result: &PfiocNatlook) -> SocketAddrV4 {
    let [a, b, c, d, ..] = result.rdaddr;
    let port = u16::from_be_bytes([result.rdxport[0], result.rdxport[1]]);
    SocketAddrV4::new(Ipv4Addr::new(a, b, c, d), port)
}
