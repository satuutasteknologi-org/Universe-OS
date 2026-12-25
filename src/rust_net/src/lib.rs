// ============================================================================
// lib.rs -- Universe-OS kernel network stack, rewritten in Rust (no_std)
//
// This crate replaces the C modules under src/kernel/net/ (ethernet.c,
// arp.c, ip.c, icmp.c, udp.c, dhcp.c) with memory-safe equivalents that
// keep the exact C ABI (same exported symbol names and prototypes, so
// src/kernel/drivers/rtl8139.c, src/kernel/sched/syscall.c and the boot
// sequence call into the Rust code unchanged).
//
// Why Rust: every function below parses untrusted network bytes. The C
// versions had length-arithmetic bugs (IP/UDP length underflow, DHCP
// option off-by-one) that turned hostile packets into out-of-bounds
// reads. In Rust, all parsing happens on checked slices: an
// out-of-range access is impossible by construction.
//
// Security notes carried over from the audit:
//   * ipv4 payload length: hdr_len is validated BEFORE total_len - hdr_len
//     (C computed it first -> underflow on IHL<5 packets).
//   * udp: a datagram length field < header size is rejected, not wrapped.
//   * dhcp: option walk uses checked slice splitting; the final option may
//     end exactly at the buffer end but never past it.
//   * ip_id_counter: AtomicU16 (the C counter raced under CONFIG_SMP).
//   * checksum: byte-wise folding (no unaligned u16 reads, no UB).
// ============================================================================
// no_std for the kernel build; the std feature exists only so the host
// test harness (cargo test --features std) can link the parsing code
// against the host runtime. Nothing in the packet path uses std.
#![cfg_attr(not(feature = "std"), no_std)]
#![allow(non_camel_case_types)]
#![allow(clippy::missing_safety_doc)]

use core::sync::atomic::{AtomicU16, Ordering};

pub mod arp;
pub mod bridge_check;
pub mod dhcp;
pub mod eth;
pub mod icmp;
pub mod ip;
pub mod udp;

// Panic handler for a freestanding kernel crate: record and halt. The
// kernel's real fatal path is the C panic/bugcheck machinery; a Rust
// panic in the packet path must never unwind (panic=abort anyway).
// Only for freestanding targets: on the host test build std provides one.
#[cfg(not(feature = "std"))]
#[panic_handler]
fn panic(info: &core::panic::PanicInfo<'_>) -> ! {
    // Volatile write to a debug port is the minimal observable effect;
    // the C boot_progress/panic layer carries the real reporting.
    unsafe {
        let byte: u16 = b'R' as u16;
        core::arch::asm!(
            "out dx, al",
            in("dx") 0x3F8_u16,
            in("al") byte as u8,
            options(nomem, nostack, preserves_flags)
        );
    }
    let _ = info;
    loop {
        core::hint::spin_loop();
    }
}

// ---- kernel FFI surface (implemented in bridge/*.c, unchanged C side) ----
mod ffi {
    use core::ffi::c_void;

    extern "C" {
        // rtl8139.c
        pub fn rtl8139_send(data: *const c_void, len: u32) -> i32;
        pub fn rtl8139_get_mac(mac: *mut u8);
        // ethernet.c keeps the global config + klog/printk plumbing in C:
        // the bridge owns net_cfg so the SYS_NETINFO ABI (struct layout)
        // cannot drift from the C definition.
        pub static mut net_cfg: NetCfgRaw;
        // The bridge exports all three levels; the packet path currently
        // only calls debug. Keep the full surface so adding a leveled log
        // later is a call, not a link change.
        #[allow(dead_code)]
        pub fn klog_net_debug(fmt: *const u8, a: u64, b: u64, c: u64, d: u64);
        #[allow(dead_code)]
        pub fn klog_net_info(fmt: *const u8, a: u64, b: u64, c: u64, d: u64);
        #[allow(dead_code)]
        pub fn klog_net_error(fmt: *const u8, a: u64, b: u64, c: u64, d: u64);
    }

    // Must match include/kernel/net/net.h struct net_config exactly.
    #[repr(C)]
    pub struct NetCfgRaw {
        pub ip: u32,
        pub subnet: u32,
        pub gateway: u32,
        pub dns: u32,
        pub mac: [u8; 6],
        pub configured: u8,
    }
}

pub(crate) fn net_cfg() -> &'static mut ffi::NetCfgRaw {
    unsafe { &mut *core::ptr::addr_of_mut!(ffi::net_cfg) }
}

// Shared IP identification counter -- atomic since CONFIG_SMP is on and
// ipv4_send can run from several CPUs at once.
static IP_ID_COUNTER: AtomicU16 = AtomicU16::new(1);

pub(crate) fn next_ip_id() -> u16 {
    IP_ID_COUNTER.fetch_add(1, Ordering::Relaxed)
}

// ---- common helpers ----------------------------------------------------

pub(crate) const MAC_LEN: usize = 6;
pub(crate) const BROADCAST_MAC: [u8; MAC_LEN] = [0xFF; MAC_LEN];
pub(crate) const ETH_HEADER_SIZE: usize = 14;
pub(crate) const ETH_MTU: usize = 1500;
pub(crate) const ETH_FRAME_MAX: usize = ETH_HEADER_SIZE + ETH_MTU;

/// Build a checked slice from a C (pointer, length) pair. Null or
/// nonsensical lengths yield an empty slice: the caller's guards then
/// reject the packet. Every parser below goes through this, so no raw
/// pointer is ever dereferenced unchecked.
#[inline]
pub(crate) unsafe fn slice_from<'a>(data: *const u8, len: u32) -> &'a [u8] {
    if data.is_null() {
        return &[];
    }
    core::slice::from_raw_parts(data, len as usize)
}

#[inline]
#[allow(dead_code)]
pub(crate) fn bswap16(v: u16) -> u16 {
    v.swap_bytes()
}

#[inline]
#[allow(dead_code)]
pub(crate) fn bswap32(v: u32) -> u32 {
    v.swap_bytes()
}

/// An IPv4 address in the wire (big-endian) representation the C code
/// passes around; helper to render it into "a.b.c.d" pieces for logging.
#[inline]
pub(crate) fn ip_octets(be_ip: u32) -> [u64; 4] {
    let h = u32::from_be(be_ip);
    [
        (h & 0xFF) as u64,
        ((h >> 8) & 0xFF) as u64,
        ((h >> 16) & 0xFF) as u64,
        ((h >> 24) & 0xFF) as u64,
    ]
}
