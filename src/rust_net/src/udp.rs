// udp.rs -- UDP send/receive (replacement for udp.c).
//
// AUDIT FIX (C bug #3): the length field is validated before subtraction;
// a datagram claiming fewer bytes than its own header is dropped, not
// wrapped into a giant payload length.
use crate::slice_from;
use crate::{ip::IPV4_HEADER_SIZE, ETH_MTU};

pub(crate) const UDP_HEADER_SIZE: usize = 8;
const DHCP_CLIENT_PORT: u16 = 68;

/// Handle an incoming UDP datagram (the IP payload slice).
#[no_mangle]
pub unsafe extern "C" fn udp_handle(_src_ip: u32, data: *const u8, len: u32) {
    let buf = slice_from(data, len);
    if buf.len() < UDP_HEADER_SIZE {
        return;
    }
    let dst_port = u16::from_be_bytes([buf[2], buf[3]]);
    let length_field = u16::from_be_bytes([buf[4], buf[5]]) as usize;

    // AUDIT FIX: reject (don't wrap) a bogus length. The C code computed
    // payload_len = length - 8 in u32, underflowing to ~4 GiB.
    if length_field < UDP_HEADER_SIZE {
        return;
    }
    // The datagram cannot carry more than the IP payload it arrived in.
    let payload_len = length_field.min(buf.len() - UDP_HEADER_SIZE);
    let payload = &buf[UDP_HEADER_SIZE..UDP_HEADER_SIZE + payload_len];

    match dst_port {
        DHCP_CLIENT_PORT => crate::dhcp::dhcp_handle(payload.as_ptr(), payload.len() as u32),
        _ => {}
    }
}

/// Send a UDP datagram. The length field is written from the true size
// (never truncated through a u16 cast without a bounds check first).
#[no_mangle]
pub unsafe extern "C" fn udp_send(
    dst_ip: u32,
    src_port: u16,
    dst_port: u16,
    payload: *const core::ffi::c_void,
    payload_len: u32,
) {
    let payload_len = payload_len as usize;
    let udp_len = UDP_HEADER_SIZE + payload_len;
    // Both the UDP length field (u16) and the IP layer cap this: refuse
    // oversize rather than truncate the length field to garbage.
    if udp_len > ETH_MTU - IPV4_HEADER_SIZE || udp_len > u16::MAX as usize {
        return;
    }

    let mut buf = [0u8; ETH_MTU];
    buf[0..2].copy_from_slice(&src_port.to_be_bytes());
    buf[2..4].copy_from_slice(&dst_port.to_be_bytes());
    buf[4..6].copy_from_slice(&(udp_len as u16).to_be_bytes());
    buf[6..8].copy_from_slice(&0u16.to_be_bytes()); // checksum 0 (IPv4-optional)

    if payload_len > 0 && !payload.is_null() {
        let src = core::slice::from_raw_parts(payload as *const u8, payload_len);
        buf[UDP_HEADER_SIZE..udp_len].copy_from_slice(src);
    }

    crate::ip::ipv4_send(
        dst_ip,
        17, // IP_PROTO_UDP
        buf.as_ptr() as *const core::ffi::c_void,
        udp_len as u32,
    );
}
