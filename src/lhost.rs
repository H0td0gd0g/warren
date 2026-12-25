//! LHOST discovery. LHOST is never stored: it is read from `tun0` each time an
//! env snapshot is generated (VPN addresses change between sessions). When
//! `tun0` has no IPv4 address, the caller is asked to pick an interface.

use anyhow::Result;
use std::net::Ipv4Addr;
use std::process::Command;

/// All non-loopback interfaces that currently hold an IPv4 address, as
/// `(name, ip)` pairs, using `ip -4 -o addr`.
pub fn ipv4_interfaces() -> Result<Vec<(String, Ipv4Addr)>> {
    let out = Command::new("ip").args(["-4", "-o", "addr", "show"]).output()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut result = Vec::new();
    for line in text.lines() {
        // Format: "<idx>: <ifname>    inet <ip>/<prefix> ..."
        let mut fields = line.split_whitespace();
        let _idx = fields.next();
        let name = match fields.next() {
            Some(n) => n.to_string(),
            None => continue,
        };
        if name == "lo" {
            continue;
        }
        // Find the token after "inet".
        let mut iter = line.split_whitespace();
        while let Some(tok) = iter.next() {
            if tok == "inet" {
                if let Some(cidr) = iter.next() {
                    if let Some(ip) = cidr.split('/').next() {
                        if let Ok(parsed) = ip.parse::<Ipv4Addr>() {
                            result.push((name.clone(), parsed));
                        }
                    }
                }
                break;
            }
        }
    }
    Ok(result)
}

/// IPv4 address of `tun0`, if it has one.
pub fn tun0() -> Result<Option<Ipv4Addr>> {
    Ok(ipv4_interfaces()?
        .into_iter()
        .find(|(name, _)| name == "tun0")
        .map(|(_, ip)| ip))
}

/// Resolve LHOST for snapshot generation: prefer `tun0`, otherwise `None` so
/// callers fall back to interactive selection or simply omit LHOST.
pub fn detect() -> Result<Option<Ipv4Addr>> {
    tun0()
}
