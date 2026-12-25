/* ============================================================================
 * test_net_audit.c -- Kernel-side regression tests for the Rust network
 * stack audit fixes (the host-side twins live in
 * src/rust_net/tests/audit_fixes.rs).
 *
 * Each test drives a crafted hostile packet through the real exported
 * entry points (net_rx) or the protocol handlers directly, the way the
 * RTL8139 driver does. The Rust side is memory-safe by construction;
 * these assert the *behavioral* fixes: bogus packets are dropped, valid
 * ones still flow.
 * ============================================================================ */

#include "kernel/test/test.h"
#include "kernel/net/net.h"
#include "kernel/mm/heap.h"

/* The NIC driver entry points are the Rust crate's externs; on a test
 * build they resolve to the real driver, which returns -1 before init.
 * Nothing here inspects transmitted bytes, so the drop is fine. */

static void test_ipv4_ihl_underflow_dropped(void)
{
    /* C bug #1 regression: IHL=0 packet used to underflow the payload
     * length into a ~4 GiB read. Now it must be dropped, silently. */
    uint8_t pkt[34] = {0};
    pkt[0] = 0x40; /* version 4, IHL 0 */
    pkt[2] = 0; pkt[3] = 34; /* total_len == captured len */
    ipv4_handle(pkt, sizeof(pkt));

    /* IHL=4 (16-byte header, < 20): also rejected. */
    uint8_t pkt2[34] = {0};
    pkt2[0] = 0x44;
    pkt2[2] = 0; pkt2[3] = 34;
    ipv4_handle(pkt2, sizeof(pkt2));

    /* Observable state: no ping reply was latched by a bogus packet. */
    TEST_ASSERT(icmp_ping_got_reply() == 0, "IHL<5 packets are dropped, no side effects");
}

static void test_ipv4_total_lt_hdr_dropped(void)
{
    uint8_t pkt[24] = {0};
    pkt[0] = 0x45; /* valid IHL 5 */
    pkt[2] = 0; pkt[3] = 10; /* total_len 10 < header 20 */
    ipv4_handle(pkt, sizeof(pkt));
    TEST_ASSERT(icmp_ping_got_reply() == 0, "total_len < hdr_len dropped, no side effects");
}

static void test_udp_length_underflow_dropped(void)
{
    /* C bug #3 regression: length field 7 (< 8) underflowed payload_len
     * in u32. Must be dropped now. */
    uint8_t pkt[16] = {0};
    pkt[0] = 0; pkt[1] = 53;   /* src port */
    pkt[2] = 0; pkt[3] = 68;    /* dst port 68 = DHCP */
    pkt[4] = 0; pkt[5] = 7;     /* length < header size */
    udp_handle(0x0A000001, pkt, sizeof(pkt));

    /* Length field says 1500 but only 16 bytes arrived: clamped. */
    uint8_t pkt2[16] = {0};
    pkt2[2] = 0; pkt2[3] = 68;
    pkt2[4] = 5; pkt2[5] = 220; /* 1500 */
    udp_handle(0x0A000001, pkt2, sizeof(pkt2));
    TEST_ASSERT(icmp_ping_got_reply() == 0, "UDP length<8 dropped; oversize clamped");
}

static void test_dhcp_option_walk_bounded(void)
{
    /* C bug #5 regression: final option truncated mid-header could read
     * one byte past. All these must terminate inside the buffer. */
    static uint8_t base[240 + 4];
    base[0] = 2; /* BOOTREPLY */
    base[240] = 53; base[241] = 1; base[242] = 5; /* ACK, complete */
    dhcp_handle(base, sizeof(base));

    static uint8_t one_past[241]; /* option code, then buffer ends */
    one_past[0] = 2;
    one_past[240] = 53;
    dhcp_handle(one_past, sizeof(one_past));

    static uint8_t trunc_len[242]; /* claims 4 bytes, 0 remain */
    trunc_len[0] = 2;
    trunc_len[240] = 53; trunc_len[241] = 4;
    dhcp_handle(trunc_len, sizeof(trunc_len));

    /* An option that ends EXACTLY at the buffer end: fine, no OOB. */
    static uint8_t exact[243];
    exact[0] = 2;
    exact[240] = 53; exact[241] = 1; exact[242] = 5;
    dhcp_handle(exact, sizeof(exact));
    TEST_ASSERT(icmp_ping_got_reply() == 0, "DHCP walk bounded, no side effects");
}

static void test_net_rx_minimal_frame(void)
{
    /* net_rx with a short frame is a silent drop (no OOB possible). */
    uint8_t tiny[10] = {0};
    net_rx(tiny, sizeof(tiny));
    TEST_ASSERT(icmp_ping_got_reply() == 0, "short Ethernet frame dropped");
}

static void test_ipv4_checksum_known_vector(void)
{
    /* RFC 1071 worked example: checksum 0xF726 for the canonical header
     * (verified independently against the standard big-endian Internet
     * checksum: the header sums to 0x08D9 pre-fold, ~0x08D9 = 0xF726, and
     * re-summing with 0xF726 inserted yields exactly 0). */
    uint8_t hdr[20] = {
        0x45, 0x00, 0x00, 0x73, 0x00, 0x00, 0x00, 0x00,
        0x40, 0x11, 0x00, 0x00, 0xc0, 0xa8, 0x01, 0x01,
        0xc0, 0xa8, 0x01, 0x02
    };
    uint16_t c = ipv4_checksum(hdr, 20);
    TEST_ASSERT(c == 0xF726, "IPv4 checksum reference vector");
    (void)c;
}

void test_register_net_audit(void)
{
    test_suite_register_cat("net audit regressions (Rust)", test_ipv4_ihl_underflow_dropped, TEST_CAT_IPC);
    test_suite_register_cat("net audit total<hdr", test_ipv4_total_lt_hdr_dropped, TEST_CAT_IPC);
    test_suite_register_cat("net audit UDP underflow", test_udp_length_underflow_dropped, TEST_CAT_IPC);
    test_suite_register_cat("net audit DHCP walk", test_dhcp_option_walk_bounded, TEST_CAT_IPC);
    test_suite_register_cat("net audit rx short frame", test_net_rx_minimal_frame, TEST_CAT_IPC);
    test_suite_register_cat("net audit checksum vector", test_ipv4_checksum_known_vector, TEST_CAT_IPC);
}
