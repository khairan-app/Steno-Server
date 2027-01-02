//! What a sign-in leaves waiting, all of it in memory and bounded, and the rates by client address.
//! A restart loses it, which only means signing in again. The time is always the caller's.

use std::collections::{HashMap, VecDeque};
use std::hash::Hash;
use std::net::{IpAddr, Ipv6Addr};
use std::time::{Duration, SystemTime};

const TRIP_LASTS: Duration = Duration::from_secs(10 * 60);
const CODE_LASTS: Duration = Duration::from_secs(60);
const WINDOW: Duration = Duration::from_secs(60);
const MOST_TRIPS: usize = 8192;
/// Unfinished trips of one address. Many people may share one, behind the company's gateway.
const TRIPS_OF_ONE: usize = 2048;
const MOST_CODES: usize = 1024;
const CODES_OF_ONE: usize = 5;
/// As long as the app waits for the browser to come back.
pub(super) const CONSENT_LASTS: Duration = Duration::from_secs(5 * 60);
/// How long the browser that pressed is given the same answer again: the time of a double click.
const PRESSED_AGAIN: Duration = Duration::from_secs(2);
const MOST_CONSENTS: usize = 1024;
const CONSENTS_OF_ONE: usize = 5;
const MOST_RATED: usize = 10_000;

/// Whether something made at `since` is still good. A clock that went back says no.
fn fresh(since: SystemTime, now: SystemTime, lasts: Duration) -> bool {
    now.duration_since(since).is_ok_and(|age| age < lasts)
}

struct Waiting<T> {
    from: IpAddr,
    since: SystemTime,
    /// The order of arrival: many arrive within one tick of the clock.
    number: u64,
    trip: T,
}

/// The trips to the provider that have not come back.
pub(super) struct Trips<T> {
    waiting: HashMap<String, Waiting<T>>,
    arrived: u64,
}

impl<T> Default for Trips<T> {
    fn default() -> Self {
        Self { waiting: HashMap::new(), arrived: 0 }
    }
}

/// The range an address is taken from: whoever has one /64 easily has thousands of its /48.
fn network(address: IpAddr) -> IpAddr {
    masked(address, 24, 48)
}

fn masked(address: IpAddr, v4: u32, v6: u32) -> IpAddr {
    match address {
        IpAddr::V4(a) => IpAddr::V4((a.to_bits() & u32::MAX.checked_shl(32 - v4).unwrap_or(0)).into()),
        IpAddr::V6(a) => IpAddr::V6(Ipv6Addr::from_bits(a.to_bits() & u128::MAX.checked_shl(128 - v6).unwrap_or(0))),
    }
}

impl<T> Trips<T> {
    /// Keeps a trip under its state. When there is no room, the one that goes is, in this order:
    /// the oldest of this address if it has its share already, otherwise the oldest of the network
    /// that holds the most. A stranger who floods therefore pushes out their own.
    pub(super) fn keep(&mut self, state: String, from: IpAddr, now: SystemTime, trip: T) {
        self.waiting.retain(|_, w| fresh(w.since, now, TRIP_LASTS));
        let theirs = self.waiting.values().filter(|w| w.from == from).count();
        if theirs >= TRIPS_OF_ONE {
            self.drop_oldest(|w| w.from == from);
        } else if self.waiting.len() >= MOST_TRIPS {
            let mut held: HashMap<IpAddr, usize> = HashMap::new();
            for w in self.waiting.values() {
                *held.entry(network(w.from)).or_default() += 1;
            }
            let most = held.values().copied().max().unwrap_or_default();
            self.drop_oldest(|w| held.get(&network(w.from)) == Some(&most));
        }
        self.arrived += 1;
        self.waiting.insert(state, Waiting { from, since: now, number: self.arrived, trip });
    }

    fn drop_oldest(&mut self, among: impl Fn(&Waiting<T>) -> bool) {
        let oldest = self.waiting.iter().filter(|(_, w)| among(w)).min_by_key(|(_, w)| w.number);
        if let Some(state) = oldest.map(|(state, _)| state.clone()) {
            self.waiting.remove(&state);
        }
    }

    /// Takes the trip of this state, if it is still good and `may` says it is the caller's. Refused,
    /// it stays for whoever it belongs to.
    pub(super) fn take(&mut self, state: &str, now: SystemTime, may: impl FnOnce(&T) -> bool) -> Option<T> {
        let w = self.waiting.get(state)?;
        if !fresh(w.since, now, TRIP_LASTS) || !may(&w.trip) {
            return None;
        }
        self.waiting.remove(state).map(|w| w.trip)
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.waiting.len()
    }
}

/// What presenting a code finds.
pub(super) enum Presented<G, D> {
    Unknown,
    /// The first use: what the code stands for. It is spent from now on.
    Fresh(G),
    /// A second use, with what the first one gave if it is done.
    Again(Option<D>),
}

enum Use<G, D> {
    Unused(G),
    Spent { gave: Option<D>, again: bool },
}

struct Code<G, D> {
    owner: String,
    since: SystemTime,
    number: u64,
    state: Use<G, D>,
}

/// The server's own codes, by their SHA-256.
pub(super) struct Codes<G, D> {
    codes: HashMap<[u8; 32], Code<G, D>>,
    arrived: u64,
}

impl<G, D> Default for Codes<G, D> {
    fn default() -> Self {
        Self { codes: HashMap::new(), arrived: 0 }
    }
}

impl<G, D: Copy> Codes<G, D> {
    pub(super) fn keep(&mut self, hash: [u8; 32], owner: String, now: SystemTime, grant: G) {
        self.codes.retain(|_, c| fresh(c.since, now, CODE_LASTS));
        let theirs = self.codes.values().filter(|c| c.owner == owner).count();
        let full = theirs >= CODES_OF_ONE;
        if full || self.codes.len() >= MOST_CODES {
            let among = self.codes.iter().filter(|(_, c)| !full || c.owner == owner);
            if let Some(oldest) = among.min_by_key(|(_, c)| c.number).map(|(hash, _)| *hash) {
                self.codes.remove(&oldest);
            }
        }
        self.arrived += 1;
        self.codes.insert(hash, Code { owner, since: now, number: self.arrived, state: Use::Unused(grant) });
    }

    pub(super) fn present(&mut self, hash: &[u8; 32], now: SystemTime) -> Presented<G, D> {
        let Some(code) = self.codes.get_mut(hash).filter(|c| fresh(c.since, now, CODE_LASTS)) else {
            return Presented::Unknown;
        };
        match std::mem::replace(&mut code.state, Use::Spent { gave: None, again: false }) {
            Use::Unused(grant) => Presented::Fresh(grant),
            Use::Spent { gave, .. } => {
                code.state = Use::Spent { gave, again: true };
                Presented::Again(gave)
            }
        }
    }

    /// Notes what the first use gave. `true` when the code came a second time meanwhile: what it
    /// gave is then to be revoked.
    pub(super) fn gave(&mut self, hash: &[u8; 32], what: D) -> bool {
        let Some(Code { state: Use::Spent { gave, again }, .. }) = self.codes.get_mut(hash) else { return false };
        *gave = Some(what);
        *again
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.codes.len()
    }
}

struct Consent<T> {
    owner: String,
    since: SystemTime,
    number: u64,
    what: T,
}

/// The sign-ins that wait for the person's press, by the SHA-256 of the value their form holds.
pub(super) struct Consents<T> {
    waiting: HashMap<[u8; 32], Consent<T>>,
    arrived: u64,
}

impl<T> Default for Consents<T> {
    fn default() -> Self {
        Self { waiting: HashMap::new(), arrived: 0 }
    }
}

impl<T> Consents<T> {
    /// When there is no room, the oldest of this person goes if they have their share already,
    /// otherwise the oldest of all.
    pub(super) fn keep(&mut self, hash: [u8; 32], owner: String, now: SystemTime, what: T) {
        self.waiting.retain(|_, c| fresh(c.since, now, CONSENT_LASTS));
        let theirs = self.waiting.values().filter(|c| c.owner == owner).count();
        let full = theirs >= CONSENTS_OF_ONE;
        if full || self.waiting.len() >= MOST_CONSENTS {
            let among = self.waiting.iter().filter(|(_, c)| !full || c.owner == owner);
            if let Some(oldest) = among.min_by_key(|(_, c)| c.number).map(|(hash, _)| *hash) {
                self.waiting.remove(&oldest);
            }
        }
        self.arrived += 1;
        self.waiting.insert(hash, Consent { owner, since: now, number: self.arrived, what });
    }

    /// What waits under this value, if it is still good.
    pub(super) fn show(&self, hash: &[u8; 32], now: SystemTime) -> Option<&T> {
        self.waiting.get(hash).filter(|c| fresh(c.since, now, CONSENT_LASTS)).map(|c| &c.what)
    }

    /// Takes what waits under this value, if it is still good and `may` says it is the caller's.
    /// Refused, it stays for whoever it belongs to.
    pub(super) fn take(&mut self, hash: &[u8; 32], now: SystemTime, may: impl FnOnce(&T) -> bool) -> Option<T> {
        if !self.show(hash, now).is_some_and(may) {
            return None;
        }
        self.waiting.remove(hash).map(|c| c.what)
    }
}

struct Answer<K> {
    press: K,
    since: SystemTime,
    location: String,
}

/// Where the last presses sent their browsers. A double click sends the form twice, and Firefox then
/// drops the first answer for the second.
pub(super) struct Answers<K> {
    last: VecDeque<Answer<K>>,
}

impl<K> Default for Answers<K> {
    fn default() -> Self {
        Self { last: VecDeque::new() }
    }
}

impl<K: PartialEq> Answers<K> {
    pub(super) fn keep(&mut self, press: K, now: SystemTime, location: String) {
        self.last.retain(|a| fresh(a.since, now, PRESSED_AGAIN));
        if self.last.len() >= MOST_CONSENTS {
            self.last.pop_front();
        }
        self.last.push_back(Answer { press, since: now, location });
    }

    pub(super) fn again(&self, press: &K, now: SystemTime) -> Option<&str> {
        self.last.iter().find(|a| a.press == *press && fresh(a.since, now, PRESSED_AGAIN)).map(|a| a.location.as_str())
    }
}

/// At most so many of something in a window of time, for each client address or other key.
pub(crate) struct Rate<K = IpAddr> {
    most: u32,
    window: Duration,
    /// When its window began, how many it did, and whether it was told that this is too many.
    seen: HashMap<K, (SystemTime, u32, bool)>,
}

impl<K: Copy + Eq + Hash> Rate<K> {
    /// So many a minute.
    pub(crate) fn new(most: u32) -> Self {
        Self::per(WINDOW, most)
    }

    pub(crate) fn per(window: Duration, most: u32) -> Self {
        Self { most, window, seen: HashMap::new() }
    }

    /// The seconds to wait, when this client has had its share.
    pub(crate) fn over(&self, client: K, now: SystemTime) -> Option<u64> {
        let &(start, count, _) = self.seen.get(&client)?;
        let age = now.duration_since(start).ok().filter(|age| *age < self.window)?;
        (count >= self.most).then(|| (self.window - age).as_secs().max(1))
    }

    pub(crate) fn count(&mut self, client: K, now: SystemTime) {
        self.add(client, 1, now);
    }

    /// Counts `n` at once, of what is measured and not counted one by one.
    pub(crate) fn add(&mut self, client: K, n: u32, now: SystemTime) {
        if !self.seen.contains_key(&client) && self.seen.len() >= MOST_RATED {
            let window = self.window;
            self.seen.retain(|_, (start, ..)| fresh(*start, now, window));
            if self.seen.len() >= MOST_RATED {
                let oldest = self.seen.iter().min_by_key(|(_, (start, ..))| *start).map(|(client, _)| *client);
                oldest.map(|client| self.seen.remove(&client));
            }
        }
        let seen = self.seen.entry(client).or_insert((now, 0, false));
        if !fresh(seen.0, now, self.window) {
            *seen = (now, 0, false);
        }
        seen.1 = seen.1.saturating_add(n);
    }

    /// Notes that this client is told it is over. `true` the first time in its window.
    pub(crate) fn tell(&mut self, client: K) -> bool {
        self.seen.get_mut(&client).is_some_and(|seen| !std::mem::replace(&mut seen.2, true))
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.seen.len()
    }
}

/// Whether this address is one of the declared proxies.
pub(crate) fn declared(address: IpAddr, proxies: &[IpAddr]) -> bool {
    let address = address.to_canonical();
    proxies.iter().any(|proxy| proxy.to_canonical() == address)
}

/// Who a request is from, as the rates count them: an IPv4 address, or the /64 of an IPv6 one.
/// `forwarded` is what the `X-Forwarded-For` headers hold; it is believed only when the peer is one
/// of the declared proxies, and then from the right, up to the first address that is not one.
pub(super) fn client<'a>(peer: IpAddr, forwarded: impl DoubleEndedIterator<Item = &'a str>, proxies: &[IpAddr]) -> IpAddr {
    let is_proxy = |a: IpAddr| declared(a, proxies);
    let peer = peer.to_canonical();
    let mut from = peer;
    if is_proxy(peer) {
        for named in forwarded.rev().flat_map(|header| header.rsplit(',')) {
            let Ok(address) = named.trim().parse::<IpAddr>() else { break };
            if !is_proxy(address.to_canonical()) {
                from = address.to_canonical();
                break;
            }
        }
    }
    masked(from, 32, 64)
}

#[cfg(test)]
mod tests {
    use std::net::IpAddr;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use super::*;

    fn at(seconds: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(1_798_000_000 + seconds)
    }

    fn ip(address: &str) -> IpAddr {
        address.parse().unwrap()
    }

    #[test]
    fn a_trip_waits_ten_minutes_and_is_taken_once_by_who_may() {
        let mut trips = Trips::default();
        trips.keep("a".into(), ip("192.0.2.1"), at(0), 1);
        assert_eq!(trips.take("a", at(1), |_| false), None, "refused, and still there");
        assert_eq!(trips.take("a", at(599), |_| true), Some(1));
        assert_eq!(trips.take("a", at(599), |_| true), None);
        trips.keep("b".into(), ip("192.0.2.1"), at(0), 2);
        assert_eq!(trips.take("b", at(600), |_| true), None);
    }

    #[test]
    fn a_stranger_who_floods_loses_only_their_own_trips() {
        let mut trips = Trips::default();
        trips.keep("mine".into(), ip("192.0.2.1"), at(0), 0);
        // One address, then every /64 of one network, far past what is kept.
        for n in 0..MOST_TRIPS + 100 {
            trips.keep(format!("one-{n}"), ip("198.51.100.7"), at(1), 1);
        }
        for n in 0..MOST_TRIPS + 100 {
            trips.keep(format!("many-{n}"), ip(&format!("2001:db8:0:{n:x}::")), at(2), 2);
        }
        assert!(trips.len() <= MOST_TRIPS);
        assert_eq!(trips.take("mine", at(3), |_| true), Some(0));
    }

    #[test]
    fn past_the_bound_among_equals_the_oldest_trip_goes() {
        let mut trips = Trips::default();
        for n in 0..=MOST_TRIPS {
            let address = IpAddr::from(u32::try_from(n << 8).unwrap().to_be_bytes());
            trips.keep(n.to_string(), address, at(0), n);
        }
        assert_eq!(trips.len(), MOST_TRIPS);
        assert_eq!(trips.take("0", at(1), |_| true), None);
        assert_eq!(trips.take("1", at(1), |_| true), Some(1));
    }

    #[test]
    fn one_address_keeps_a_few_trips_only() {
        let mut trips = Trips::default();
        for n in 0..=TRIPS_OF_ONE {
            trips.keep(n.to_string(), ip("192.0.2.1"), at(0), n);
        }
        assert_eq!(trips.len(), TRIPS_OF_ONE);
        assert_eq!(trips.take("0", at(1), |_| true), None);
    }

    #[test]
    fn a_code_is_good_once_for_a_minute_and_a_second_use_says_what_the_first_gave() {
        let mut codes = Codes::default();
        codes.keep([1; 32], "lea".into(), at(0), 'x');
        assert!(matches!(codes.present(&[1; 32], at(59)), Presented::Fresh('x')));
        assert!(!codes.gave(&[1; 32], "device"));
        assert!(matches!(codes.present(&[1; 32], at(59)), Presented::Again(Some("device"))));
        codes.keep([2; 32], "lea".into(), at(0), 'y');
        assert!(matches!(codes.present(&[2; 32], at(60)), Presented::Unknown));
        assert!(matches!(codes.present(&[3; 32], at(0)), Presented::Unknown));
    }

    #[test]
    fn a_second_use_while_the_first_is_under_way_is_told_to_the_first() {
        let mut codes: Codes<char, &str> = Codes::default();
        codes.keep([1; 32], "lea".into(), at(0), 'x');
        assert!(matches!(codes.present(&[1; 32], at(0)), Presented::Fresh('x')));
        assert!(matches!(codes.present(&[1; 32], at(0)), Presented::Again(None)));
        assert!(codes.gave(&[1; 32], "device"));
    }

    #[test]
    fn one_person_cannot_push_out_the_codes_of_the_others() {
        let mut codes: Codes<u8, ()> = Codes::default();
        codes.keep([200; 32], "lea".into(), at(0), 0);
        for n in 0..100 {
            codes.keep([n; 32], "max".into(), at(0), 1);
        }
        assert_eq!(codes.len(), 1 + CODES_OF_ONE);
        assert!(matches!(codes.present(&[200; 32], at(0)), Presented::Fresh(0)));
    }

    #[test]
    fn a_consent_waits_five_minutes_and_is_taken_once_by_who_may() {
        let mut consents = Consents::default();
        consents.keep([1; 32], "lea".into(), at(0), 'x');
        assert_eq!(consents.take(&[1; 32], at(1), |_| false), None, "refused, and still there");
        assert_eq!(consents.show(&[1; 32], at(299)), Some(&'x'));
        assert_eq!(consents.take(&[1; 32], at(299), |_| true), Some('x'));
        assert_eq!(consents.take(&[1; 32], at(299), |_| true), None);
        consents.keep([2; 32], "lea".into(), at(0), 'y');
        assert_eq!(consents.take(&[2; 32], at(300), |_| true), None);
    }

    #[test]
    fn one_person_cannot_push_out_the_consents_of_the_others() {
        let mut consents = Consents::default();
        consents.keep([200; 32], "lea".into(), at(0), 0);
        for n in 0..100 {
            consents.keep([n; 32], "max".into(), at(0), 1);
        }
        assert_eq!(consents.waiting.len(), 1 + CONSENTS_OF_ONE);
        assert_eq!(consents.take(&[200; 32], at(0), |_| true), Some(0));
    }

    #[test]
    fn the_same_press_has_the_same_answer_for_two_seconds() {
        let mut answers = Answers::default();
        answers.keep((1, true), at(0), "a".into());
        assert_eq!(answers.again(&(1, true), at(1)), Some("a"));
        assert_eq!((answers.again(&(1, false), at(1)), answers.again(&(2, true), at(1))), (None, None));
        assert_eq!(answers.again(&(1, true), at(2)), None);
        for n in 0..2 * MOST_CONSENTS {
            answers.keep((n, true), at(5), "b".into());
        }
        assert_eq!(answers.last.len(), MOST_CONSENTS);
        answers.keep((1, true), at(8), "c".into());
        assert_eq!(answers.last.len(), 1, "nothing is kept past its time");
    }

    #[test]
    fn a_rate_is_per_address_and_says_when_to_come_back() {
        let mut rate = Rate::new(2);
        let (mine, theirs) = (ip("192.0.2.1"), ip("192.0.2.2"));
        for _ in 0..2 {
            assert_eq!(rate.over(mine, at(0)), None);
            rate.count(mine, at(0));
        }
        assert_eq!(rate.over(mine, at(15)), Some(45));
        assert_eq!(rate.over(theirs, at(15)), None);
        assert_eq!(rate.over(mine, at(60)), None);
    }

    #[test]
    fn what_a_rate_remembers_is_bounded() {
        let mut rate = Rate::new(2);
        for n in 0..u32::try_from(MOST_RATED).unwrap() + 100 {
            rate.count(IpAddr::from(n.to_be_bytes()), at(0));
        }
        assert_eq!(rate.len(), MOST_RATED);
    }

    #[test]
    fn a_forwarded_address_is_believed_from_the_proxy_only() {
        let proxies = [ip("10.0.0.2"), ip("10.0.0.3")];
        let from = |peer: &str, forwarded: &[&str]| client(ip(peer), forwarded.iter().copied(), &proxies);
        assert_eq!(from("192.0.2.9", &["198.51.100.1"]), ip("192.0.2.9"), "forged");
        assert_eq!(from("10.0.0.2", &["198.51.100.1"]), ip("198.51.100.1"));
        // What the client wrote first is theirs to choose: only what the proxies added counts.
        assert_eq!(from("10.0.0.2", &["203.0.113.5, 198.51.100.1", "10.0.0.3"]), ip("198.51.100.1"));
        assert_eq!(from("10.0.0.2", &[]), ip("10.0.0.2"));
        assert_eq!(from("10.0.0.2", &["198.51.100.1, unreadable"]), ip("10.0.0.2"));
        assert_eq!(from("::ffff:10.0.0.2", &["198.51.100.1"]), ip("198.51.100.1"));
    }

    #[test]
    fn an_ipv6_client_is_its_64_bit_prefix() {
        let from = |peer: &str| client(ip(peer), std::iter::empty(), &[]);
        assert_eq!(from("2001:db8:1:2:aaaa::1"), from("2001:db8:1:2:bbbb::2"));
        assert_ne!(from("2001:db8:1:2::1"), from("2001:db8:1:3::1"));
        assert_eq!(from("::ffff:192.0.2.1"), ip("192.0.2.1"));
    }
}
