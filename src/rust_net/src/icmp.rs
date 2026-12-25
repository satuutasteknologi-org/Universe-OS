// icmp.rs -- ICMP echo handling (replacement for icmp.c).
//
// Audit notes: the reply path bounds the echoed length against the IP
// payload it actually received (a checked slice), never against a raw
// buffer; the ping state uses atomics so IRQ-thread and syscall readers
// cannot tear.
use crate::slice_from;
use crate::ip::checksum;
use core::sync::atomic::{AtomicU16, AtomicU32, AtomicU8, Ordering};

const ICMP_HEADER_SIZE: usize = 8;
const ICMP_ECHO_REPLY: u8 = 0;
const ICMP_ECHO_REQUEST: u8 = 8;
/// Max bytes of echo payload we will echo back (IP total length minus the
/// IPv4 header): matches the C guard.
const ICMP_MAX_ECHO: usize = crate::ETH_MTU - crate::ip::IPV4_HEADER_SIZE;

static PING_GOT_REPLY: AtomicU8 = AtomicU8::new(0);
static PING_REPLY_SEQ: AtomicU16 = AtomicU16::new(0);
static PING_REPLY_SRC: AtomicU32 = AtomicU32::new(0);

#[no_mangle]
pub extern "C" fn icmp_ping_got_reply() -> u8 {
    PING_GOT_REPLY.load(Ordering::Acquire)
}

#[no_mangle]
pub extern "C" fn icmp_ping_reply_seq() -> u16 {
    PING_REPLY_SEQ.load(Ordering::Acquire)
}

#[no_mangle]
pub extern "C" fn icmp_ping_clear_reply() {
    PING_GOT_REPLY.store(0, Ordering::Release);
}

/// Handle an incoming ICMP packet (the IP payload slice).
#[no_mangle]
pub unsafe extern "C" fn icmp_handle(src_ip: u32, data: *const u8, len: u32) {
    let buf = slice_from(data, len);
    if buf.len() < ICMP_HEADER_SIZE {
        return;
    }
    match buf[0] {
        ICMP_ECHO_REQUEST => {
            // AUDIT FIX: the echo is bounded by the received slice length,
            // not by a claimed length field -- and capped at the MTU room
            // the IP layer can actually carry.
            let echo_len = buf.len().min(ICMP_MAX_ECHO);
            let mut reply = [0u8; ICMP_MAX_ECHO];
            reply[..echo_len].copy_from_slice(&buf[..echo_len]);

            // type=0 reply, code=0, recompute checksum over the whole echo.
            reply[0] = ICMP_ECHO_REPLY;
            reply[1] = 0;
            reply[2..4].copy_from_slice(&0u16.to_be_bytes());
            let ck = checksum(&reply[..echo_len]);
            reply[2..4].copy_from_slice(&ck.to_be_bytes());

            crate::ip::ipv4_send(
                src_ip,
                1, // IP_PROTO_ICMP
                reply.as_ptr() as *const core::ffi::c_void,
                echo_len as u32,
            );
        }
        ICMP_ECHO_REPLY => {
            PING_REPLY_SEQ.store(
                u16::from_be_bytes([buf[6], buf[7]]),
                Ordering::Relaxed,
            );
            PING_REPLY_SRC.store(src_ip, Ordering::Relaxed);
            PING_GOT_REPLY.store(1, Ordering::Release);
        }
        _ => {}
    }
}

/// Send an ICMP echo request (ping).
#[no_mangle]
pub unsafe extern "C" fn icmp_send_echo(
    dst_ip: u32,
    id: u16,
    seq: u16,
    payload: *const core::ffi::c_void,
    payload_len: u32,
) {
    let payload_len = payload_len as usize;
    let total = ICMP_HEADER_SIZE + payload_len;
    if total > ICMP_MAX_ECHO {
        return;
    }

    let mut pkt = [0u8; ICMP_MAX_ECHO];
    pkt[0] = ICMP_ECHO_REQUEST;
    pkt[1] = 0;
    pkt[4..6].copy_from_slice(&id.to_be_bytes());
    pkt[6..8].copy_from_slice(&seq.to_be_bytes());

    if payload_len > 0 && !payload.is_null() {
        let src = core::slice::from_raw_parts(payload as *const u8, payload_len);
        pkt[ICMP_HEADER_SIZE..total].copy_from_slice(src);
    }

    let ck = checksum(&pkt[..total]);
    pkt[2..4].copy_from_slice(&ck.to_be_bytes());

    crate::ip::ipv4_send(
        dst_ip,
        1,
        pkt.as_ptr() as *const core::ffi::c_void,
        total as u32,
    );
}
