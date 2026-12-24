// arp.rs -- Address Resolution Protocol table + request/reply handling
// (replacement for arp.c). The table is fixed-size; all packet parsing
// happens on checked slices.
use crate::slice_from;
use crate::{BROADCAST_MAC, MAC_LEN};

const ARP_TABLE_SIZE: usize = 32;

#[derive(Clone, Copy)]
struct ArpEntry {
    ip: u32,
    mac: [u8; MAC_LEN],
    valid: bool,
}

pub struct ArpTable {
    entries: [ArpEntry; ARP_TABLE_SIZE],
    next_slot: usize,
}

// Access the single global table. The C stack's serialization (the
// rtl8139 IRQ/workqueue contexts) carries over unchanged; here we only
// avoid the aliasing footgun of holding a &mut across the lazy init.
static mut ARP_TABLE: Option<ArpTable> = None;

const ARP_PACKET_LEN: usize = 28; // hw/proto/len/len/op + MAC+IP + MAC+IP

#[no_mangle]
pub unsafe extern "C" fn arp_init() {
    ARP_TABLE = Some(ArpTable {
        entries: [ArpEntry { ip: 0, mac: [0; 6], valid: false }; ARP_TABLE_SIZE],
        next_slot: 0,
    });
}

unsafe fn with_table<R>(f: impl FnOnce(&mut ArpTable) -> R) -> R {
    // SAFETY: no aliasing reference is held across the call (single-threaded
    // under the C-side serialization; the static is only touched here). All
    // access goes through raw pointers, so no shared/mutable reference to
    // the static is ever materialized.
    let slot = core::ptr::addr_of_mut!(ARP_TABLE).cast::<Option<ArpTable>>();
    if (*slot).is_none() {
        arp_init(); // defensive: never runs before rust_net_init anyway
    }
    let t = (*slot).as_mut().unwrap();
    f(t)
}

fn table_insert(t: &mut ArpTable, ip: u32, mac: &[u8; MAC_LEN]) {
    for e in t.entries.iter_mut() {
        if e.valid && e.ip == ip {
            e.mac = *mac;
            return;
        }
    }
    let slot = &mut t.entries[t.next_slot];
    slot.ip = ip;
    slot.mac = *mac;
    slot.valid = true;
    t.next_slot = (t.next_slot + 1) % ARP_TABLE_SIZE;
}

/// Resolve an IP to a MAC address. Returns 0 on success, -1 on miss.
#[no_mangle]
pub unsafe extern "C" fn arp_resolve(ip: u32, mac_out: *mut u8) -> i32 {
    if mac_out.is_null() {
        return -1;
    }
    let out = core::slice::from_raw_parts_mut(mac_out, MAC_LEN);
    if ip == 0xFFFF_FFFF {
        out.copy_from_slice(&BROADCAST_MAC);
        return 0;
    }
    with_table(|t| {
        for e in t.entries.iter() {
            if e.valid && e.ip == ip {
                out.copy_from_slice(&e.mac);
                return 0;
            }
        }
        -1
    })
}

/// Send an ARP request for a target IP.
#[no_mangle]
pub unsafe extern "C" fn arp_request(target_ip: u32) {
    let mut pkt = [0u8; ARP_PACKET_LEN];
    let cfg = crate::net_cfg();

    // Ethernet (1) + IPv4 (0x0800), wire order (big-endian).
    pkt[0..2].copy_from_slice(&1u16.to_be_bytes());
    pkt[2..4].copy_from_slice(&0x0800u16.to_be_bytes());
    pkt[4] = MAC_LEN as u8;
    pkt[5] = 4;
    pkt[6..8].copy_from_slice(&1u16.to_be_bytes()); // REQUEST
    pkt[8..14].copy_from_slice(&cfg.mac);
    pkt[14..18].copy_from_slice(&cfg.ip.to_be_bytes());
    pkt[18..24].copy_from_slice(&[0u8; 6]);
    pkt[24..28].copy_from_slice(&target_ip.to_be_bytes());

    crate::eth::eth_send(
        BROADCAST_MAC.as_ptr(),
        0x0806,
        pkt.as_ptr() as *const core::ffi::c_void,
        ARP_PACKET_LEN as u32,
    );
}

/// Handle an incoming ARP packet (payload of an Ethernet frame).
#[no_mangle]
pub unsafe extern "C" fn arp_handle(data: *const u8, len: u32) {
    let buf = slice_from(data, len);
    if buf.len() < ARP_PACKET_LEN {
        return;
    }

    let hw_type = u16::from_be_bytes([buf[0], buf[1]]);
    let proto_type = u16::from_be_bytes([buf[2], buf[3]]);
    if hw_type != 1 || proto_type != 0x0800 {
        return;
    }
    let hw_len = buf[4];
    let proto_len = buf[5];
    if hw_len != 6 || proto_len != 4 {
        // The C parser ignored these and read fixed offsets anyway; a
        // mismatched length field means the fixed offsets are lies, so
        // drop the packet instead of trusting them.
        return;
    }
    let opcode = u16::from_be_bytes([buf[6], buf[7]]);
    let sender_mac = [buf[8], buf[9], buf[10], buf[11], buf[12], buf[13]];
    let sender_ip = u32::from_be_bytes([buf[14], buf[15], buf[16], buf[17]]);
    let target_ip = u32::from_be_bytes([buf[24], buf[25], buf[26], buf[27]]);

    // Learn sender MAC -> IP mapping.
    with_table(|t| table_insert(t, sender_ip, &sender_mac));

    if opcode == 1 {
        // Request for our MAC: reply only if it is for us.
        let cfg = crate::net_cfg();
        if target_ip == cfg.ip && cfg.configured != 0 {
            let mut reply = [0u8; ARP_PACKET_LEN];
            reply[0..2].copy_from_slice(&hw_type.to_be_bytes());
            reply[2..4].copy_from_slice(&proto_type.to_be_bytes());
            reply[4] = 6;
            reply[5] = 4;
            reply[6..8].copy_from_slice(&2u16.to_be_bytes()); // REPLY
            reply[8..14].copy_from_slice(&cfg.mac);
            reply[14..18].copy_from_slice(&cfg.ip.to_be_bytes());
            reply[18..24].copy_from_slice(&sender_mac);
            reply[24..28].copy_from_slice(&sender_ip.to_be_bytes());

            crate::eth::eth_send(
                sender_mac.as_ptr(),
                0x0806,
                reply.as_ptr() as *const core::ffi::c_void,
                ARP_PACKET_LEN as u32,
            );
        }
    }
    // Replies were already learned above; the C side only logged them.
}
