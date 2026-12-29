//! Who may connect without the token, from `backend/access.py`: the devices he has named by their address, and nobody until he has.

use crate::py::text;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Not an address or a network, as Python's `ipaddress` reads them; its words.
#[derive(Debug)]
pub struct Unreadable(pub String);

/// An address or, with fewer bits, all that begin like it.
#[derive(Clone, Copy, Debug)]
pub struct Network {
    from: IpAddr,
    pub bits: u32,
}

/// The way out that may stand behind `%` is left away.
pub(crate) fn address(name: &str) -> Option<IpAddr> {
    if !name.contains(':') {
        return name.parse::<Ipv4Addr>().ok().map(IpAddr::V4);
    }
    let name = match name.split_once('%') {
        Some((_, way)) if way.is_empty() || way.contains('%') => return None,
        Some((name, _)) => name,
        None => name,
    };
    name.parse::<Ipv6Addr>().ok().map(IpAddr::V6)
}

/// The number of an address, on the left of 128 bits.
fn bits_of(ip: IpAddr) -> u128 {
    match ip {
        IpAddr::V4(ip) => u128::from(u32::from(ip)).rotate_right(32),
        IpAddr::V6(ip) => ip.into(),
    }
}

/// How many of the first bits hold, of `/8`, or for the older addresses `/255.0.0.0` and `/0.255.255.255`.
fn length(mask: &str, from: IpAddr) -> Option<u32> {
    let most = if from.is_ipv4() { 32 } else { 128 };
    if !mask.is_empty() && mask.bytes().all(|c| c.is_ascii_digit()) {
        return mask.parse().ok().filter(|bits| *bits <= most);
    }
    if from.is_ipv6() {
        return None;
    }
    let mask = u32::from(mask.parse::<Ipv4Addr>().ok()?);
    let whole = |mask: u32| mask.leading_ones() == mask.count_ones();
    if whole(mask) { Some(mask.leading_ones()) } else { whole(!mask).then(|| mask.leading_zeros()) }
}

impl Network {
    pub fn read(net: &str) -> Result<Self, Unreadable> {
        let (name, mask) = net.split_once('/').map_or((net, None), |(name, mask)| (name, Some(mask)));
        let found = address(name).and_then(|from| {
            let bits = mask.map_or(Some(if from.is_ipv4() { 32 } else { 128 }), |mask| length(mask, from))?;
            Some(Self { from, bits })
        });
        match found {
            // an address with more than the network says is a slip of the pen
            Some(net) if bits_of(net.from).checked_shl(net.bits).unwrap_or(0) == 0 => Ok(net),
            Some(Self { from, bits }) => {
                let way = name.find('%').and_then(|at| name.get(at..)).unwrap_or_default();
                Err(Unreadable(format!("{from}{way}/{bits} has host bits set")))
            }
            None => Err(Unreadable(format!("{} does not appear to be an IPv4 or IPv6 network", text::repr_str(net)))),
        }
    }

    fn holds(&self, ip: IpAddr) -> bool {
        self.from.is_ipv4() == ip.is_ipv4() && (bits_of(self.from) ^ bits_of(ip)).leading_zeros() >= self.bits
    }
}

/// Who is trusted, one address or network per line; what follows `#` says whose it is. What cannot be read is an error, never a guess.
pub fn networks<'a>(lines: impl IntoIterator<Item = &'a str>) -> Result<Vec<Network>, Unreadable> {
    lines
        .into_iter()
        .map(|line| text::strip(line.split('#').next().unwrap_or_default()))
        .filter(|net| !net.is_empty())
        .map(Network::read)
        .collect()
}

/// Whether the peer is a device he has named. Never this machine itself, whatever network holds it: a tunnel or proxy that ends here
/// has its address too.
pub fn trusted_ip(peer: IpAddr, networks: &[Network]) -> bool {
    let peer = peer.to_canonical();
    !peer.is_loopback() && networks.iter().any(|network| network.holds(peer))
}

/// The same for a peer that is told as text; what is no address is nobody.
pub fn trusted(peer: &str, networks: &[Network]) -> bool {
    address(peer).is_some_and(|peer| trusted_ip(peer, networks))
}

#[cfg(test)]
mod tests {
    use super::{Network, networks, trusted};

    /// `access/python.tsv`: a network, the length that Python's `ipaddress` reads (`-`: none), and which of the peers it holds.
    #[test]
    fn networks_are_read_as_python_reads_them() {
        let peers: Vec<&str> = include_str!("access/peers.txt").lines().collect();
        for row in include_str!("access/python.tsv").lines() {
            let fields: Vec<&str> = row.split('\t').collect();
            let [name, bits, held] = fields.as_slice() else {
                panic!("a row has three fields: {row}");
            };
            let net = Network::read(name);
            assert_eq!(net.as_ref().map_or_else(|_| "-".to_owned(), |net| net.bits.to_string()), *bits, "{name}");
            if let Ok(net) = net {
                let ours: Vec<&str> = peers.iter().copied().filter(|peer| trusted(peer, &[net])).collect();
                assert_eq!(ours, held.split_whitespace().collect::<Vec<_>>(), "{name}");
            }
        }
    }

    #[test]
    fn lines_have_remarks_and_no_guesses() {
        let nets = networks(["# the phone", " 100.64.0.0/10 # fold", "", "10.0.0.7"]).map(|nets| nets.len());
        assert_eq!(nets.ok(), Some(2));
        assert!(networks(["10.0.0.7", "his phone"]).is_err());
        assert!(!trusted("10.0.0.7", &[]) && !trusted("", &[]));
    }
}
