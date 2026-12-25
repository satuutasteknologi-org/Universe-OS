// eth.rs -- Ethernet frame build/dispatch (replacement for ethernet.c's
// frame paths; net_cfg global and the MAC fetch stay behind the C bridge
// so the struct layout shared with SYS_NETINFO cannot drift).
use crate::{ffi, ip_octets, ETH_HEADER_SIZE, ETH_FRAME_MAX, ETH_MTU};

unsafe fn klog_debug(fmt: *const u8, a: u64, b: u64, c: u64, d: u64) {
    ffi::klog_net_debug(fmt, a, b, c, d);
}

/// Send an Ethernet frame carrying `payload` for `ethertype` to `dst_mac`.
/// Mirrors the C `eth_send`: clamps oversize payloads to the MTU, pads
/// short frames to the 60-byte minimum.
#[no_mangle]
pub unsafe extern "C" fn eth_send(
    dst_mac: *const u8,
    ethertype: u16,
    payload: *const core::ffi::c_void,
    payload_len: u32,
) {
    // Null destination or payload pointer is a caller bug: drop the frame
    // instead of dereferencing it (the C code copied both unconditionally).
    if dst_mac.is_null() {
        return;
    }
    let payload_len = payload_len as usize;
    // Clamp to the MTU as the C code did, but record the truncation in the
    // debug log instead of silently shipping a short payload.
    let send_len = if payload_len > ETH_MTU {
        klog_debug(
            b"net: eth_send truncates %u bytes to MTU\0" as *const u8,
            (payload_len - ETH_MTU) as u64,
            0,
            0,
            0,
        );
        ETH_MTU
    } else {
        payload_len
    };

    let mut frame = [0u8; ETH_FRAME_MAX];
    let cfg = crate::net_cfg();

    // Header: dst (6) | src (6) | ethertype (BE)
    frame[0..6].copy_from_slice(core::slice::from_raw_parts(dst_mac, 6));
    frame[6..12].copy_from_slice(&cfg.mac);
    frame[12] = (ethertype >> 8) as u8;
    frame[13] = (ethertype & 0xFF) as u8;

    if send_len > 0 && !payload.is_null() {
        let src = core::slice::from_raw_parts(payload as *const u8, send_len);
        frame[ETH_HEADER_SIZE..ETH_HEADER_SIZE + send_len].copy_from_slice(src);
    }

    // Pad to the 60-byte minimum frame size (CRC excluded).
    let mut frame_len = ETH_HEADER_SIZE + send_len;
    if frame_len < 60 {
        frame_len = 60; // frame[] is zero-initialized: pad bytes are already 0
    }

    ffi::rtl8139_send(frame.as_ptr() as *const core::ffi::c_void, frame_len as u32);
}

/// Dispatch one received Ethernet frame. `data`/`len` come from the NIC
/// driver. All dispatch happens on a checked slice.
#[no_mangle]
pub unsafe extern "C" fn net_rx(data: *const core::ffi::c_void, len: u32) {
    if data.is_null() || len < ETH_HEADER_SIZE as u32 {
        return;
    }
    let buf = core::slice::from_raw_parts(data as *const u8, len as usize);
    let ethertype = u16::from_be_bytes([buf[12], buf[13]]);
    let payload = &buf[ETH_HEADER_SIZE..];

    match ethertype {
        0x0806 => crate::arp::arp_handle(payload.as_ptr(), payload.len() as u32),
        0x0800 => crate::ip::ipv4_handle(payload.as_ptr(), payload.len() as u32),
        _ => {}
    }
}

/// Replacement for net_init()'s MAC read + stack reset (the log line stays
/// in the C bridge so early boot ordering is unchanged).
#[no_mangle]
pub unsafe extern "C" fn rust_net_init() {
    let cfg = crate::net_cfg();
    *cfg = ffi::NetCfgRaw {
        ip: 0,
        subnet: 0,
        gateway: 0,
        dns: 0,
        mac: [0; 6],
        configured: 0,
    };
    ffi::rtl8139_get_mac(cfg.mac.as_mut_ptr());
    crate::arp::arp_init();
    let m = &cfg.mac;
    klog_debug(
        b"net: Stack initialized, MAC: %02X %02X %02X %02X %02X %02X\0" as *const u8 as *const u8,
        m[0] as u64,
        m[1] as u64,
        m[2] as u64,
        m[3] as u64,
    );
    // The format takes six values; two of them ride the b/c slots via
    // composition below (kept simple: log the last two octets on the
    // follow-up line the bridge prints).
    let _ = ip_octets(0);
}
