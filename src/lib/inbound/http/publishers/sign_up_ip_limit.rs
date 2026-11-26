use actix_web::HttpRequest;
use actix_web::http::header;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::num::{NonZeroU32, NonZeroUsize};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Caps how many sign-ups and resends one client IP may make in a period, so a script spraying
/// distinct addresses cannot create unlimited Accounts and emails. The per-address limit in the
/// domain cannot see that: every address is new.
///
/// Each client gets a fixed window that starts at its first request and lasts `period`; within
/// it at most `requests` are allowed. A refused request learns how long until its window ends.
/// The answer says nothing about any Account, so it is given before any service work.
///
/// The windows live in memory, so the limit is per server instance. Memory is bounded: once
/// `max_clients` are tracked, expired windows are evicted, and when every tracked window is
/// still running a new client is refused (fail closed) and logged.
///
/// Sign-up and resend share one limit. [`ApiV1::scope`] registers it as app data, built once in
/// the composition root, so every worker shares the same windows.
///
/// [`ApiV1::scope`]: crate::inbound::http::api::ApiV1::scope
#[derive(Debug)]
pub struct SignUpIpLimit {
    requests: NonZeroU32,
    period: Duration,
    max_clients: NonZeroUsize,
    trust_forwarded_for: bool,
    clients: Mutex<HashMap<IpAddr, Window>>,
}

/// One client's current window.
#[derive(Debug, Clone, Copy)]
struct Window {
    started: Instant,
    count: u32,
}

/// The bucket of a request whose peer address is unknown (a Unix socket, say): such requests
/// share one window rather than escape the limit.
const UNKNOWN_CLIENT: IpAddr = IpAddr::V4(Ipv4Addr::UNSPECIFIED);

impl SignUpIpLimit {
    /// At most `requests` per client IP in any window of `period`, tracking at most
    /// `max_clients` clients. With `trust_forwarded_for`, the client IP is read from the
    /// `Forwarded` or `X-Forwarded-For` header the reverse proxy in front of the server sets
    /// (see [`Self::client_ip`]).
    pub fn new(
        requests: NonZeroU32,
        period: Duration,
        max_clients: NonZeroUsize,
        trust_forwarded_for: bool,
    ) -> Self {
        Self {
            requests,
            period,
            max_clients,
            trust_forwarded_for,
            clients: Mutex::new(HashMap::new()),
        }
    }

    /// Counts a request from the client of `request`: `Ok` if it is allowed, or how long the
    /// client must wait.
    pub(crate) fn check(&self, request: &HttpRequest) -> Result<(), Duration> {
        self.check_at(self.client_ip(request), Instant::now())
    }

    /// Counts a request from `client` at `now`.
    fn check_at(&self, client: IpAddr, now: Instant) -> Result<(), Duration> {
        let mut clients = self.clients.lock().unwrap_or_else(PoisonError::into_inner);
        let period = self.period;
        let remaining =
            |window: &Window| period.saturating_sub(now.saturating_duration_since(window.started));
        if let Some(window) = clients.get_mut(&client) {
            if now.saturating_duration_since(window.started) >= period {
                *window = Window {
                    started: now,
                    count: 1,
                };
                return Ok(());
            }
            if window.count >= self.requests.get() {
                return Err(remaining(window));
            }
            window.count += 1;
            return Ok(());
        }
        if clients.len() >= self.max_clients.get() {
            clients.retain(|_, window| now.saturating_duration_since(window.started) < period);
            if clients.len() >= self.max_clients.get() {
                tracing::warn!(
                    monotonic_counter.publisher_sign_up_ip_limit_full = 1_u64,
                    tracked = clients.len(),
                    "the sign-up limit tracks as many clients as it may, so a new one was refused"
                );
                let wait = clients.values().map(remaining).min().unwrap_or(period);
                return Err(wait);
            }
        }
        clients.insert(
            client,
            Window {
                started: now,
                count: 1,
            },
        );
        Ok(())
    }

    /// The IP the limit counts `request` against: the TCP peer address, or, when
    /// `trust_forwarded_for` is set, the right-most `for=` of the last `Forwarded` element, else
    /// the right-most `X-Forwarded-For` entry. The reverse proxy appends the address it saw, so
    /// the right-most hop is the one a client cannot forge; the left-most is whatever the client
    /// sent. A missing or unparseable header falls back to the peer address.
    pub(crate) fn client_ip(&self, request: &HttpRequest) -> IpAddr {
        let peer = request.peer_addr().map(|peer| peer.ip());
        let forwarded = self
            .trust_forwarded_for
            .then(|| forwarded_client(request))
            .flatten();
        forwarded.or(peer).unwrap_or(UNKNOWN_CLIENT)
    }

    /// How many clients have a window, expired or not.
    #[cfg(test)]
    pub(crate) fn tracked(&self) -> usize {
        self.clients
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }
}

/// The right-most hop the headers name: `Forwarded` (RFC 7239) wins over `X-Forwarded-For`.
fn forwarded_client(request: &HttpRequest) -> Option<IpAddr> {
    let headers = request.headers();
    let last_forwarded = headers
        .get_all(header::FORWARDED)
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .next_back();
    if let Some(element) = last_forwarded {
        return element
            .split(';')
            .filter_map(|pair| pair.split_once('='))
            .find(|(name, _)| name.trim().eq_ignore_ascii_case("for"))
            .and_then(|(_, node)| parse_node(node));
    }
    headers
        .get_all(header::X_FORWARDED_FOR)
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .next_back()
        .and_then(parse_node)
}

/// An IP from a forwarded node: `192.0.2.1`, `192.0.2.1:80`, `2001:db8::1`, or
/// `"[2001:db8::1]:4711"`. Obfuscated and `unknown` nodes are not IPs.
fn parse_node(node: &str) -> Option<IpAddr> {
    let node = node.trim().trim_matches('"');
    if let Ok(ip) = node.parse::<IpAddr>() {
        return Some(ip);
    }
    if let Ok(socket) = node.parse::<SocketAddr>() {
        return Some(socket.ip());
    }
    node.strip_prefix('[')
        .and_then(|rest| rest.split(']').next())
        .and_then(|ip| ip.parse().ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use actix_web::test::TestRequest;

    const MINUTE: Duration = Duration::from_secs(60);

    fn limit(requests: u32, max_clients: usize, trust_forwarded_for: bool) -> SignUpIpLimit {
        SignUpIpLimit::new(
            NonZeroU32::new(requests).unwrap(),
            MINUTE,
            NonZeroUsize::new(max_clients).unwrap(),
            trust_forwarded_for,
        )
    }

    fn ip(raw: &str) -> IpAddr {
        raw.parse().unwrap()
    }

    #[test]
    fn a_client_is_refused_past_its_requests_until_the_window_ends() {
        let limit = limit(2, 10, false);
        let start = Instant::now();

        assert_eq!(limit.check_at(ip("192.0.2.1"), start), Ok(()));
        assert_eq!(limit.check_at(ip("192.0.2.1"), start), Ok(()));
        assert_eq!(
            limit.check_at(ip("192.0.2.1"), start + Duration::from_secs(15)),
            Err(Duration::from_secs(45))
        );
        // Another client has its own window.
        assert_eq!(limit.check_at(ip("192.0.2.2"), start), Ok(()));
        // A new window starts once the old one ends.
        assert_eq!(limit.check_at(ip("192.0.2.1"), start + MINUTE), Ok(()));
    }

    #[test]
    fn a_full_map_evicts_expired_windows_for_a_new_client() {
        let limit = limit(5, 2, false);
        let start = Instant::now();
        limit.check_at(ip("192.0.2.1"), start).unwrap();
        limit
            .check_at(ip("192.0.2.2"), start + Duration::from_secs(30))
            .unwrap();

        // The first window has ended, so it makes room.
        assert_eq!(limit.check_at(ip("192.0.2.3"), start + MINUTE), Ok(()));
        assert_eq!(limit.tracked(), 2);
    }

    #[test]
    fn a_full_map_of_running_windows_refuses_a_new_client_until_one_ends() {
        let limit = limit(5, 2, false);
        let start = Instant::now();
        limit.check_at(ip("192.0.2.1"), start).unwrap();
        limit
            .check_at(ip("192.0.2.2"), start + Duration::from_secs(30))
            .unwrap();

        let refused = limit.check_at(ip("192.0.2.3"), start + Duration::from_secs(40));

        assert_eq!(refused, Err(Duration::from_secs(20)));
        assert_eq!(limit.tracked(), 2);
        // Tracked clients keep their windows.
        assert_eq!(
            limit.check_at(ip("192.0.2.1"), start + Duration::from_secs(40)),
            Ok(())
        );
    }

    #[test]
    fn the_peer_address_is_the_client_unless_forwarded_headers_are_trusted() {
        let request = TestRequest::default()
            .peer_addr("203.0.113.9:5000".parse().unwrap())
            .insert_header((header::X_FORWARDED_FOR, "198.51.100.1"))
            .to_http_request();

        assert_eq!(limit(1, 1, false).client_ip(&request), ip("203.0.113.9"));
        assert_eq!(limit(1, 1, true).client_ip(&request), ip("198.51.100.1"));
    }

    #[test]
    fn the_right_most_forwarded_hop_is_the_client_not_the_spoofable_left_most() {
        let limit = limit(1, 1, true);
        let peer: SocketAddr = "203.0.113.9:5000".parse().unwrap();
        let cases = [
            (
                header::X_FORWARDED_FOR,
                "10.0.0.1, 198.51.100.7",
                "198.51.100.7",
            ),
            (
                header::FORWARDED,
                "for=10.0.0.1, for=198.51.100.7;proto=https",
                "198.51.100.7",
            ),
            (
                header::FORWARDED,
                r#"for=10.0.0.1, For="[2001:db8::7]:4711""#,
                "2001:db8::7",
            ),
            (header::X_FORWARDED_FOR, "198.51.100.7:443", "198.51.100.7"),
        ];
        for (name, value, client) in cases {
            let request = TestRequest::default()
                .peer_addr(peer)
                .insert_header((name.clone(), value))
                .to_http_request();
            assert_eq!(limit.client_ip(&request), ip(client), "{name}: {value}");
        }
    }

    #[test]
    fn forwarded_wins_over_x_forwarded_for_and_its_last_line_counts() {
        let limit = limit(1, 1, true);
        let request = TestRequest::default()
            .peer_addr("203.0.113.9:5000".parse().unwrap())
            .append_header((header::X_FORWARDED_FOR, "198.51.100.1"))
            .append_header((header::FORWARDED, "for=10.0.0.1"))
            .append_header((header::FORWARDED, "for=198.51.100.2"))
            .to_http_request();

        assert_eq!(limit.client_ip(&request), ip("198.51.100.2"));
    }

    #[test]
    fn an_unusable_forwarded_header_falls_back_to_the_peer() {
        let limit = limit(1, 1, true);
        for value in ["unknown", "for=_hidden", "not an ip", "for=unknown"] {
            let request = TestRequest::default()
                .peer_addr("203.0.113.9:5000".parse().unwrap())
                .insert_header((header::FORWARDED, value))
                .to_http_request();
            assert_eq!(limit.client_ip(&request), ip("203.0.113.9"), "{value}");
        }
        let request = TestRequest::default().to_http_request();
        assert_eq!(limit.client_ip(&request), UNKNOWN_CLIENT);
    }
}
