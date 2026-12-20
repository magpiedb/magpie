//! Who calls the MCP browser login (ANU-117, `oauth.rs`): the caller that its limits count per minute.
//!
//! A caller is an IPv4 address, or the /64 of an IPv6 address (a device takes new host bits for privacy at will). The
//! source port, the app and the tenant play no part. The address is the peer of the TCP connection (`ConnectInfo`,
//! which `serve::http` gives every request). Only when that peer is in `--trusted-proxy` are `X-Forwarded-For` and
//! `Forwarded` (RFC 7239) read: from the right, across trusted hops, to the first address that is not trusted. A
//! trusted peer with headers that cannot be read, that name only trusted hops, or whose two families name two
//! addresses gets a `400`: no other identity is guessed. With no `ConnectInfo` (a router served with no connect
//! info, `oneshot`) every request is one caller, `Unknown`, and the headers are not read.
//!
//! Addresses are compared in their canonical form: an IPv4-mapped IPv6 address (`::ffff:a.b.c.d`) is the IPv4
//! address, in the flag, in the peer and in every hop. Trust is decided on the whole address, before the /64.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::str::FromStr;

use axum::http::header::{HeaderMap, HeaderName, FORWARDED};
use ipnet::{IpNet, Ipv4Net, Ipv6Net};

/// The most bytes of all the lines of one forwarding header, and the most hops it names.
pub(crate) const MAX_HEADER_BYTES: usize = 4096;
pub(crate) const MAX_HOPS: usize = 32;

const X_FORWARDED_FOR: HeaderName = HeaderName::from_static("x-forwarded-for");

/// One address or network of `--trusted-proxy`: a proxy in front of the server whose forwarding headers are read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrustedProxy(IpNet);

/// The one message of a value of `--trusted-proxy` that cannot be used. It never quotes the value.
pub const BAD_TRUSTED_PROXY: &str = "--trusted-proxy needs an IP address or a network in CIDR notation";

impl FromStr for TrustedProxy {
    type Err = &'static str;

    /// `10.0.0.5` (a /32), `2001:db8::7` (a /128), `10.0.0.0/8`, `2001:db8::/32`. Refused: a host name, a port,
    /// brackets, a zone, a list, a network with host bits set, a prefix that is not a number in range, and /0 (that
    /// would trust every caller to name itself). An IPv4-mapped network (`::ffff:10.0.0.0/104`) is its IPv4 network.
    fn from_str(s: &str) -> Result<TrustedProxy, &'static str> {
        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_hexdigit() || matches!(b, b'.' | b':' | b'/')) {
            return Err(BAD_TRUSTED_PROXY);
        }
        let (addr, len) = match s.split_once('/') {
            Some((a, l)) => {
                let ok = !l.is_empty() && l.len() <= 3 && l.bytes().all(|b| b.is_ascii_digit()) && !(l.len() > 1 && l.starts_with('0'));
                (a, Some(l.parse::<u8>().ok().filter(|_| ok).ok_or(BAD_TRUSTED_PROXY)?))
            }
            None => (s, None),
        };
        let ip: IpAddr = addr.parse().map_err(|_| BAD_TRUSTED_PROXY)?;
        let net = match (ip, len) {
            (IpAddr::V6(v6), Some(l)) if v6.to_ipv4_mapped().is_some() => {
                let v4 = v6.to_ipv4_mapped().expect("mapped");
                IpNet::V4(Ipv4Net::new(v4, l.checked_sub(96).filter(|l| *l > 0).ok_or(BAD_TRUSTED_PROXY)?).map_err(|_| BAD_TRUSTED_PROXY)?)
            }
            (_, Some(0)) => return Err(BAD_TRUSTED_PROXY),
            (IpAddr::V4(v4), Some(l)) => IpNet::V4(Ipv4Net::new(v4, l).map_err(|_| BAD_TRUSTED_PROXY)?),
            (IpAddr::V6(v6), Some(l)) => IpNet::V6(Ipv6Net::new(v6, l).map_err(|_| BAD_TRUSTED_PROXY)?),
            (ip, None) => match ip.to_canonical() {
                IpAddr::V4(v4) => IpNet::V4(Ipv4Net::new(v4, 32).expect("a /32")),
                IpAddr::V6(v6) => IpNet::V6(Ipv6Net::new(v6, 128).expect("a /128")),
            },
        };
        if net.trunc() != net {
            return Err(BAD_TRUSTED_PROXY);
        }
        Ok(TrustedProxy(net))
    }
}

/// The trusted proxies of a server: `--trusted-proxy`, empty by default (nothing is trusted, also not loopback).
#[derive(Clone, Debug, Default)]
pub(crate) struct Proxies(Vec<IpNet>);

impl Proxies {
    pub(crate) fn new(list: Vec<TrustedProxy>) -> Proxies {
        Proxies(list.into_iter().map(|p| p.0).collect())
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether `ip` (canonical) is one of them.
    fn trusts(&self, ip: IpAddr) -> bool {
        self.0.iter().any(|n| n.contains(&ip))
    }
}

/// One caller of the limits: an IPv4 address, the first 64 bits of an IPv6 address, or every request with no peer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Caller {
    V4(u32),
    V6(u64),
    Unknown,
}

impl Caller {
    pub(crate) fn of(ip: IpAddr) -> Caller {
        match ip.to_canonical() {
            IpAddr::V4(v4) => Caller::V4(u32::from(v4)),
            IpAddr::V6(v6) => Caller::V6((u128::from(v6) >> 64) as u64),
        }
    }
}

/// A trusted peer sent forwarding headers that name no caller: unreadable, too long, only trusted hops, or two
/// families that name two addresses. Answered `400`, with no count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BadForwarding;

/// The caller of a request from `peer` (None: no `ConnectInfo`).
pub(crate) fn caller(peer: Option<SocketAddr>, headers: &HeaderMap, proxies: &Proxies) -> Result<Caller, BadForwarding> {
    client(peer, headers, proxies).map(|ip| ip.map_or(Caller::Unknown, Caller::of))
}

/// The client address of a request (canonical), before the /64: None with no peer.
pub(crate) fn client(peer: Option<SocketAddr>, headers: &HeaderMap, proxies: &Proxies) -> Result<Option<IpAddr>, BadForwarding> {
    let Some(peer) = peer else { return Ok(None) };
    let peer = peer.ip().to_canonical();
    if !proxies.trusts(peer) {
        return Ok(Some(peer));
    }
    let xff = lines(headers, &X_FORWARDED_FOR)?.map(|l| x_forwarded_for(&l).and_then(|c| walk(&c, proxies))).transpose()?;
    let fwd = lines(headers, &FORWARDED)?.map(|l| forwarded(&l).and_then(|c| walk(&c, proxies))).transpose()?;
    match (xff, fwd) {
        (None, None) => Ok(Some(peer)),
        (Some(a), None) | (None, Some(a)) => Ok(Some(a)),
        (Some(a), Some(b)) if a == b => Ok(Some(a)),
        _ => Err(BadForwarding),
    }
}

/// Every line of header `name`, in the order of the request. None: not sent. Err: over `MAX_HEADER_BYTES` together,
/// or a byte that is not visible ASCII, a space or a tab.
fn lines(headers: &HeaderMap, name: &HeaderName) -> Result<Option<Vec<String>>, BadForwarding> {
    let mut out = Vec::new();
    let mut bytes = 0;
    for v in headers.get_all(name) {
        bytes += v.len();
        if bytes > MAX_HEADER_BYTES {
            return Err(BadForwarding);
        }
        out.push(v.to_str().map_err(|_| BadForwarding)?.to_owned());
    }
    Ok((!out.is_empty()).then_some(out))
}

/// The client: the first address from the right that is not trusted. Every hop trusted: no client is named.
fn walk(chain: &[IpAddr], proxies: &Proxies) -> Result<IpAddr, BadForwarding> {
    chain.iter().rev().copied().find(|ip| !proxies.trusts(*ip)).ok_or(BadForwarding)
}

fn ows(s: &str) -> &str {
    s.trim_matches([' ', '\t'])
}

/// `X-Forwarded-For`: addresses separated by commas, its lines one list. An address is IPv4 or IPv6 as it is, or
/// `a.b.c.d:port`, `[v6]` or `[v6]:port`.
fn x_forwarded_for(lines: &[String]) -> Result<Vec<IpAddr>, BadForwarding> {
    let mut chain = Vec::new();
    for line in lines {
        for node in line.split(',') {
            if chain.len() == MAX_HOPS {
                return Err(BadForwarding);
            }
            chain.push(xff_node(ows(node)).ok_or(BadForwarding)?);
        }
    }
    Ok(chain)
}

fn xff_node(s: &str) -> Option<IpAddr> {
    if let Ok(ip) = s.parse::<Ipv4Addr>() {
        return Some(IpAddr::V4(ip));
    }
    if let Ok(ip) = s.parse::<Ipv6Addr>() {
        return Some(IpAddr::V6(ip).to_canonical());
    }
    bracketed_or_v4_port(s)
}

/// `[v6]`, `[v6]:port` or `a.b.c.d:port`, canonical.
fn bracketed_or_v4_port(s: &str) -> Option<IpAddr> {
    if let Some(rest) = s.strip_prefix('[') {
        let (inside, after) = rest.split_once(']')?;
        let ip = inside.parse::<Ipv6Addr>().ok()?;
        if !after.is_empty() {
            port(after.strip_prefix(':')?)?;
        }
        return Some(IpAddr::V6(ip).to_canonical());
    }
    let (ip, p) = s.rsplit_once(':')?;
    port(p)?;
    ip.parse::<Ipv4Addr>().ok().map(IpAddr::V4)
}

/// A port: 1 to 5 digits, at most 65535.
fn port(s: &str) -> Option<u16> {
    (!s.is_empty() && s.len() <= 5 && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse().ok()).flatten()
}

/// `tchar` of RFC 9110 section 5.6.2.
fn tchar(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
}

/// `Forwarded` (RFC 7239): elements separated by commas, pairs by semicolons, outside quoted strings. Each element has
/// exactly one `for`, and no parameter twice (names in any case). `by`, `proto`, `host` and extensions are checked
/// for their form and not used. A `for` of `unknown` or an obfuscated name (`_x`) names no address: refused.
fn forwarded(lines: &[String]) -> Result<Vec<IpAddr>, BadForwarding> {
    let mut chain = Vec::new();
    for line in lines {
        for element in split_outside_quotes(line, b',')? {
            if chain.len() == MAX_HOPS {
                return Err(BadForwarding);
            }
            chain.push(forwarded_element(ows(element))?);
        }
    }
    Ok(chain)
}

/// `s` cut at every `sep` that is not inside a quoted string. Err: a quoted string with no end, or a `\` at the end.
fn split_outside_quotes(s: &str, sep: u8) -> Result<Vec<&str>, BadForwarding> {
    let b = s.as_bytes();
    let (mut out, mut from, mut quoted, mut i) = (Vec::new(), 0, false, 0);
    while i < b.len() {
        match b[i] {
            b'\\' if quoted => i += 1,
            b'"' => quoted = !quoted,
            c if c == sep && !quoted => {
                out.push(&s[from..i]);
                from = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    if quoted || i > b.len() {
        return Err(BadForwarding);
    }
    out.push(&s[from..]);
    Ok(out)
}

fn forwarded_element(element: &str) -> Result<IpAddr, BadForwarding> {
    if element.is_empty() {
        return Err(BadForwarding);
    }
    let mut names: Vec<String> = Vec::new();
    let mut client = None;
    for pair in split_outside_quotes(element, b';')? {
        let (name, value) = ows(pair).split_once('=').ok_or(BadForwarding)?;
        if name.is_empty() || !name.bytes().all(tchar) {
            return Err(BadForwarding);
        }
        let name = name.to_ascii_lowercase();
        if names.contains(&name) {
            return Err(BadForwarding);
        }
        let (text, quoted) = value_of(value)?;
        if name == "for" {
            client = Some(for_node(&text, quoted)?);
        }
        names.push(name);
    }
    client.ok_or(BadForwarding)
}

/// A `token` or a `quoted-string` (RFC 9110 section 5.6.4), unescaped, and whether it was quoted.
fn value_of(v: &str) -> Result<(String, bool), BadForwarding> {
    let Some(inner) = v.strip_prefix('"') else {
        return if !v.is_empty() && v.bytes().all(tchar) { Ok((v.to_owned(), false)) } else { Err(BadForwarding) };
    };
    let inner = inner.strip_suffix('"').ok_or(BadForwarding)?;
    let (mut out, mut it) = (String::new(), inner.chars());
    while let Some(c) = it.next() {
        match c {
            '\\' => out.push(it.next().ok_or(BadForwarding)?),
            '"' => return Err(BadForwarding),
            c => out.push(c),
        }
    }
    Ok((out, true))
}

/// The node of `for` (RFC 7239 section 6): IPv4 as a token; in a quoted string also with a port, or `[v6]` with or
/// without one.
fn for_node(text: &str, quoted: bool) -> Result<IpAddr, BadForwarding> {
    if let Ok(ip) = text.parse::<Ipv4Addr>() {
        return Ok(IpAddr::V4(ip));
    }
    if !quoted {
        return Err(BadForwarding);
    }
    bracketed_or_v4_port(text).ok_or(BadForwarding)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn proxies(list: &[&str]) -> Proxies {
        Proxies::new(list.iter().map(|s| s.parse().unwrap_or_else(|e| panic!("{s}: {e}"))).collect())
    }

    fn peer(s: &str) -> Option<SocketAddr> {
        Some(s.parse().unwrap())
    }

    fn headers(list: &[(&str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in list {
            h.append(HeaderName::from_bytes(k.as_bytes()).unwrap(), HeaderValue::from_bytes(v.as_bytes()).unwrap());
        }
        h
    }

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn a_trusted_proxy_is_an_address_or_an_aligned_network() {
        for (ok, net) in [
            ("10.0.0.5", "10.0.0.5/32"),
            ("10.0.0.0/8", "10.0.0.0/8"),
            ("192.168.1.0/24", "192.168.1.0/24"),
            ("0.0.0.0/1", "0.0.0.0/1"),
            ("255.255.255.255/32", "255.255.255.255/32"),
            ("2001:db8::7", "2001:db8::7/128"),
            ("2001:db8::/32", "2001:db8::/32"),
            ("::1", "::1/128"),
            ("fd00::/8", "fd00::/8"),
            ("::/1", "::/1"),
            ("::ffff:10.0.0.5", "10.0.0.5/32"),
            ("::ffff:10.0.0.0/104", "10.0.0.0/8"),
            ("::ffff:10.0.0.5/128", "10.0.0.5/32"),
            ("::ffff:0.0.0.0/97", "0.0.0.0/1"),
        ] {
            assert_eq!(ok.parse::<TrustedProxy>().map(|p| p.0), Ok(net.parse::<IpNet>().unwrap()), "{ok}");
        }
        for bad in [
            "",
            " 10.0.0.1",
            "10.0.0.1 ",
            "localhost",
            "proxy.example.com",
            "10.0.0.1:80",
            "[::1]",
            "[::1]:80",
            "fe80::1%eth0",
            "fe80::1%1",
            "10.0.0.1,10.0.0.2",
            "10.0.0.1/8",
            "10.0.0.0/33",
            "10.0.0.0/",
            "10.0.0.0/-1",
            "10.0.0.0/+8",
            "10.0.0.0/08",
            "10.0.0.0/8/8",
            "0.0.0.0/0",
            "::/0",
            "2001:db8::1/32",
            "2001:db8::/129",
            "::ffff:0.0.0.0/96",
            "::ffff:10.0.0.0/96",
            "::ffff:10.0.0.0/64",
            "::ffff:10.0.0.5/104",
            "010.0.0.1",
            "1.2.3",
            "*",
        ] {
            assert_eq!(bad.parse::<TrustedProxy>(), Err(BAD_TRUSTED_PROXY), "{bad:?}");
        }
        assert!(!BAD_TRUSTED_PROXY.contains('"'));
    }

    #[test]
    fn a_caller_is_an_ipv4_address_or_an_ipv6_slash_64() {
        assert_eq!(Caller::of(ip("192.0.2.1")), Caller::V4(0xc000_0201));
        assert_ne!(Caller::of(ip("192.0.2.1")), Caller::of(ip("192.0.2.2")));
        assert_eq!(Caller::of(ip("2001:db8:1:2:aaaa::1")), Caller::of(ip("2001:db8:1:2:ffff:1:2:3")), "privacy addresses of one /64");
        assert_ne!(Caller::of(ip("2001:db8:1:2::1")), Caller::of(ip("2001:db8:1:3::1")));
        assert_eq!(Caller::of(ip("::ffff:192.0.2.1")), Caller::of(ip("192.0.2.1")), "IPv4-mapped");
        assert_ne!(Caller::of(ip("::1")), Caller::of(ip("0.0.0.1")), "::1 is not mapped");
        assert_eq!(caller(None, &headers(&[("x-forwarded-for", "203.0.113.9")]), &proxies(&["0.0.0.0/1"])), Ok(Caller::Unknown));
        // The port plays no part.
        let none = Proxies::default();
        assert_eq!(caller(peer("192.0.2.1:1"), &HeaderMap::new(), &none), caller(peer("192.0.2.1:65535"), &HeaderMap::new(), &none));
    }

    #[test]
    fn headers_count_only_from_a_trusted_peer() {
        let forged = headers(&[("x-forwarded-for", "203.0.113.9"), ("forwarded", "for=198.51.100.4")]);
        let malformed = headers(&[("x-forwarded-for", "not, an, address"), ("forwarded", "for=\"[::1")]);
        for list in [&[][..], &["10.0.0.0/8"][..], &["192.0.2.2"][..]] {
            let p = proxies(list);
            for h in [&forged, &malformed] {
                assert_eq!(client(peer("192.0.2.1:5"), h, &p), Ok(Some(ip("192.0.2.1"))), "{list:?}");
            }
        }
        let p = proxies(&["10.0.0.0/8"]);
        assert_eq!(client(peer("10.1.2.3:5"), &HeaderMap::new(), &p), Ok(Some(ip("10.1.2.3"))), "a trusted peer with no header");
        assert_eq!(client(peer("10.1.2.3:5"), &headers(&[("x-forwarded-for", "203.0.113.9")]), &p), Ok(Some(ip("203.0.113.9"))));
        assert_eq!(client(peer("[::ffff:10.1.2.3]:5"), &headers(&[("x-forwarded-for", "203.0.113.9")]), &p), Ok(Some(ip("203.0.113.9"))), "a mapped peer");
        assert_eq!(client(peer("10.1.2.3:5"), &malformed, &p), Err(BadForwarding));
    }

    #[test]
    fn the_walk_stops_at_the_first_address_that_is_not_trusted() {
        let p = proxies(&["10.0.0.0/8", "2001:db8:aaaa::/48", "::ffff:172.16.0.0/108"]);
        let at = |list: &[(&str, &str)]| client(peer("10.0.0.1:443"), &headers(list), &p);
        // A forged left part is not the caller: the first untrusted from the right is.
        assert_eq!(at(&[("x-forwarded-for", "1.1.1.1, 203.0.113.9, 10.0.0.7")]), Ok(Some(ip("203.0.113.9"))));
        assert_eq!(at(&[("x-forwarded-for", "1.1.1.1, 203.0.113.9"), ("x-forwarded-for", "10.0.0.7, 172.16.0.9")]), Ok(Some(ip("203.0.113.9"))), "lines in order");
        // An untrusted hop in the middle stops the walk, though trusted ones are left of it.
        assert_eq!(at(&[("x-forwarded-for", "10.9.9.9, 198.51.100.1, 10.0.0.7")]), Ok(Some(ip("198.51.100.1"))));
        assert_eq!(at(&[("x-forwarded-for", "::ffff:203.0.113.9, ::ffff:10.0.0.7")]), Ok(Some(ip("203.0.113.9"))), "mapped hops");
        // Trust is of the whole address: another address of a trusted /48 is trusted, of its /64 but not the network not.
        assert_eq!(at(&[("x-forwarded-for", "2001:db8:bbbb::1, 2001:db8:aaaa:1::1")]), Ok(Some(ip("2001:db8:bbbb::1"))));
        let one = proxies(&["10.0.0.1", "2001:db8::1"]);
        assert_eq!(client(peer("[2001:db8::1]:1"), &headers(&[("x-forwarded-for", "2001:db8::2")]), &one), Ok(Some(ip("2001:db8::2"))), "same /64, not trusted");
        assert_eq!(client(peer("[2001:db8::2]:1"), &headers(&[("x-forwarded-for", "203.0.113.9")]), &one), Ok(Some(ip("2001:db8::2"))), "a peer of a trusted /64 that is not trusted");
        // Only trusted hops: no caller.
        assert_eq!(at(&[("x-forwarded-for", "10.0.0.9, 10.0.0.7")]), Err(BadForwarding));
        assert_eq!(at(&[("forwarded", "for=10.0.0.9")]), Err(BadForwarding));
    }

    #[test]
    fn x_forwarded_for_is_read_strictly() {
        let p = proxies(&["127.0.0.1"]);
        let at = |v: &str| client(peer("127.0.0.1:1"), &headers(&[("x-forwarded-for", v)]), &p);
        for (v, want) in [
            ("203.0.113.9", "203.0.113.9"),
            ("  203.0.113.9\t", "203.0.113.9"),
            ("203.0.113.9:443", "203.0.113.9"),
            ("2001:db8::9", "2001:db8::9"),
            ("[2001:db8::9]", "2001:db8::9"),
            ("[2001:db8::9]:65535", "2001:db8::9"),
            ("[::ffff:203.0.113.9]:0", "203.0.113.9"),
            ("1.1.1.1,203.0.113.9", "203.0.113.9"),
        ] {
            assert_eq!(at(v), Ok(Some(ip(want))), "{v}");
        }
        for bad in [
            "",
            " ",
            "203.0.113.9,",
            ",203.0.113.9",
            "203.0.113.9,,1.1.1.1",
            "unknown",
            "client.example.com",
            "203.0.113.9:",
            "203.0.113.9:65536",
            "203.0.113.9:443x",
            "203.0.113.9:+44",
            "[2001:db8::9",
            "[2001:db8::9]x",
            "[2001:db8::9]:",
            "[203.0.113.9]",
            "fe80::1%eth0",
            "[fe80::1%25eth0]",
            "2001:db8::9:443:",
            "_hidden",
            "\"203.0.113.9\"",
        ] {
            assert_eq!(at(bad), Err(BadForwarding), "{bad:?}");
        }
        let h = {
            let mut h = HeaderMap::new();
            h.append("x-forwarded-for", HeaderValue::from_bytes(b"203.0.113.9, \xc3\xa9").unwrap());
            h
        };
        assert_eq!(client(peer("127.0.0.1:1"), &h, &p), Err(BadForwarding), "not ASCII");
    }

    #[test]
    fn forwarded_is_read_as_rfc_7239_says() {
        let p = proxies(&["127.0.0.1"]);
        let at = |v: &str| client(peer("127.0.0.1:1"), &headers(&[("forwarded", v)]), &p);
        for (v, want) in [
            ("for=203.0.113.9", "203.0.113.9"),
            ("For=203.0.113.9", "203.0.113.9"),
            ("for=\"203.0.113.9\"", "203.0.113.9"),
            ("for=\"203.0.113.9:4711\"", "203.0.113.9"),
            ("for=\"[2001:db8:cafe::17]\"", "2001:db8:cafe::17"),
            ("for=\"[2001:db8:cafe::17]:4711\"", "2001:db8:cafe::17"),
            ("for=\"[2001:db8:cafe::\\17]\"", "2001:db8:cafe::17"),
            ("for=203.0.113.9;proto=https;by=10.0.0.1;host=\"a.example:8443\"", "203.0.113.9"),
            ("proto=http;for=203.0.113.9", "203.0.113.9"),
            ("for=203.0.113.9; proto=https", "203.0.113.9"),
            ("for=203.0.113.9;ext=\"a,b;c\"", "203.0.113.9"),
            ("for=1.1.1.1, for=203.0.113.9", "203.0.113.9"),
            ("for=1.1.1.1,for=\"[2001:db8::9]\"", "2001:db8::9"),
        ] {
            assert_eq!(at(v), Ok(Some(ip(want))), "{v}");
        }
        for bad in [
            "",
            "for=",
            "for=unknown",
            "for=\"unknown\"",
            "for=_hidden",
            "for=\"_hidden:_port\"",
            "for=\"203.0.113.9:_p\"",
            "for=\"203.0.113.9:99999\"",
            "for=\"203.0.113.9:\"",
            "for=2001:db8::9",
            "for=\"2001:db8::9\"",
            "for=\"[2001:db8::9\"",
            "for=\"[2001:db8::9]",
            "for=[2001:db8::9]",
            "for=\"[fe80::1%25eth0]\"",
            "for=203.0.113.9:80",
            "for=203.0.113.9;for=1.1.1.1",
            "for=203.0.113.9;FOR=1.1.1.1",
            "for=203.0.113.9;proto=http;Proto=https",
            "proto=https",
            "for=203.0.113.9,",
            "for=203.0.113.9,,for=1.1.1.1",
            "for=203.0.113.9;",
            ";for=203.0.113.9",
            "for =203.0.113.9",
            "for= 203.0.113.9",
            "for=203.0.113.9;proto=",
            "for=203.0.113.9;host=a b",
            "fo r=203.0.113.9",
            "for=\"203.0.113.9\"x",
            "for=\"203.0.113.9\\\"",
            "for=client.example.com",
            "for=203.0.113.9;ext=\"open",
        ] {
            assert_eq!(at(bad), Err(BadForwarding), "{bad:?}");
        }
    }

    #[test]
    fn two_families_must_name_the_same_address() {
        let p = proxies(&["127.0.0.1"]);
        let at = |xff: &str, fwd: &str| client(peer("127.0.0.1:1"), &headers(&[("x-forwarded-for", xff), ("forwarded", fwd)]), &p);
        assert_eq!(at("203.0.113.9", "for=203.0.113.9"), Ok(Some(ip("203.0.113.9"))));
        assert_eq!(at("[2001:db8::9]:1", "for=\"[2001:db8::9]:2\""), Ok(Some(ip("2001:db8::9"))), "ports differ, the address is one");
        assert_eq!(at("::ffff:203.0.113.9", "for=203.0.113.9"), Ok(Some(ip("203.0.113.9"))));
        assert_eq!(at("203.0.113.9", "for=203.0.113.8"), Err(BadForwarding));
        assert_eq!(at("2001:db8::9", "for=\"[2001:db8::8]\""), Err(BadForwarding), "one /64, two addresses");
        assert_eq!(at("203.0.113.9", "for=unknown"), Err(BadForwarding), "one family cannot be read");
        assert_eq!(at("nonsense", "for=203.0.113.9"), Err(BadForwarding));
    }

    #[test]
    fn a_header_is_bounded_in_bytes_and_hops() {
        let p = proxies(&["127.0.0.1"]);
        let at = |list: &[(&str, &str)]| client(peer("127.0.0.1:1"), &headers(list), &p);
        let hops = |n: usize| (0..n).map(|i| format!("198.51.{}.{}", i / 250, i % 250 + 1)).collect::<Vec<_>>();
        assert_eq!(at(&[("x-forwarded-for", &hops(32).join(","))]), Ok(Some(ip("198.51.0.32"))));
        assert_eq!(at(&[("x-forwarded-for", &hops(33).join(","))]), Err(BadForwarding));
        assert_eq!(at(&[("x-forwarded-for", &hops(16).join(",")), ("x-forwarded-for", &hops(17).join(","))]), Err(BadForwarding), "hops of all lines");
        let fwd = |n: usize| hops(n).iter().map(|h| format!("for={h}")).collect::<Vec<_>>().join(",");
        assert_eq!(at(&[("forwarded", &fwd(32))]), Ok(Some(ip("198.51.0.32"))));
        assert_eq!(at(&[("forwarded", &fwd(33))]), Err(BadForwarding));
        // Bytes: 4096 of all lines of one family together.
        let head = "for=203.0.113.9;ext=\"";
        let pad = |n: usize| format!("{head}{}\"", "x".repeat(n - head.len() - 1));
        assert_eq!(pad(4096).len(), 4096);
        assert_eq!(at(&[("forwarded", &pad(4096))]), Ok(Some(ip("203.0.113.9"))));
        assert_eq!(at(&[("forwarded", &pad(4097))]), Err(BadForwarding));
        assert_eq!(at(&[("forwarded", &pad(2048)), ("forwarded", &pad(2049))]), Err(BadForwarding));
        assert_eq!(at(&[("forwarded", &pad(4096)), ("x-forwarded-for", "203.0.113.9")]), Ok(Some(ip("203.0.113.9"))), "per family");
    }
}
