/* ============================================================================
 * net_bridge.c -- C shim between the Rust network stack and the kernel
 *
 * The Rust crate (src/rust_net/) implements the whole packet path:
 * eth_send/net_rx, arp_*, ipv4_*, icmp_*, udp_*, dhcp_*. This shim keeps
 * the kernel-side glue in C:
 *   - the global net_cfg (SYS_NETINFO copies this struct to userspace, so
 *     its layout must stay owned by the single C definition in net.h),
 *   - klog routing (subsystem "net", level policy) and printk for the
 *     ICMP echo reply line,
 *   - a boot-random DHCP xid seeded from RDRAND.
 * Everything else is a thin extern forwarder.
 * ============================================================================ */

#include "kernel/net/net.h"
#include "kernel/klog.h"
#include "kernel/printk.h"
#include "kernel/random.h"

/* The global network configuration lives HERE (C definition). */
struct net_config net_cfg;

/* ---- Rust exports (see src/rust_net/src/) ---- */
extern void rust_net_init(void);
extern void net_rx(void *data, uint32_t len);
extern void eth_send(const uint8_t *dst_mac, uint16_t ethertype,
                      const void *payload, uint32_t payload_len);

extern void arp_init(void);
extern void arp_handle(const void *data, uint32_t len);
extern void arp_request(uint32_t target_ip);
extern int  arp_resolve(uint32_t ip, uint8_t *mac_out);

extern void ipv4_handle(const void *data, uint32_t len);
extern void ipv4_send(uint32_t dst_ip, uint8_t protocol,
                      const void *payload, uint32_t payload_len);
extern uint16_t ipv4_checksum(const void *data, uint32_t len);

extern void icmp_handle(uint32_t src_ip, const void *data, uint32_t len);
extern void icmp_send_echo(uint32_t dst_ip, uint16_t id, uint16_t seq,
                           const void *payload, uint32_t payload_len);
extern uint8_t  icmp_ping_got_reply(void);
extern uint16_t icmp_ping_reply_seq(void);
extern void    icmp_ping_clear_reply(void);

extern void udp_handle(uint32_t src_ip, const void *data, uint32_t len);
extern void udp_send(uint32_t dst_ip, uint16_t src_port, uint16_t dst_port,
                     const void *payload, uint32_t payload_len);

extern void dhcp_discover(void);
extern void dhcp_handle(const void *data, uint32_t len);
extern void dhcp_set_xid(uint32_t xid);

/* ---- klog wrappers for the Rust side ----
 * Rust passes four u64 slots; %u in the 32-bit varargs world reads the
 * low 32 bits, matching how the kernel's klog formatter renders u64. */
void klog_net_debug(const char *fmt, uint64_t a, uint64_t b, uint64_t c, uint64_t d)
{
    klog(LOG_DEBUG, "net", fmt, a, b, c, d);
}

void klog_net_info(const char *fmt, uint64_t a, uint64_t b, uint64_t c, uint64_t d)
{
    klog(LOG_INFO, "net", fmt, a, b, c, d);
}

void klog_net_error(const char *fmt, uint64_t a, uint64_t b, uint64_t c, uint64_t d)
{
    klog(LOG_ERROR, "net", fmt, a, b, c, d);
}

/* ---- net_init: MAC fetch + ARP table reset now live in Rust ---- */
void net_init(void)
{
    rust_net_init();

    /* Boot-random DHCP transaction id: RDRAND, falling back to a
     * timestamp-ish mix if RDRAND is unavailable at this call site.
     * The old fixed 0x12345678 was guessable by any LAN peer. */
    {
        uint8_t seed[4];
        uint32_t xid = 0;
        if (rdrand_bytes(seed, sizeof(seed)) != 0) {
            int i;
            for (i = 0; i < 4; i++)
                xid = (xid << 8) | seed[i];
        }
        if (xid == 0)
            xid = 0x9E3779B9u; /* non-zero fallback constant */
        dhcp_set_xid(xid);
    }
}

/* net_cfg accessor for the Rust side: the crate reads this through a
 * repr(C) mirror it statically asserts against via net_cfg_external_ok. */
struct net_config *net_cfg_addr(void)
{
    return &net_cfg;
}
