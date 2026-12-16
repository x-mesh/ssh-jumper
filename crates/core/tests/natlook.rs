use std::mem::{offset_of, size_of};
use std::net::{Ipv4Addr, SocketAddrV4};

use ssh_jumper_core::natlook::*;

#[test]
fn layout_matches_xnu() {
    assert_eq!(size_of::<PfiocNatlook>(), 84);
    assert_eq!(offset_of!(PfiocNatlook, saddr), 0);
    assert_eq!(offset_of!(PfiocNatlook, daddr), 16);
    assert_eq!(offset_of!(PfiocNatlook, rsaddr), 32);
    assert_eq!(offset_of!(PfiocNatlook, rdaddr), 48);
    assert_eq!(offset_of!(PfiocNatlook, sxport), 64);
    assert_eq!(offset_of!(PfiocNatlook, dxport), 68);
    assert_eq!(offset_of!(PfiocNatlook, rsxport), 72);
    assert_eq!(offset_of!(PfiocNatlook, rdxport), 76);
    assert_eq!(offset_of!(PfiocNatlook, af), 80);
    assert_eq!(offset_of!(PfiocNatlook, proto), 81);
    assert_eq!(offset_of!(PfiocNatlook, proto_variant), 82);
    assert_eq!(offset_of!(PfiocNatlook, direction), 83);
    assert_eq!(DIOCNATLOOK, 0xC054_4417);
    assert_eq!(PF_OUT, 2);
}

#[test]
fn query_fills_fields() {
    let peer = SocketAddrV4::new(Ipv4Addr::new(10, 1, 2, 3), 0x1234);
    let local = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 12300);
    let q = query(peer, local);
    assert_eq!(q.af, 2);
    assert_eq!(q.proto, 6);
    assert_eq!(q.direction, PF_OUT);
    assert_eq!(q.proto_variant, 0);
    assert_eq!(q.saddr[..4], [10, 1, 2, 3]);
    assert_eq!(q.saddr[4..], [0; 12]);
    assert_eq!(q.daddr[..4], [127, 0, 0, 1]);
    assert_eq!(q.sxport, [0x12, 0x34, 0, 0]);
    assert_eq!(
        q.dxport,
        12300u16
            .to_be_bytes()
            .into_iter()
            .chain([0, 0])
            .collect::<Vec<_>>()[..]
    );
    assert_eq!(q.rdaddr, [0; 16]);
    assert_eq!(q.rdxport, [0; 4]);
}

#[test]
fn bytes_at_documented_offsets() {
    let q = query(
        SocketAddrV4::new(Ipv4Addr::new(10, 1, 2, 3), 0x1234),
        SocketAddrV4::new(Ipv4Addr::LOCALHOST, 80),
    );
    let bytes: [u8; 84] = unsafe { std::mem::transmute(q) };
    assert_eq!(bytes[64..66], [0x12, 0x34]);
    assert_eq!(bytes[80], 2);
    assert_eq!(bytes[81], 6);
    assert_eq!(bytes[83], 2);
}

#[test]
fn original_dst_reads_rd_fields() {
    let mut r = PfiocNatlook::default();
    r.rdaddr[..4].copy_from_slice(&[192, 168, 7, 9]);
    r.rdxport[..2].copy_from_slice(&443u16.to_be_bytes());
    r.rsaddr[..4].copy_from_slice(&[1, 1, 1, 1]);
    assert_eq!(
        original_dst(&r),
        SocketAddrV4::new(Ipv4Addr::new(192, 168, 7, 9), 443)
    );
}
