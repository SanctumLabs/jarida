use crate::inbound::http::responses::api_error::ApiError;
use actix_web::body::{EitherBody, MessageBody};
use actix_web::dev::{ServiceRequest, ServiceResponse};
use actix_web::http::header::{self, HeaderName};
use actix_web::middleware::Next;
use actix_web::{HttpRequest, ResponseError, web};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::num::{NonZeroU32, NonZeroUsize};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Caps how many sign-ups and resends one client may make in a period, so a script spraying
/// distinct addresses cannot create unlimited Accounts and emails. The per-address limit in the
/// domain cannot see that: every address is new.
///
/// A client is an IPv4 address, or an IPv6 `/64`: one IPv6 subscriber usually holds a whole
/// `/64`, so keying by full address would let one of them take a fresh budget per address and
/// fill the map. Each client gets a fixed window that starts at its first request and lasts
/// `period`; within it at most `requests` are allowed. A refused request learns how long until
/// its window ends. The answer says nothing about any Account, so it is given before any other
/// work.
///
/// The windows live in memory, so the limit is per server instance. Memory is bounded: at most
/// `max_clients` are tracked. When the map is full, expired windows are evicted, but only once
/// the earliest window can have ended, so a full map is not scanned on every request; when every
/// tracked window is still running a new client is refused (fail closed) and logged.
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
    source: ClientIpSource,
    state: Mutex<State>,
}

/// Where the client's IP is read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientIpSource {
    /// The TCP peer address only. Any forwarding header is ignored.
    Peer,
    /// The `X-Forwarded-For` entry `hops` from the right, as set by that many trusted proxies.
    XForwardedFor { hops: NonZeroUsize },
    /// The `for=` of the `Forwarded` element `hops` from the right, as set by that many trusted
    /// proxies.
    Forwarded { hops: NonZeroUsize },
}

#[derive(Debug, Default)]
struct State {
    clients: HashMap<IpAddr, Window>,
    /// No tracked window ends before this, so a scan for expired windows before it would find
    /// none. It may be earlier than the true earliest end (a window that restarted moves its
    /// end later), which costs only a scan that finds nothing.
    earliest_end: Option<Instant>,
    /// How many times the map was scanned for expired windows.
    scans: u64,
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

/// Middleware for the sign-up and resend routes: counts the request against the
/// [`SignUpIpLimit`] that [`ApiV1::scope`] registers, and answers `429` with `Retry-After` when
/// the client is over it, before the handler runs or the body is read.
///
/// [`ApiV1::scope`]: crate::inbound::http::api::ApiV1::scope
pub(crate) async fn limit_per_ip(
    request: ServiceRequest,
    next: Next<impl MessageBody>,
) -> Result<ServiceResponse<EitherBody<impl MessageBody>>, actix_web::Error> {
    let limit = request
        .app_data::<web::Data<SignUpIpLimit>>()
        .ok_or_else(|| {
            ApiError::InternalServerError("the sign-up limit is not configured".into())
        })?;
    if let Err(wait) = limit.check(request.request()) {
        tracing::info!(
            monotonic_counter.publisher_sign_up_ip_limited = 1_u64,
            "a client is over the sign-up limit per IP"
        );
        let refusal = ApiError::TooManyRequests {
            message: "too many sign-up requests from your network; try again later".to_string(),
            // Round up, so a client that waits exactly this long is allowed.
            retry_after_seconds: wait
                .as_millis()
                .div_ceil(1000)
                .try_into()
                .unwrap_or(u64::MAX),
        };
        // Answered here, as a response rather than an error, so the handler never runs.
        return Ok(request
            .into_response(refusal.error_response())
            .map_into_right_body());
    }
    Ok(next.call(request).await?.map_into_left_body())
}

/// The key a client is counted under: an IPv4 address (an IPv4-mapped IPv6 one included) in
/// full, an IPv6 address by its `/64`.
fn client_key(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(_) => ip,
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => IpAddr::V6(Ipv6Addr::from(u128::from(v6) & !u128::from(u64::MAX))),
        },
    }
}

impl SignUpIpLimit {
    /// At most `requests` per client in any window of `period`, tracking at most `max_clients`
    /// clients, whose IP is read as `source` says (see [`Self::client_ip`]).
    pub fn new(
        requests: NonZeroU32,
        period: Duration,
        max_clients: NonZeroUsize,
        source: ClientIpSource,
    ) -> Self {
        Self {
            requests,
            period,
            max_clients,
            source,
            state: Mutex::new(State::default()),
        }
    }

    /// Counts a request from the client of `request`: `Ok` if it is allowed, or how long the
    /// client must wait.
    pub(crate) fn check(&self, request: &HttpRequest) -> Result<(), Duration> {
        self.check_at(self.client_ip(request), Instant::now())
    }

    /// Counts a request from `client` at `now`.
    fn check_at(&self, client: IpAddr, now: Instant) -> Result<(), Duration> {
        let key = client_key(client);
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let period = self.period;
        let remaining =
            |window: &Window| period.saturating_sub(now.saturating_duration_since(window.started));
        if let Some(window) = state.clients.get_mut(&key) {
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
        if state.clients.len() >= self.max_clients.get() {
            // Nothing can have expired before the earliest end, so there is nothing to evict.
            if let Some(end) = state.earliest_end.filter(|end| *end > now) {
                return Err(Self::full(&state, end - now));
            }
            state.scans += 1;
            state
                .clients
                .retain(|_, window| now.saturating_duration_since(window.started) < period);
            state.earliest_end = state
                .clients
                .values()
                .map(|window| window.started + period)
                .min();
            if state.clients.len() >= self.max_clients.get() {
                let wait = state
                    .clients
                    .values()
                    .map(remaining)
                    .min()
                    .unwrap_or(period);
                return Err(Self::full(&state, wait));
            }
        }
        state.clients.insert(
            key,
            Window {
                started: now,
                count: 1,
            },
        );
        let end = now + period;
        state.earliest_end = Some(state.earliest_end.map_or(end, |earliest| earliest.min(end)));
        Ok(())
    }

    /// Logs that a new client was refused because every tracked window is running, and returns
    /// `wait`.
    fn full(state: &State, wait: Duration) -> Duration {
        tracing::warn!(
            monotonic_counter.publisher_sign_up_ip_limit_full = 1_u64,
            tracked = state.clients.len(),
            "the sign-up limit tracks as many clients as it may, so a new one was refused"
        );
        wait
    }

    /// The IP the limit counts `request` against: the TCP peer address, unless `source` names a
    /// header. Then it is the entry `hops` from the right of that header only: each trusted proxy
    /// appends the address it saw, so entries further left are whatever the client sent, and a
    /// header the proxies do not set is the client's own. A missing or malformed header, too few
    /// entries, or an entry that is not an IP (`unknown`, an obfuscated node) falls back to the
    /// peer address.
    pub(crate) fn client_ip(&self, request: &HttpRequest) -> IpAddr {
        let peer = request.peer_addr().map(|peer| peer.ip());
        let forwarded = match self.source {
            ClientIpSource::Peer => None,
            ClientIpSource::XForwardedFor { hops } => {
                nth_from_right(request, header::X_FORWARDED_FOR, hops, whole)
            }
            ClientIpSource::Forwarded { hops } => {
                nth_from_right(request, header::FORWARDED, hops, forwarded_for)
            }
        };
        forwarded.or(peer).unwrap_or(UNKNOWN_CLIENT)
    }

    /// How many clients have a window, expired or not.
    #[cfg(test)]
    pub(crate) fn tracked(&self) -> usize {
        self.lock().clients.len()
    }

    /// How many times the map was scanned for expired windows.
    #[cfg(test)]
    pub(crate) fn scans(&self) -> u64 {
        self.lock().scans
    }

    #[cfg(test)]
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The IP in the entry `hops` from the right of every `name` header line, read as one
/// comma-separated list; `node` picks the node out of an entry.
fn nth_from_right(
    request: &HttpRequest,
    name: HeaderName,
    hops: NonZeroUsize,
    node: fn(&str) -> Option<&str>,
) -> Option<IpAddr> {
    let mut entries = Vec::new();
    for value in request.headers().get_all(name) {
        entries.extend(value.to_str().ok()?.split(','));
    }
    let index = entries.len().checked_sub(hops.get())?;
    node(entries[index]).and_then(parse_node)
}

/// An `X-Forwarded-For` entry is the node itself.
fn whole(entry: &str) -> Option<&str> {
    Some(entry)
}

/// The `for=` node of a `Forwarded` element, if it has one.
fn forwarded_for(element: &str) -> Option<&str> {
    element
        .split(';')
        .filter_map(|pair| pair.split_once('='))
        .find(|(name, _)| name.trim().eq_ignore_ascii_case("for"))
        .map(|(_, node)| node)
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

    fn limit_with(requests: u32, max_clients: usize, source: ClientIpSource) -> SignUpIpLimit {
        SignUpIpLimit::new(
            NonZeroU32::new(requests).unwrap(),
            MINUTE,
            NonZeroUsize::new(max_clients).unwrap(),
            source,
        )
    }

    fn limit(requests: u32, max_clients: usize) -> SignUpIpLimit {
        limit_with(requests, max_clients, ClientIpSource::Peer)
    }

    fn hops(n: usize) -> NonZeroUsize {
        NonZeroUsize::new(n).unwrap()
    }

    fn ip(raw: &str) -> IpAddr {
        raw.parse().unwrap()
    }

    const PEER: &str = "203.0.113.9:5000";

    fn via_proxy(headers: &[(header::HeaderName, &str)]) -> actix_web::HttpRequest {
        let mut request = TestRequest::default().peer_addr(PEER.parse().unwrap());
        for (name, value) in headers {
            request = request.append_header((name.clone(), *value));
        }
        request.to_http_request()
    }

    #[test]
    fn a_client_is_refused_past_its_requests_until_the_window_ends() {
        let limit = limit(2, 10);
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
    fn ipv6_clients_in_one_64_share_a_budget_and_other_64s_do_not() {
        let limit = limit(1, 10);
        let start = Instant::now();

        assert_eq!(limit.check_at(ip("2001:db8:1:2::1"), start), Ok(()));
        assert_eq!(
            limit.check_at(ip("2001:db8:1:2:ffff:ffff:ffff:ffff"), start),
            Err(MINUTE)
        );
        assert_eq!(limit.check_at(ip("2001:db8:1:3::1"), start), Ok(()));
        assert_eq!(limit.tracked(), 2);
    }

    #[test]
    fn ipv4_clients_are_keyed_by_their_full_address_even_when_mapped() {
        let limit = limit(1, 10);
        let start = Instant::now();

        assert_eq!(limit.check_at(ip("192.0.2.1"), start), Ok(()));
        assert_eq!(limit.check_at(ip("192.0.2.2"), start), Ok(()));
        assert_eq!(limit.check_at(ip("::ffff:192.0.2.1"), start), Err(MINUTE));
    }

    #[test]
    fn a_full_map_evicts_expired_windows_for_a_new_client() {
        let limit = limit(5, 2);
        let start = Instant::now();
        limit.check_at(ip("192.0.2.1"), start).unwrap();
        limit
            .check_at(ip("192.0.2.2"), start + Duration::from_secs(30))
            .unwrap();

        // The first window has ended, so it makes room.
        assert_eq!(limit.check_at(ip("192.0.2.3"), start + MINUTE), Ok(()));
        assert_eq!(limit.tracked(), 2);
        assert_eq!(limit.scans(), 1);
    }

    #[test]
    fn a_full_map_of_running_windows_refuses_a_new_client_until_one_ends() {
        let limit = limit(5, 2);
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
    fn a_full_map_is_not_scanned_while_no_window_can_have_ended() {
        let limit = limit(5, 2);
        let start = Instant::now();
        limit.check_at(ip("192.0.2.1"), start).unwrap();
        limit.check_at(ip("192.0.2.2"), start).unwrap();

        for second in 1..30 {
            let at = start + Duration::from_secs(second);
            assert!(limit.check_at(ip("192.0.2.3"), at).is_err());
        }

        assert_eq!(limit.scans(), 0);
        // Once the earliest window ends, one scan makes room.
        assert_eq!(limit.check_at(ip("192.0.2.3"), start + MINUTE), Ok(()));
        assert_eq!(limit.scans(), 1);
    }

    #[test]
    fn the_peer_mode_ignores_both_headers() {
        let request = via_proxy(&[
            (header::X_FORWARDED_FOR, "198.51.100.1"),
            (header::FORWARDED, "for=198.51.100.2"),
        ]);

        assert_eq!(limit(1, 1).client_ip(&request), ip("203.0.113.9"));
    }

    #[test]
    fn a_forwarded_header_the_client_injects_is_ignored_when_the_proxy_sets_x_forwarded_for() {
        let limit = limit_with(1, 1, ClientIpSource::XForwardedFor { hops: hops(1) });
        let request = via_proxy(&[
            (header::FORWARDED, "for=192.0.2.200"),
            (header::X_FORWARDED_FOR, "10.0.0.1, 198.51.100.7"),
        ]);

        assert_eq!(limit.client_ip(&request), ip("198.51.100.7"));
    }

    #[test]
    fn the_client_is_the_entry_that_many_trusted_hops_from_the_right() {
        let xff = "192.0.2.66, 198.51.100.7, 10.0.0.2";
        let forwarded = r#"for=192.0.2.66, for="[2001:db8::7]:4711";proto=https, for=10.0.0.2"#;
        let cases = [
            (ClientIpSource::XForwardedFor { hops: hops(1) }, "10.0.0.2"),
            (
                ClientIpSource::XForwardedFor { hops: hops(2) },
                "198.51.100.7",
            ),
            (ClientIpSource::Forwarded { hops: hops(1) }, "10.0.0.2"),
            (ClientIpSource::Forwarded { hops: hops(2) }, "2001:db8::7"),
        ];
        for (source, client) in cases {
            let limit = limit_with(1, 1, source);
            let request = via_proxy(&[
                (header::X_FORWARDED_FOR, xff),
                (header::FORWARDED, forwarded),
            ]);
            assert_eq!(limit.client_ip(&request), ip(client), "{source:?}");
        }
    }

    #[test]
    fn entries_across_header_lines_count_as_one_list() {
        let limit = limit_with(1, 1, ClientIpSource::XForwardedFor { hops: hops(2) });
        let request = via_proxy(&[
            (header::X_FORWARDED_FOR, "192.0.2.66"),
            (header::X_FORWARDED_FOR, "198.51.100.7, 10.0.0.2"),
        ]);

        assert_eq!(limit.client_ip(&request), ip("198.51.100.7"));
    }

    #[test]
    fn an_unusable_or_missing_entry_falls_back_to_the_peer() {
        let cases = [
            (ClientIpSource::Forwarded { hops: hops(1) }, "for=unknown"),
            (ClientIpSource::Forwarded { hops: hops(1) }, "for=_hidden"),
            (ClientIpSource::Forwarded { hops: hops(1) }, "proto=https"),
            (ClientIpSource::XForwardedFor { hops: hops(1) }, "unknown"),
            (ClientIpSource::XForwardedFor { hops: hops(1) }, "not an ip"),
            // Fewer entries than trusted hops.
            (
                ClientIpSource::XForwardedFor { hops: hops(3) },
                "198.51.100.7",
            ),
        ];
        for (source, value) in cases {
            let limit = limit_with(1, 1, source);
            let name = match source {
                ClientIpSource::Forwarded { .. } => header::FORWARDED,
                _ => header::X_FORWARDED_FOR,
            };
            let request = via_proxy(&[(name, value)]);
            assert_eq!(limit.client_ip(&request), ip("203.0.113.9"), "{value}");
        }
        // No header at all.
        let limit = limit_with(1, 1, ClientIpSource::Forwarded { hops: hops(1) });
        assert_eq!(limit.client_ip(&via_proxy(&[])), ip("203.0.113.9"));
        assert_eq!(
            limit.client_ip(&TestRequest::default().to_http_request()),
            UNKNOWN_CLIENT
        );
    }
}
