// bridge_check.rs -- compile-time ABI guard: the Rust NetCfgRaw mirror
// must match the C struct net_config byte for byte. The C side exports
// net_cfg; Rust links it as an extern static with its own repr(C) type.
// This module exists so a mismatch fails the BUILD here, not a silent
// field shift in a shipped kernel.
use core::ffi::c_void;

extern "C" {
    static net_cfg: [u8; 0]; // symbol exists; layout checked below
}

// The C header (include/kernel/net/net.h) defines:
//   struct net_config { u32 ip, subnet, gateway, dns; u8 mac[6]; u8 configured; }
// 4*4 + 6 + 1 = 23 bytes. net_config itself carries no packed attribute,
// so the C compiler pads the trailing u8 to the struct's 4-byte alignment
// and sizeof is 24. The FFI mirror asserts to that real size.
#[repr(C)]
struct NetCfgMirror {
    ip: u32,
    subnet: u32,
    gateway: u32,
    dns: u32,
    mac: [u8; 6],
    configured: u8,
}

const _: () = {
    assert!(core::mem::size_of::<NetCfgMirror>() == 24);
    // The FFI mirror in lib.rs must equal this one.
    assert!(core::mem::size_of::<crate::ffi::NetCfgRaw>() == 24);
};

/// Zero the config through the checked mirror type (used by rust_net_init).
#[allow(unused)]
pub(crate) unsafe fn zero_cfg() {
    let p = core::ptr::addr_of!(net_cfg) as *mut NetCfgMirror;
    core::ptr::write_volatile(p, NetCfgMirror {
        ip: 0,
        subnet: 0,
        gateway: 0,
        dns: 0,
        mac: [0; 6],
        configured: 0,
    });
}

/// Symbol existence anchor: referenced so the link requires the C net_cfg.
#[allow(unused)]
pub(crate) fn require_net_cfg_link() {
    let _ = unsafe { core::ptr::addr_of!(net_cfg) as *const c_void as usize };
}
