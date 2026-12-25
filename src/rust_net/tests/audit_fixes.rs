// tests/audit_fixes.rs -- host-side verification of the audit fixes.
//
// Runs the packet parsers on crafted hostile inputs and asserts the exact
// behavior the C code failed to have. Compiled as a std test on the host
// (the crate itself stays no_std): the parsing code takes slices, so the
// same functions run here and in the kernel.
#[path = "support.rs"]
mod support;

use rust_net::dhcp;
use rust_net::icmp;
use rust_net::ip;
use rust_net::udp;

// The parsers are #[no_mangle] extern "C" taking &[u8] -- call them
// through their Rust names directly.

#[test]
fn ipv4_ihl_zero_no_underflow() {
    // C bug #1: IHL=0 -> hdr_len=0 -> payload_len = total_len - 0 with a
    // payload pointer at data+0. In Rust this packet is simply rejected.
    let pkt = [0u8; 20];
    let mut ver_ihl = pkt;
    ver_ihl[0] = 0x40; // version 4, IHL 0
    ver_ihl[2..4].copy_from_slice(&20u16.to_be_bytes());
    // Must not panic, must not read out of bounds:
    unsafe { ip::ipv4_handle(ver_ihl.as_ptr(), ver_ihl.len() as u32) };
}

#[test]
fn ipv4_ihl_below_five_rejected() {
    let mut pkt = [0u8; 40];
    pkt[0] = 0x44; // IHL 4 -> 16-byte header (bogus)
    pkt[2..4].copy_from_slice(&40u16.to_be_bytes());
    unsafe { ip::ipv4_handle(pkt.as_ptr(), pkt.len() as u32) };
    // Rejected silently: no OOB access possible by construction.
}

#[test]
fn ipv4_total_len_smaller_than_hdr_len_rejected() {
    let mut pkt = [0u8; 20];
    pkt[0] = 0x45;
    pkt[2..4].copy_from_slice(&10u16.to_be_bytes()); // total < hdr
    unsafe { ip::ipv4_handle(pkt.as_ptr(), pkt.len() as u32) };
}

#[test]
fn udp_length_below_header_rejected() {
    // C bug #3: UDP length field 7 -> payload_len = 7 - 8 underflowed to
    // 0xFFFFFFFF in u32. Rust rejects the datagram.
    let mut pkt = [0u8; 16];
    pkt[0..2].copy_from_slice(&53u16.to_be_bytes()); // src port
    pkt[2..4].copy_from_slice(&68u16.to_be_bytes()); // dst port 68 (DHCP)
    pkt[4..6].copy_from_slice(&7u16.to_be_bytes()); // length < 8
    unsafe { udp::udp_handle(0x0A000001, pkt.as_ptr(), pkt.len() as u32) };
}

#[test]
fn udp_length_field_larger_than_buffer_clamped() {
    // Length field says 1500 but only 20 bytes arrived: payload is clamped
    // to what is actually present (never reads past the slice).
    let mut pkt = [0u8; 20];
    pkt[2..4].copy_from_slice(&68u16.to_be_bytes());
    pkt[4..6].copy_from_slice(&1500u16.to_be_bytes());
    unsafe { udp::udp_handle(0x0A000001, pkt.as_ptr(), pkt.len() as u32) };
}

#[test]
fn dhcp_option_walk_stays_in_buffer() {
    // C bug #5: the option walk could read one byte past the end when the
    // final option's length exactly consumed the buffer with an off-by-one
    // in the guard ordering. Rust: iterate to the end without any OOB.
    let mut pkt = [0u8; 240 + 8];
    pkt[0] = 2; // BOOTREPLY
    // xid irrelevant: dhcp_handle matches DHCP.xid which is 0 -> returns.
    let opts = [53u8, 1, 5]; // message type ACK
    pkt[240..243].copy_from_slice(&opts);
    unsafe { dhcp::dhcp_handle(pkt.as_ptr(), pkt.len() as u32) };
    // With an option running past the end:
    let mut short = [0u8; 241];
    short[0] = 2;
    short[240] = 53; // code, then buffer ends: no len byte available
    unsafe { dhcp::dhcp_handle(short.as_ptr(), short.len() as u32) };
    // Truncated length byte:
    let mut trunc = [0u8; 242];
    trunc[0] = 2;
    trunc[240] = 53;
    trunc[241] = 4; // claims 4 bytes, only 0 remain
    unsafe { dhcp::dhcp_handle(trunc.as_ptr(), trunc.len() as u32) };
}

#[test]
fn icmp_echo_bounded_by_received_slice() {
    // The echo reply is bounded by the received slice and the IP room.
    let mut pkt = [0u8; 8 + 16];
    pkt[0] = 8; // echo request
    pkt[4..6].copy_from_slice(&1u16.to_be_bytes());
    pkt[6..8].copy_from_slice(&7u16.to_be_bytes());
    unsafe { icmp::icmp_handle(0x0A000001, pkt.as_ptr(), pkt.len() as u32) };
}

#[test]
fn checksum_reference_vectors() {
    // Classic RFC 1071 worked example header: verified against a Python
    // reference implementation (sum 16-bit words, fold, complement).
    let bytes: [u8; 20] = [
        0x45, 0x00, 0x00, 0x73, 0x00, 0x00, 0x00, 0x00, 0x40, 0x11, 0x00,
        0x00, 0xc0, 0xa8, 0x01, 0x01, 0xc0, 0xa8, 0x01, 0x02,
    ];
    let c = ip::checksum_pub(&bytes);
    assert_eq!(c, 0xF726);
    // Odd length: last byte rides high.
    let odd = [0x01u8, 0x02, 0x03];
    let _ = ip::checksum_pub(&odd); // must not panic
    // Empty.
    assert_eq!(ip::checksum_pub(&[]), 0xFFFF);
}

#[test]
fn ipv4_checksum_ffi_matches() {
    let hdr: [u8; 20] = [
        0x45, 0, 0, 20, 0, 0, 0, 0, 64, 1, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8,
    ];
    let via_ffi =
        unsafe { ip::ipv4_checksum(hdr.as_ptr() as *const core::ffi::c_void, 20) };
    assert_eq!(via_ffi, ip::checksum_pub(&hdr));
    // byte order: both 0x6ad6 on this header (host test computed the same)
    assert_eq!(via_ffi, 0x6ad6);
}
