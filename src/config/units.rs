//! Parsers for the value formats the configuration contract accepts.
//!
//! Durations are `<integer><unit>` where the unit is `ms`, `s`, `m`, or `h`.
//! Byte sizes are `<integer><unit>` where the unit is `B`, `KiB`, `MiB`, or
//! `GiB`. Trusted proxies are IP addresses or CIDR blocks.
//!
//! These parsers are deliberately strict: a value the gateway cannot interpret
//! is a configuration error, not something to guess at.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::Duration;

/// A parsed CIDR block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cidr {
    /// The network address, with host bits cleared.
    pub address: IpAddr,
    /// Prefix length in bits.
    pub prefix: u8,
}

impl Cidr {
    /// Returns `true` when `address` falls inside this block.
    ///
    /// A v4 block never contains a v6 address, and vice versa.
    #[must_use]
    pub fn contains(&self, address: IpAddr) -> bool {
        if self.address.is_ipv4() != address.is_ipv4() {
            return false;
        }

        let (network, bits) = as_bits(self.address);
        let (candidate, _) = as_bits(address);
        let host_bits = bits - self.prefix;
        let mask = if host_bits >= 128 {
            0
        } else {
            !((1u128 << host_bits) - 1)
        };

        network & mask == candidate & mask
    }
}

/// Parses a duration such as `10s` or `250ms`.
///
/// # Errors
///
/// Returns a message when the value is empty, lacks a unit, uses an unknown
/// unit, is zero, or does not fit in a [`Duration`].
pub fn parse_duration(value: &str) -> Result<Duration, String> {
    let (amount, unit) = split_amount(value)?;
    scale_duration(amount, unit)
}

/// Parses a duration where zero is meaningful, such as an upstream queue wait.
///
/// # Errors
///
/// Returns a message when the value is empty, lacks a unit, uses an unknown
/// unit, or does not fit in a [`Duration`].
pub fn parse_duration_allow_zero(value: &str) -> Result<Duration, String> {
    let (amount, unit) = split_amount_allow_zero(value)?;
    scale_duration(amount, unit)
}

fn scale_duration(amount: u64, unit: &str) -> Result<Duration, String> {
    let millis_per_unit = match unit {
        "ms" => 1,
        "s" => 1_000,
        "m" => 60_000,
        "h" => 3_600_000,
        other => {
            return Err(format!(
                "unknown duration unit \"{other}\"; expected ms, s, m, or h"
            ));
        }
    };

    let millis = amount
        .checked_mul(millis_per_unit)
        .ok_or_else(|| "duration is too large".to_owned())?;

    Ok(Duration::from_millis(millis))
}

/// Parses a byte size such as `10MiB` or `512B`.
///
/// # Errors
///
/// Returns a message when the value is empty, lacks a unit, uses an unknown
/// unit, is zero, or overflows a `u64`.
pub fn parse_size(value: &str) -> Result<u64, String> {
    let (amount, unit) = split_amount(value)?;

    let bytes_per_unit = match unit {
        "B" => 1,
        "KiB" => 1024,
        "MiB" => 1024 * 1024,
        "GiB" => 1024 * 1024 * 1024,
        other => {
            return Err(format!(
                "unknown size unit \"{other}\"; expected B, KiB, MiB, or GiB"
            ));
        }
    };

    amount
        .checked_mul(bytes_per_unit)
        .ok_or_else(|| "size is too large".to_owned())
}

/// Parses an IP address or CIDR block.
///
/// A bare address is treated as a single-host block (`/32` or `/128`). A block
/// with host bits set is rejected: `10.0.0.1/8` is almost always a mistake, and
/// silently masking it would hide that.
///
/// # Errors
///
/// Returns a message when the address or prefix is malformed, the prefix is too
/// long for the address family, or the block has host bits set.
pub fn parse_cidr(value: &str) -> Result<Cidr, String> {
    let value = value.trim();

    let (address, prefix) = match value.split_once('/') {
        Some((address, prefix)) => (address, Some(prefix)),
        None => (value, None),
    };

    let address: IpAddr = address
        .parse()
        .map_err(|_| format!("invalid IP address \"{address}\""))?;

    let bits = if address.is_ipv4() { 32 } else { 128 };
    let prefix = match prefix {
        Some(prefix) => prefix
            .parse::<u8>()
            .map_err(|_| format!("invalid prefix length \"{prefix}\""))?,
        None => bits,
    };

    if prefix > bits {
        return Err(format!(
            "prefix length {prefix} exceeds {bits} for {address}"
        ));
    }

    if has_host_bits(address, prefix) {
        return Err(format!(
            "host bits must be zero; use {}/{}",
            network_address(address, prefix),
            prefix
        ));
    }

    Ok(Cidr { address, prefix })
}

/// Splits `<digits><unit>` and rejects zero and non-numeric amounts.
fn split_amount(value: &str) -> Result<(u64, &str), String> {
    let (amount, unit) = split_amount_allow_zero(value)?;

    if amount == 0 {
        return Err("must be greater than zero".to_owned());
    }

    Ok((amount, unit))
}

/// Splits `<digits><unit>` and rejects non-numeric amounts.
fn split_amount_allow_zero(value: &str) -> Result<(u64, &str), String> {
    let value = value.trim();

    if value.is_empty() {
        return Err("must not be empty".to_owned());
    }

    let digits = value
        .find(|character: char| !character.is_ascii_digit())
        .unwrap_or(value.len());
    let (number, unit) = value.split_at(digits);

    if number.is_empty() {
        return Err(format!("must begin with a number, got \"{value}\""));
    }
    if unit.is_empty() {
        return Err("missing a unit, for example \"10s\" or \"10MiB\"".to_owned());
    }

    let amount = number
        .parse::<u64>()
        .map_err(|_| format!("number is too large: \"{number}\""))?;

    Ok((amount, unit))
}

fn has_host_bits(address: IpAddr, prefix: u8) -> bool {
    let (value, bits) = as_bits(address);
    let host_bits = bits - prefix;

    if host_bits >= 128 {
        value != 0
    } else {
        value & ((1u128 << host_bits) - 1) != 0
    }
}

fn network_address(address: IpAddr, prefix: u8) -> IpAddr {
    let (value, bits) = as_bits(address);
    let host_bits = bits - prefix;
    let network = if host_bits >= 128 {
        0
    } else {
        value & !((1u128 << host_bits) - 1)
    };

    match address {
        IpAddr::V4(_) => IpAddr::V4(Ipv4Addr::from(network as u32)),
        IpAddr::V6(_) => IpAddr::V6(Ipv6Addr::from(network)),
    }
}

fn as_bits(address: IpAddr) -> (u128, u8) {
    match address {
        IpAddr::V4(address) => (u128::from(u32::from(address)), 32),
        IpAddr::V6(address) => (u128::from(address), 128),
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_cidr, parse_duration, parse_duration_allow_zero, parse_size};
    use std::time::Duration;

    #[test]
    fn durations_accept_the_documented_units() {
        assert_eq!(parse_duration("250ms"), Ok(Duration::from_millis(250)));
        assert_eq!(parse_duration("10s"), Ok(Duration::from_secs(10)));
        assert_eq!(parse_duration("2m"), Ok(Duration::from_secs(120)));
        assert_eq!(parse_duration("1h"), Ok(Duration::from_secs(3600)));
    }

    #[test]
    fn durations_reject_zero_and_malformed_values() {
        for value in ["0s", "s", "10", "10d", "", "  ", "1.5s", "-1s"] {
            assert!(
                parse_duration(value).is_err(),
                "\"{value}\" must be rejected"
            );
        }
    }

    #[test]
    fn a_zero_duration_is_allowed_only_where_documented() {
        assert!(parse_duration("0s").is_err());
        assert_eq!(parse_duration_allow_zero("0s"), Ok(Duration::from_secs(0)));
        assert_eq!(
            parse_duration_allow_zero("250ms"),
            Ok(Duration::from_millis(250))
        );
    }

    #[test]
    fn sizes_accept_the_documented_units() {
        assert_eq!(parse_size("512B"), Ok(512));
        assert_eq!(parse_size("1KiB"), Ok(1024));
        assert_eq!(parse_size("10MiB"), Ok(10 * 1024 * 1024));
        assert_eq!(parse_size("1GiB"), Ok(1024 * 1024 * 1024));
    }

    #[test]
    fn sizes_reject_zero_and_malformed_values() {
        for value in ["0B", "10mb", "10MB", "10", "", "1.5MiB"] {
            assert!(parse_size(value).is_err(), "\"{value}\" must be rejected");
        }
    }

    #[test]
    fn cidrs_accept_blocks_and_bare_addresses() {
        let block = parse_cidr("10.0.0.0/8").expect("a valid block");
        assert_eq!(block.prefix, 8);
        assert_eq!(block.address.to_string(), "10.0.0.0");

        let host = parse_cidr("192.168.1.5").expect("a bare address");
        assert_eq!(host.prefix, 32);

        let v6 = parse_cidr("2001:db8::/32").expect("a valid v6 block");
        assert_eq!(v6.prefix, 32);
    }

    #[test]
    fn cidrs_reject_host_bits_and_bad_prefixes() {
        for value in ["10.0.0.1/8", "10.0.0.0/33", "not-an-ip", "10.0.0.0/x", ""] {
            assert!(parse_cidr(value).is_err(), "\"{value}\" must be rejected");
        }
    }

    #[test]
    fn a_cidr_contains_only_its_own_family_and_range() {
        let block = parse_cidr("10.0.0.0/8").expect("a valid block");

        assert!(block.contains("10.1.2.3".parse().expect("v4")));
        assert!(!block.contains("11.0.0.1".parse().expect("v4")));
        assert!(!block.contains("::1".parse().expect("v6")));

        let host = parse_cidr("127.0.0.1").expect("a bare address");
        assert!(host.contains("127.0.0.1".parse().expect("v4")));
        assert!(!host.contains("127.0.0.2".parse().expect("v4")));
    }
}
