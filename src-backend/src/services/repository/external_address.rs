//! 替外部程序下载时能连哪些地址。
//!
//! 看的是真正要连的地址，不看名字：名字能指到任何地方。每一步（头一次和每次跳转）都自己解析一次、逐个核对，
//! 再只连核对过的那几个，中间没有第二次解析，换不掉。

use super::*;
use reqwest::Url;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::sync::mpsc;

/// 一个地址算哪种。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Reach {
    Public,
    /// 局域网里的。只有请求直接给出时才连。
    Private,
    /// 这台电脑自己、链路本地、组播和保留的，一律不连。
    Refused,
}

/// 是在哪里要的这个网址：内网的地址不能由公网的网页指过去。
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct AskedFrom<'a> {
    /// 浏览器扩展要的，这时必须说出在哪个网页上。
    pub(super) browser: bool,
    pub(super) page: Option<&'a str>,
    pub(super) frame: Option<&'a str>,
}

impl AskedFrom<'_> {
    /// 能不能去内网的 `host` 取：给出的每个网页都要和它同一个主机，或者网址里写的就是内网的 IP。
    ///
    /// 网页是域名时不去解析它：域名指到哪由它的主人定，问两次可以得到两个答案，只能证明它自己那个主机。
    /// 一个网页都没给时，配过对的本机程序照它说的办，浏览器来的拒绝。
    pub(super) fn may_reach_private(
        &self,
        host: &str,
        rules: &AddressRules,
    ) -> Result<(), ExternalRequestError> {
        if self.browser && self.page.is_none() {
            return Err(private_refused());
        }
        let allowed = [self.page, self.frame].into_iter().flatten().all(|page| {
            Url::parse(page).is_ok_and(|page| {
                matches!(page.scheme(), "http" | "https")
                    && (page.host_str() == Some(host) || rules.is_private_literal(&page))
            })
        });
        allowed.then_some(()).ok_or_else(private_refused)
    }
}

/// 核对地址用的规矩。
#[derive(Clone, Copy, Debug)]
pub(super) struct AddressRules {
    /// 测试里的下载源都在本机，把回环当局域网。
    pub(super) loopback_is_private: bool,
}

impl Default for AddressRules {
    fn default() -> Self {
        Self {
            loopback_is_private: cfg!(test),
        }
    }
}

/// 一步要连的地方。
#[derive(Debug)]
pub(super) struct Route {
    /// 核对过、可以连的地址。空的是本机解析不到，只有代理能走通。
    pub(super) addresses: Vec<SocketAddr>,
    pub(super) private: bool,
}

fn reach_v4(address: Ipv4Addr) -> Reach {
    let [a, b, c, _] = address.octets();
    match (a, b, c) {
        // 169.254 里还有云主机的元数据服务，192.0.0 是协议专用的。
        (0 | 127, ..) | (169, 254, _) | (192, 0, 0) | (224..=255, ..) => Reach::Refused,
        (10, ..) | (172, 16..=31, _) | (192, 168, _) | (100, 64..=127, _) => Reach::Private,
        // 198.18/15 是代理软件给公网名字临时编的地址，当公网。
        _ => Reach::Public,
    }
}

/// 里面包着 IPv4 地址的 IPv6 地址，包的是哪个。
fn embedded_v4(address: Ipv6Addr) -> Option<Ipv4Addr> {
    let part = address.segments();
    let v4 = |high: u16, low: u16| {
        let ([a, b], [c, d]) = (high.to_be_bytes(), low.to_be_bytes());
        Ipv4Addr::new(a, b, c, d)
    };
    match part {
        // 映射（::ffff:0:0/96）、转换（::ffff:0:0:0/96）、兼容（::/96）。
        [0, 0, 0, 0, 0, 0xffff, high, low]
        | [0, 0, 0, 0, 0xffff, 0, high, low]
        | [0, 0, 0, 0, 0, 0, high, low]
        // NAT64，公用的和本地的前缀。
        | [0x64, 0xff9b, 0, 0, 0, 0, high, low]
        | [0x64, 0xff9b, 1, _, _, _, high, low]
        // 6to4。
        | [0x2002, high, low, ..] => Some(v4(high, low)),
        _ => None,
    }
}

fn reach_v6(address: Ipv6Addr) -> Reach {
    if let Some(inner) = embedded_v4(address) {
        return reach_v4(inner);
    }
    match address.segments() {
        // 链路本地、组播、丢弃前缀、Teredo（里面的地址是打乱的）。
        [0xfe80..=0xfebf, ..] | [0xff00..=0xffff, ..] | [0x100, 0, 0, 0, ..] | [0x2001, 0, ..] => {
            Reach::Refused
        }
        // 局域网专用的，和早就不用了的站点本地。
        [0xfc00..=0xfdff, ..] | [0xfec0..=0xfeff, ..] => Reach::Private,
        _ => Reach::Public,
    }
}

pub(super) fn reach(address: IpAddr) -> Reach {
    match address {
        IpAddr::V4(address) => reach_v4(address),
        IpAddr::V6(address) => reach_v6(address),
    }
}

impl AddressRules {
    fn reach(&self, address: IpAddr) -> Reach {
        let address = address.to_canonical();
        match address.is_loopback() && self.loopback_is_private {
            true => Reach::Private,
            false => reach(address),
        }
    }

    /// 网址里直接写着内网的 IP。
    fn is_private_literal(&self, url: &Url) -> bool {
        let host = url.host_str().unwrap_or_default();
        let address = host.trim_matches(['[', ']']).parse::<IpAddr>();
        address.is_ok_and(|address| self.reach(address) == Reach::Private)
    }

    /// 从一个名字解析出的地址里挑能连的。`from_public` 是前面已经到过公网，这时不许再进局域网。
    ///
    /// 有公网地址就只连公网的：同一个名字既指公网又指局域网，多半是想绕进来。
    pub(super) fn route(
        &self,
        found: &[SocketAddr],
        from_public: bool,
    ) -> Result<Route, ExternalRequestError> {
        let of = |wanted| {
            let same = |one: &&SocketAddr| self.reach(one.ip()) == wanted;
            found.iter().filter(same).copied().collect::<Vec<_>>()
        };
        let public = of(Reach::Public);
        if !public.is_empty() || found.is_empty() {
            return Ok(Route {
                addresses: public,
                private: false,
            });
        }
        let private = of(Reach::Private);
        if from_public || private.is_empty() {
            return Err(refused());
        }
        Ok(Route {
            addresses: private,
            private: true,
        })
    }
}

fn refused() -> ExternalRequestError {
    ExternalRequestError {
        code: "addressRefused",
        message: "the address leads to this computer or into a private network".to_string(),
        retryable: false,
    }
}

fn private_refused() -> ExternalRequestError {
    ExternalRequestError {
        code: "privateAddressRefused",
        message:
            "the address is in a private network and the page asking for it is on another host"
                .to_string(),
        retryable: false,
    }
}

/// 解析网址里的主机，最多等 `limit`。解析不到返回空的，不当错：有代理时由代理去找。
pub(super) fn resolve(
    host: &str,
    port: u16,
    limit: Duration,
) -> Result<Vec<SocketAddr>, ExternalRequestError> {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(address) = bare.parse::<IpAddr>() {
        return Ok(vec![SocketAddr::new(address, port)]);
    }
    // 系统的解析没有时限，放到旁边的线程上，等不到就不等了。
    let (send, receive) = mpsc::channel();
    let name = host.to_string();
    let spawned = thread::Builder::new()
        .name("external-resolve".to_string())
        .spawn(move || {
            let found = (name.as_str(), port).to_socket_addrs();
            // 等的那一头可能已经走了。
            let _ = send.send(found.map(Iterator::collect::<Vec<_>>));
        });
    let retry = |message| ExternalRequestError {
        code: "downloadFailed",
        message,
        retryable: true,
    };
    if let Err(error) = spawned {
        return Err(retry(format!("cannot resolve {host}: {error}")));
    }
    match receive.recv_timeout(limit) {
        Ok(found) => Ok(found.unwrap_or_default()),
        Err(_) => Err(retry(format!("resolving {host} took too long"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULES: AddressRules = AddressRules {
        loopback_is_private: false,
    };

    fn at(addresses: &[&str]) -> Vec<SocketAddr> {
        let parse = |one: &&str| SocketAddr::new(one.parse().expect("address"), 80);
        addresses.iter().map(parse).collect()
    }

    #[test]
    fn every_way_to_write_an_address_is_judged_by_where_it_leads() {
        for (wanted, addresses) in [
            (
                Reach::Refused,
                &[
                    "127.0.0.1",
                    "127.9.9.9",
                    "0.0.0.0",
                    "169.254.169.254",
                    "224.0.0.1",
                    "255.255.255.255",
                    "::",
                    "::1",
                    "fe80::1",
                    "ff02::1",
                    "::ffff:127.0.0.1",
                    "::127.0.0.1",
                    "64:ff9b::7f00:1",
                    "2002:7f00:1::",
                    "::ffff:169.254.169.254",
                    "2001:0:1::1",
                ][..],
            ),
            (
                Reach::Private,
                &[
                    "10.0.0.1",
                    "172.16.0.1",
                    "172.31.255.1",
                    "192.168.1.5",
                    "100.64.0.1",
                    "fd00::1",
                    "::ffff:192.168.1.5",
                    "2002:c0a8:105::",
                ],
            ),
            (
                Reach::Public,
                &[
                    "1.1.1.1",
                    "172.32.0.1",
                    "100.128.0.1",
                    "198.18.0.7",
                    "2606:4700::1111",
                    "::ffff:1.1.1.1",
                ],
            ),
        ] {
            for address in addresses {
                assert_eq!(
                    reach(address.parse().expect("address")),
                    wanted,
                    "{address}"
                );
            }
        }
    }

    #[test]
    fn a_private_address_is_reached_only_when_given_directly() {
        let nas = at(&["192.168.1.5"]);
        let route = RULES.route(&nas, false).expect("the request leads there");
        assert!(route.private && route.addresses == nas);
        let refused = RULES.route(&nas, true).expect_err("from the public side");
        assert_eq!((refused.code, refused.retryable), ("addressRefused", false));
        assert!(RULES.route(&at(&["127.0.0.1"]), false).is_err());
        // 混着的只连公网那几个。
        let mixed = at(&["127.0.0.1", "10.0.0.1", "1.1.1.1"]);
        let route = RULES.route(&mixed, false).expect("public part");
        assert!(!route.private && route.addresses == at(&["1.1.1.1"]));
        // 本机解析不到的留给代理。
        assert!(RULES.route(&[], true).expect("proxy").addresses.is_empty());
    }

    #[test]
    fn a_name_for_this_computer_is_seen_through() {
        let limit = Duration::from_secs(5);
        for host in ["localhost", "127.0.0.1", "[::1]"] {
            let found = resolve(host, 80, limit).expect("resolved");
            assert!(!found.is_empty(), "{host}");
            assert!(RULES.route(&found, false).is_err(), "{host}");
        }
    }

    /// 公网的网页不能把人指进内网，网页自己也在内网的可以。
    #[test]
    fn a_public_page_cannot_lead_into_the_private_network() {
        let nas = "192.168.1.5";
        let asked = |browser, page, frame| {
            let from = AskedFrom {
                browser,
                page,
                frame,
            };
            let answer = from.may_reach_private(nas, &RULES);
            answer.map_err(|error| error.code)
        };
        let refused = Err("privateAddressRefused");
        let public = Some("https://1.1.1.1/page");
        let same = Some("http://192.168.1.5:8080/photos");
        let near = Some("http://10.0.0.2/");
        let near_v6 = Some("https://[fd00::2]/");
        assert_eq!(asked(false, None, None), Ok(()), "本机程序直接给的");
        assert_eq!(asked(true, None, None), refused);
        assert_eq!(asked(true, None, same), refused);
        for browser in [true, false] {
            assert_eq!(asked(browser, public, None), refused);
            assert_eq!(asked(browser, same, None), Ok(()));
            assert_eq!(asked(browser, near, near_v6), Ok(()));
            // 内网的框架嵌在公网网页里，和反过来，都不行。
            assert_eq!(asked(browser, public, same), refused);
            assert_eq!(asked(browser, same, public), refused);
            for page in [
                "",
                "about:srcdoc",
                "file:///a.html",
                "http://127.0.0.1/",
                // 域名不算，解析到哪都不算。
                "http://nas.local/",
                "http://192.168.1.5.example.com/",
            ] {
                assert_eq!(asked(browser, Some(page), None), refused, "{page}");
            }
        }
        let by_name = AskedFrom {
            browser: true,
            page: Some("http://nas.local:5000/photos"),
            frame: None,
        };
        assert!(by_name.may_reach_private("nas.local", &RULES).is_ok());
        assert!(by_name.may_reach_private("other.local", &RULES).is_err());
    }
}
