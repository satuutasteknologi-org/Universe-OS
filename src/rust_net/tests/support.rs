// tests/support.rs -- host-side stubs for the kernel symbols the crate
// links against (klog routing, the NIC driver entry points, net_cfg).
// Compiled into the test binary only; the kernel provides the real ones.
use std::sync::atomic::{AtomicU32, Ordering};

extern "C" {
    fn dhcp_set_xid(xid: u32);
}

#[repr(C)]
pub struct NetCfgRaw {
    pub ip: u32,
    pub subnet: u32,
    pub gateway: u32,
    pub dns: u32,
    pub mac: [u8; 6],
    pub configured: u8,
}

// Zero-initialized like the kernel's .bss would leave it.
pub static mut NET_CFG_HOST: NetCfgRaw = NetCfgRaw {
    ip: 0,
    subnet: 0,
    gateway: 0,
    dns: 0,
    mac: [0; 6],
    configured: 0,
};

static SEND_CALLS: AtomicU32 = AtomicU32::new(0);

#[no_mangle]
pub extern "C" fn rtl8139_send(_data: *const u8, _len: u32) -> i32 {
    SEND_CALLS.fetch_add(1, Ordering::Relaxed);
    0
}

#[no_mangle]
pub extern "C" fn rtl8139_get_mac(mac: *mut u8) {
    unsafe {
        let m = std::slice::from_raw_parts_mut(mac, 6);
        m.copy_from_slice(&[0x11, 0x22, 0x33, 0x44, 0x55, 0x66]);
    }
}

#[no_mangle]
pub extern "C" fn klog_net_debug(_fmt: *const u8, _a: u64, _b: u64, _c: u64, _d: u64) {}

#[no_mangle]
pub extern "C" fn klog_net_info(_fmt: *const u8, _a: u64, _b: u64, _c: u64, _d: u64) {}

#[no_mangle]
pub extern "C" fn klog_net_error(_fmt: *const u8, _a: u64, _b: u64, _c: u64, _d: u64) {}

// net_cfg symbol: the crate's ffi declares it extern; here it lives.
#[no_mangle]
pub static mut net_cfg: NetCfgRaw = NET_CFG_CFG;

const NET_CFG_CFG: NetCfgRaw = NetCfgRaw {
    ip: 0x0A0A0A0A,
    subnet: 0xFFFFFF00,
    gateway: 0x0A0A0A01,
    dns: 0x0A0A0A02,
    mac: [0x11, 0x22, 0x33, 0x44, 0x55, 0x66],
    configured: 1,
};

#[no_mangle]
pub extern "C" fn test_host_send_calls() -> u32 {
    SEND_CALLS.load(Ordering::Relaxed)
}

#[no_mangle]
pub extern "C" fn test_host_reset() {
    SEND_CALLS.store(0, Ordering::Relaxed);
    unsafe { dhcp_set_xid(0) };
}
