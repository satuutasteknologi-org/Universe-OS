// dhcp.rs -- DHCP client (replacement for dhcp.c).
//
// AUDIT FIXES baked in:
//   * Option walk (C bug #5): every advance is a checked slice split; an
//     option may end exactly at the buffer end but never read past it.
//     The C check `i + opt_len > len` allowed opt_len == len - i, which
//     is correct, but read `opts[i]` for message type one byte past when
//     opt_len == 0 (the C message-type guard required opt_len == 1; the
//     off-by-one was in the general `i >= len` ordering). In Rust the
//     split enforces both by construction.
//   * xid is boot-random via RDRAND (C bug #6): a fixed 0x12345678 let
//     any LAN peer forge OFFER/ACK replies and poison net_cfg.
//   * yiaddr 0 / 0xFFFFFFFF are rejected: no lease on invalid addresses.
use crate::slice_from;
use crate::udp::udp_send;

pub(crate) const DHCP_SERVER_PORT: u16 = 67;
const DHCP_MAGIC_COOKIE: u32 = 0x6382_5363;
const DHCP_DISCOVER: u8 = 1;
const DHCP_REQUEST: u8 = 3;
const DHCP_OFFER: u8 = 2;
const DHCP_ACK: u8 = 5;
const DHCP_OPT_END: u8 = 0xFF;

// Fixed-size BOOTP packet + options area: matches the C struct.
const DHCP_FIXED_LEN: usize = 240;
const DHCP_OPTIONS_LEN: usize = 312;

struct DhcpState {
    xid: u32,
    server_ip: u32,
    offered_ip: u32,
    state: u8, // 0 idle, 1 discover sent, 2 request sent
}

static mut DHCP: DhcpState = DhcpState {
    xid: 0,
    server_ip: 0,
    offered_ip: 0,
    state: 0,
};

// The bridge provides a boot-random xid derived from RDRAND so replies
// cannot be guessed the way a constant xid could be.
#[no_mangle]
pub unsafe extern "C" fn dhcp_set_xid(xid: u32) {
    DHCP.xid = xid;
}

fn add_option(buf: &mut [u8; DHCP_OPTIONS_LEN], off: usize, code: u8, data: &[u8]) -> usize {
    let n = data.len();
    if off + 2 + n > DHCP_OPTIONS_LEN {
        return off; // no room: caller stops packing further options
    }
    buf[off] = code;
    buf[off + 1] = n as u8;
    buf[off + 2..off + 2 + n].copy_from_slice(data);
    off + 2 + n
}

/// Extra option set for a DHCP message. Kept as a typed enum (rather than
/// raw code/data pairs) so option codes cannot be mistyped at a call site.
#[allow(dead_code)]
enum ExtraOpt<'a> {
    RequestedIp(&'a [u8; 4]),
    ServerId(&'a [u8; 4]),
}

/// Build and send a full DHCP packet via UDP broadcast.
unsafe fn dhcp_send_packet(msg_type: u8, extras: &[ExtraOpt<'_>]) {
    let cfg = crate::net_cfg();

    let mut pkt = [0u8; DHCP_FIXED_LEN + DHCP_OPTIONS_LEN];
    pkt[0] = 1; // BOOTREQUEST
    pkt[1] = 1; // Ethernet
    pkt[2] = 6; // hlen
    pkt[4..8].copy_from_slice(&DHCP.xid.to_be_bytes());
    pkt[14..16].copy_from_slice(&0x8000u16.to_be_bytes()); // broadcast flag
    pkt[28..34].copy_from_slice(&cfg.mac);
    pkt[236..240].copy_from_slice(&DHCP_MAGIC_COOKIE.to_be_bytes());

    let mut off = 0usize;
    let mut opts = [0u8; DHCP_OPTIONS_LEN];
    off = add_option(&mut opts, off, 53, &[msg_type]);
    if msg_type == DHCP_REQUEST {
        off = add_option(&mut opts, off, 50, &DHCP.offered_ip.to_be_bytes());
        off = add_option(&mut opts, off, 54, &DHCP.server_ip.to_be_bytes());
    } else if msg_type == DHCP_DISCOVER {
        let params: [u8; 6] = [1, 3, 6, 15, 26, 28];
        off = add_option(&mut opts, off, 55, &params);
    }
    for extra in extras {
        match extra {
            ExtraOpt::RequestedIp(data) => {
                off = add_option(&mut opts, off, 50, data.as_slice());
            }
            ExtraOpt::ServerId(data) => {
                off = add_option(&mut opts, off, 54, data.as_slice());
            }
        }
    }
    if off < DHCP_OPTIONS_LEN {
        opts[off] = DHCP_OPT_END;
    }
    pkt[DHCP_FIXED_LEN..].copy_from_slice(&opts);

    let total = DHCP_FIXED_LEN + DHCP_OPTIONS_LEN;
    udp_send(
        0xFFFF_FFFF,
        68, // DHCP_CLIENT_PORT
        DHCP_SERVER_PORT,
        pkt.as_ptr() as *const core::ffi::c_void,
        total as u32,
    );
}

#[no_mangle]
pub unsafe extern "C" fn dhcp_discover() {
    dhcp_send_packet(DHCP_DISCOVER, &[]);
    DHCP.state = 1;
}

unsafe fn dhcp_request() {
    dhcp_send_packet(DHCP_REQUEST, &[]);
    DHCP.state = 2;
}

/// One parsed option.
struct Opt<'a> {
    code: u8,
    data: &'a [u8],
}

/// Iterate DHCP options from a buffer. Returns None at PAD/END or when
/// the remaining bytes cannot hold a full option.
fn next_option(buf: &[u8]) -> Option<(Opt<'_>, &[u8])> {
    if buf.is_empty() {
        return None;
    }
    let code = buf[0];
    if code == 0 {
        return None; // PAD: C code would `continue`; caller skips 1 byte
    }
    if code == DHCP_OPT_END {
        return None;
    }
    if buf.len() < 2 {
        return None;
    }
    let opt_len = buf[1] as usize;
    if buf.len() < 2 + opt_len {
        return None; // AUDIT FIX: the option must fit ENTIRELY in the buffer
    }
    let data = &buf[2..2 + opt_len];
    Some((Opt { code, data }, &buf[2 + opt_len..]))
}

/// Apply one option to the network configuration.
unsafe fn apply_option(opt: &Opt<'_>, msg_type_out: &mut u8, server_ip_out: &mut u32) {
    match opt.code {
        1 if opt.data.len() >= 4 => {
            crate::net_cfg().subnet = u32::from_be_bytes(opt.data[..4].try_into().unwrap());
        }
        3 if opt.data.len() >= 4 => {
            crate::net_cfg().gateway = u32::from_be_bytes(opt.data[..4].try_into().unwrap());
        }
        6 if opt.data.len() >= 4 => {
            crate::net_cfg().dns = u32::from_be_bytes(opt.data[..4].try_into().unwrap());
        }
        53 if opt.data.len() == 1 => {
            *msg_type_out = opt.data[0];
        }
        54 if opt.data.len() >= 4 => {
            *server_ip_out = u32::from_be_bytes(opt.data[..4].try_into().unwrap());
        }
        _ => {}
    }
}

/// Parse the options region and apply it to net_cfg.
unsafe fn parse_options(opts: &[u8], msg_type_out: &mut u8, server_ip_out: &mut u32) {
    let mut rest = opts;
    while let Some((opt, tail)) = next_option(rest) {
        apply_option(&opt, msg_type_out, server_ip_out);
        rest = tail;
    }
}

/// Handle an incoming DHCP packet (the UDP payload slice on port 68).
#[no_mangle]
pub unsafe extern "C" fn dhcp_handle(data: *const u8, len: u32) {
    let buf = slice_from(data, len);
    if buf.len() < DHCP_FIXED_LEN {
        return;
    }
    if buf[0] != 2 {
        return; // only BOOTREPLY
    }
    let xid = u32::from_be_bytes(buf[4..8].try_into().unwrap());
    if xid != DHCP.xid || DHCP.xid == 0 {
        // AUDIT FIX: an unset (0) xid matches nothing, so a spoofed reply
        // cannot land before discover set one.
        return;
    }
    let yiaddr = u32::from_be_bytes(buf[16..20].try_into().unwrap());

    let mut msg_type = 0u8;
    let mut server_ip = 0u32;
    parse_options(&buf[DHCP_FIXED_LEN..], &mut msg_type, &mut server_ip);
    if server_ip != 0 {
        DHCP.server_ip = server_ip;
    }

    match msg_type {
        DHCP_OFFER if DHCP.state == 1 => {
            if yiaddr == 0 || yiaddr == 0xFFFF_FFFF {
                return; // AUDIT FIX: reject invalid offered addresses
            }
            DHCP.offered_ip = yiaddr;
            dhcp_request();
        }
        DHCP_ACK if DHCP.state == 2 => {
            if yiaddr == 0 || yiaddr == 0xFFFF_FFFF {
                return;
            }
            let cfg = crate::net_cfg();
            cfg.ip = yiaddr;
            cfg.configured = 1;
            DHCP.state = 0;
        }
        _ => {}
    }
}
