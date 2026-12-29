//! Exhaustive Kani bounded model-checking harnesses for `crate::ssrf`.
//!
//! Kept out-of-line under `#[cfg(kani)] #[path = "ssrf_kani.rs"]` so
//! `cargo-mutants` targeting `crates/camel-api/src/ssrf.rs` emits zero
//! mutants for Kani proof code while keeping zero extra crate dependencies.

use super::is_ssrf_blocked_ip;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Independent pure-bitmask RFC CIDR oracle for blocked IPv4 ranges.
///
/// Intentionally avoids `Ipv4Addr::is_*` so the equivalence proof checks
/// production code against an independent bit-level specification.
fn spec_blocked_v4(bits: u32) -> bool {
    // 0.0.0.0/8 (covers unspecified 0.0.0.0)
    (bits & 0xff00_0000) == 0x0000_0000
        // 10.0.0.0/8 (RFC 1918)
        || (bits & 0xff00_0000) == 0x0a00_0000
        // 100.64.0.0/10 (RFC 6598, CGN)
        || (bits & 0xffc0_0000) == 0x6440_0000
        // 127.0.0.0/8 (loopback)
        || (bits & 0xff00_0000) == 0x7f00_0000
        // 169.254.0.0/16 (link-local)
        || (bits & 0xffff_0000) == 0xa9fe_0000
        // 172.16.0.0/12 (RFC 1918)
        || (bits & 0xfff0_0000) == 0xac10_0000
        // 192.168.0.0/16 (RFC 1918)
        || (bits & 0xffff_0000) == 0xc0a8_0000
        // 198.18.0.0/15 (RFC 2544, benchmark)
        || (bits & 0xfffe_0000) == 0xc612_0000
        // 224.0.0.0/4 (multicast)
        || (bits & 0xf000_0000) == 0xe000_0000
        // 240.0.0.0/4 (RFC 1112, reserved future-use; covers broadcast 255.255.255.255)
        || (bits & 0xf000_0000) == 0xf000_0000
}

#[kani::proof]
fn kani_ipv4_mapped_parity() {
    let bits: u32 = kani::any();
    let v4 = Ipv4Addr::from(bits);
    let mapped = v4.to_ipv6_mapped();
    assert!(is_ssrf_blocked_ip(&IpAddr::V6(mapped)) == is_ssrf_blocked_ip(&IpAddr::V4(v4)));
}

#[kani::proof]
fn kani_nat64_wkp_parity() {
    let bits: u32 = kani::any();
    let v4 = Ipv4Addr::from(bits);
    let nat64 = Ipv6Addr::new(0x0064, 0xff9b, 0, 0, 0, 0, (bits >> 16) as u16, bits as u16);
    assert!(is_ssrf_blocked_ip(&IpAddr::V6(nat64)) == is_ssrf_blocked_ip(&IpAddr::V4(v4)));
}

#[kani::proof]
fn kani_ipv4_blocked_spec_equivalence() {
    let bits: u32 = kani::any();
    assert!(is_ssrf_blocked_ip(&IpAddr::V4(Ipv4Addr::from(bits))) == spec_blocked_v4(bits));
}

#[kani::proof]
fn kani_ipv6_blocked_ranges_and_parity() {
    let bits: u128 = kani::any();
    let v6 = Ipv6Addr::from(bits);
    let blocked = is_ssrf_blocked_ip(&IpAddr::V6(v6));

    let is_v4_mapped = (bits >> 32) == 0xffff;
    let is_nat64_wkp = (bits >> 32) == (0x0064_ff9bu128 << 64);
    let embedded_v4_bits = bits as u32;

    if is_v4_mapped || is_nat64_wkp {
        assert!(blocked == is_ssrf_blocked_ip(&IpAddr::V4(Ipv4Addr::from(embedded_v4_bits))));
    }

    let expected = bits == 0
        || bits == 1
        || (bits >> 120) == 0xff
        || (bits >> 121) == 0x7e
        || (bits >> 118) == 0x3fa
        || (bits >> 118) == 0x3fb
        || (bits >> 112) == 0x2002
        || (bits >> 96) == 0x2001_0000
        || (is_v4_mapped && spec_blocked_v4(embedded_v4_bits))
        || (is_nat64_wkp && spec_blocked_v4(embedded_v4_bits));

    assert!(blocked == expected);
}
