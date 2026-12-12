use std::{io::Read, net::IpAddr, path::Path};

use anyhow::{Context, Result};
use flate2::read::GzDecoder;
use ip_network::{IpNetwork, Ipv6Network};
use maxminddb::{Reader, path};
use std::sync::LazyLock;

pub struct Countries(Reader<Vec<u8>>);

impl Countries {
    pub fn load(database: Option<&Path>) -> Result<Self> {
        if let Some(database) = database {
            return Reader::open_readfile(database).map(Self).with_context(|| {
                format!(
                    "read GeoIP database BUCKETSTREAM_GEO_DATABASE_PATH at {}",
                    database.display()
                )
            });
        }
        let compressed = include_bytes!("../vendor/db-ip/dbip-country-lite-2026-12.mmdb.gz");
        let mut data = Vec::new();
        GzDecoder::new(&compressed[..])
            .read_to_end(&mut data)
            .context("decompress bundled DB-IP country database")?;
        Reader::from_source(data)
            .map(Self)
            .context("read bundled DB-IP country database")
    }

    pub fn lookup(&self, ip: IpAddr) -> Option<&str> {
        let ip = ip.to_canonical();
        if !is_public_address(ip) {
            return None;
        }
        self.0
            .lookup(ip)
            .ok()?
            .decode_path(&path!["country", "iso_code"])
            .ok()?
    }
}

fn is_public_address(ip: IpAddr) -> bool {
    let ip = ip.to_canonical();
    let network = IpNetwork::from(ip);
    !network.is_multicast()
        && network.is_global()
        && match ip {
            IpAddr::V4(_) => true,
            IpAddr::V6(ip) => IPV6_GLOBAL_UNICAST.contains(ip) && !IPV6_DOCUMENTATION.contains(ip),
        }
}

// ip_network 0.4.1 predates the 3fff::/20 documentation allocation.
// Keep country lookups within the currently allocated global unicast space.
static IPV6_GLOBAL_UNICAST: LazyLock<Ipv6Network> =
    LazyLock::new(|| "2000::/3".parse().expect("valid global unicast CIDR"));
static IPV6_DOCUMENTATION: LazyLock<Ipv6Network> =
    LazyLock::new(|| "3fff::/20".parse().expect("valid documentation CIDR"));

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excludes_special_addresses_including_mapped_ipv4() {
        for address in [
            "0.1.2.3",
            "10.1.2.3",
            "100.64.0.1",
            "127.0.0.1",
            "169.254.1.1",
            "172.16.0.1",
            "192.0.0.1",
            "192.0.2.1",
            "192.168.0.1",
            "198.18.0.1",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "fc00::1",
            "fe80::1",
            "ff02::1",
            "2001:db8::1",
            "3fff::1",
            "::ffff:10.0.0.1",
        ] {
            assert!(!is_public_address(address.parse().unwrap()), "{address}");
        }
        for address in [
            "8.8.8.8",
            "100.128.0.1",
            "192.0.0.9",
            "192.0.0.10",
            "2001:4860:4860::8888",
            "::ffff:8.8.8.8",
        ] {
            assert!(is_public_address(address.parse().unwrap()), "{address}");
        }
    }
}
