// ip.rs -- IPv4 send/receive with header checksum (replacement for ip.c).
//
// Audit fixes baked in:
//   * hdr_len (IHL*4) is validated to sit inside total_len BEFORE the
//     payload length is computed -- the C order underflowed on IHL < 5.
//   * The checksum folds bytes, never dereferencing an unaligned u16.
//   * The identification counter is atomic (C was racy under CONFIG_SMP).
//   * hdr_len < 20 (IHL < 5) and hdr_len > total_len are both rejected.
use crate::slice_from;
use crate::{next_ip_id, ETH_MTU};

pub(crate) const IPV4_HEADER_SIZE: usize = 20;
const IP_PROTO_ICMP: u8 = 1;
const IP_PROTO_TCP: u8 = 6;
const IP_PROTO_UDP: u8 = 17;

/// Public wrapper so host-side tests can exercise the checksum directly.
pub fn checksum_pub(bytes: &[u8]) -> u16 {
    checksum(bytes)
}

/// Internet header checksum over a byte slice. Byte-wise sum: no
/// unaligned 16-bit loads, no length parity hazards.
pub(crate) fn checksum(bytes: &[u8]) -> u16 {
    let mut sum: u32 = 0;
    let mut chunks = bytes.chunks_exact(2);
    for pair in &mut chunks {
        sum += u16::from_be_bytes([pair[0], pair[1]]) as u32;
    }
    if let [last] = chunks.remainder() {
        sum += (*last as u32) << 8;
    }
    while sum >> 16 != 0 {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    !(sum as u16)
}

/// Keep the C symbol for the checksum: the ICMP path and any external
/// callers (pe_validate-adjacent tests) keep their link target.
#[no_mangle]
pub unsafe extern "C" fn ipv4_checksum(data: *const core::ffi::c_void, len: u32) -> u16 {
    if data.is_null() || len == 0 {
        return 0;
    }
    let bytes = core::slice::from_raw_parts(data as *const u8, len as usize);
    checksum(bytes)
}

/// Send an IPv4 datagram to `dst_ip` for `protocol`.
#[no_mangle]
pub unsafe extern "C" fn ipv4_send(
    dst_ip: u32,
    protocol: u8,
    payload: *const core::ffi::c_void,
    payload_len: u32,
) {
    let payload_len = payload_len as usize;
    let total_len = IPV4_HEADER_SIZE + payload_len;
    if total_len > ETH_MTU {
        return; // oversize datagram: refuse (as the C stack did)
    }

    let mut packet = [0u8; ETH_MTU];
    let cfg = crate::net_cfg();
    // Header, 20 bytes: ver_ihl, tos, total_len, id, flags/frag, ttl,
    // protocol, checksum (filled after), src, dst.
    packet[0] = 0x45; // IPv4, IHL=5
    packet[1] = 0; // TOS
    packet[2..4].copy_from_slice(&(total_len as u16).to_be_bytes());
    packet[4..6].copy_from_slice(&next_ip_id().to_be_bytes());
    packet[6..8].copy_from_slice(&0u16.to_be_bytes()); // flags/frag
    packet[7] = 64; // TTL
    packet[8] = protocol;
    packet[9..11].copy_from_slice(&0u16.to_be_bytes()); // checksum: filled below
    packet[11..15].copy_from_slice(&cfg.ip.to_be_bytes());
    packet[15..19].copy_from_slice(&dst_ip.to_be_bytes());

    if payload_len > 0 && !payload.is_null() {
        let src = core::slice::from_raw_parts(payload as *const u8, payload_len);
        packet[IPV4_HEADER_SIZE..total_len].copy_from_slice(src);
    }

    let ck = checksum(&packet[..IPV4_HEADER_SIZE]);
    packet[10..12].copy_from_slice(&ck.to_be_bytes());

    // Route: broadcast goes out directly; other subnets go via gateway.
    if dst_ip == 0xFFFF_FFFF {
        crate::eth::eth_send(
            crate::BROADCAST_MAC.as_ptr(),
            0x0800,
            packet.as_ptr() as *const core::ffi::c_void,
            total_len as u32,
        );
        return;
    }

    let resolve_ip = {
        let cfg = crate::net_cfg();
        if cfg.configured != 0
            && cfg.gateway != 0
            && (dst_ip & cfg.subnet) != (cfg.ip & cfg.subnet)
        {
            cfg.gateway
        } else {
            dst_ip
        }
    };

    let mut mac = [0u8; 6];
    if crate::arp::arp_resolve(resolve_ip, mac.as_mut_ptr()) < 0 {
        crate::arp::arp_request(resolve_ip); // miss: ask, drop this one
        return;
    }
    crate::eth::eth_send(
        mac.as_ptr(),
        0x0800,
        packet.as_ptr() as *const core::ffi::c_void,
        total_len as u32,
    );
}

/// Handle an incoming IPv4 packet (payload of an Ethernet frame).
#[no_mangle]
pub unsafe extern "C" fn ipv4_handle(data: *const u8, len: u32) {
    let buf = slice_from(data, len);
    if buf.len() < IPV4_HEADER_SIZE {
        return;
    }
    let ver = buf[0] >> 4;
    if ver != 4 {
        return;
    }
    let hdr_len = (buf[0] & 0x0F) as usize * 4;
    let total_len = u16::from_be_bytes([buf[2], buf[3]]) as usize;

    // AUDIT FIX (C bug #1): validate the header length BEFORE deriving the
    // payload length. IHL < 5 makes hdr_len < 20; the C code subtracted
    // first and underflowed the payload size into a ~4 GiB read.
    if hdr_len < IPV4_HEADER_SIZE {
        return;
    }
    if total_len > buf.len() || total_len < hdr_len {
        return;
    }

    let payload = &buf[hdr_len..total_len]; // both bounds checked: safe split
    let src_ip = u32::from_be_bytes([buf[11], buf[12], buf[13], buf[14]]);
    let protocol = buf[9];

    match protocol {
        IP_PROTO_ICMP => crate::icmp::icmp_handle(src_ip, payload.as_ptr(), payload.len() as u32),
        IP_PROTO_UDP => crate::udp::udp_handle(src_ip, payload.as_ptr(), payload.len() as u32),
        IP_PROTO_TCP => {} // not implemented in this stack
        _ => {}
    }
}
