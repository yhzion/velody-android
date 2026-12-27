use ipnet::IpNet;
use std::env;
use std::fs::File;
use std::io::{self, Read};
use std::net::{IpAddr, Ipv4Addr};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use velody_logic::sys;

pub(crate) struct Nets(Vec<IpNet>);

impl Nets {
    pub(crate) fn load(path: &Path) -> io::Result<Self> {
        let (entries, separator) = match sys::env_var("VELODY_TRUSTED_NETS") {
            Ok(value) => (value, ','),
            Err(env::VarError::NotPresent) => (read(path)?, '\n'),
            Err(env::VarError::NotUnicode(_)) => return Err(bad_net()),
        };
        entries
            .split(separator)
            .map(|line| line.split('#').next().unwrap_or_default().trim())
            .filter(|line| !line.is_empty())
            .map(|line| parse(line).ok_or_else(bad_net))
            .collect::<io::Result<Vec<_>>>()
            .map(Self)
    }

    pub(crate) fn trusted(&self, address: IpAddr) -> bool {
        let address = address.to_canonical();
        !address.is_loopback() && self.0.iter().any(|net| net.contains(&address))
    }
}

fn read(path: &Path) -> io::Result<String> {
    match File::open(path) {
        Ok(mut file) => {
            if file.metadata()?.mode() & 0o022 != 0 {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, "trusted-nets is writable by others"));
            }
            let mut contents = String::new();
            file.read_to_string(&mut contents)?;
            Ok(contents)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(error),
    }
}

fn bad_net() -> io::Error {
    io::Error::other("invalid trusted network")
}

fn parse(entry: &str) -> Option<IpNet> {
    let (ip, mask) = entry.split_once('/').map_or((entry, None), |(ip, mask)| (ip, Some(mask)));
    let addr: IpAddr = ip.parse().ok()?;
    let bits = match mask {
        None => {
            if addr.is_ipv4() {
                32
            } else {
                128
            }
        }
        Some(mask) if !mask.is_empty() && mask.bytes().all(|b| b.is_ascii_digit()) => mask.parse().ok()?,
        Some(mask) if addr.is_ipv4() => {
            let bits = u32::from(mask.parse::<Ipv4Addr>().ok()?);
            let bits = if bits != 0 && bits.leading_zeros() != 0 { !bits } else { bits };
            if bits.leading_ones() != bits.count_ones() {
                return None;
            }
            u8::try_from(bits.count_ones()).ok()?
        }
        _ => return None,
    };
    let net = IpNet::new(addr, bits).ok()?;
    (addr == net.network()).then_some(net)
}
