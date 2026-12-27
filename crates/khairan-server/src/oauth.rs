//! The app signs in (docs/design.md, section 7; the app's contract, section 13): the server is the
//! OAuth authorization server of the public client `khairan-app`, sends the person to the company's
//! identity provider, and issues its own tokens.
//!
//! Everything a request holds is untrusted. A client or a redirect address that is not the app's is
//! never redirected to. The log gets causes, never a code, a state, a token, a cookie or a person.

mod consent;
pub(crate) mod waiting;

use consent::{CONSENT_PATH, CONSENT_STYLE_PATH};

use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aws_lc_rs::digest::{SHA256, digest};
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Extension, RawQuery, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{AppendHeaders, IntoResponse as _, Response};
use axum::routing::{get, post};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use khairan_server_store::{ACCESS_LIFETIME, Error, Held, Id, Refresh, SignIn, Time, Tokens, cleaned};
use serde_json::{Value, json};

use crate::api::SignInDoor;
use crate::api::{SESSION_COOKIE, kind_of};
use crate::config::Config;
use crate::config::Secret;
use crate::data::Data;
use crate::directory::{Directory, FOR_A_DEVICE};
use crate::http::{Line, Log, Peer};
use crate::limits::{self, Allowance, Over, Reached, Subject};
use crate::metrics::SignInRefused;
use crate::sign_in::{CALLBACK_PATH, Failure, Identity, Provider, Return, Trip, encoded, random, same};
use waiting::{Answers, Codes, Consents, Presented, Rate, Trips, client, declared};

/// The one client there is: the app, which holds no secret.
const APP: &str = "khairan-app";
/// Ties a trip to the browser that started it. `__Host-`: only this origin, over HTTPS, can set it.
const COOKIE: &str = "__Host-khairan-sign-in";
/// Longer than any the app makes.
const LONGEST_STATE: usize = 1024;
/// Sign-ins a client address may start each minute. A whole company can share one address, and sign
/// in again on the same morning, after a restore for one.
const STARTS: u32 = 3_000;
/// Codes and tokens this server never made that a client address may present each minute, before the
/// answer says to wait. What is right is never refused for them.
const WRONG: u32 = 20;

/// Where the time comes from, so that a test can move it.
pub type Clock = Arc<dyn Fn() -> SystemTime + Send + Sync>;

/// What the app asked for, kept until its code is made.
struct Asked {
    redirect_uri: String,
    state: String,
    challenge: String,
}

/// Where a trip leads. Kept on the server, so that neither kind can end as the other.
enum Journey {
    /// The app's: it ends in a code, sent to the app.
    App(Asked),
    /// A browser's: it ends in a session, and on this path of the server.
    Browser { to: String },
}

struct Pending {
    trip: Trip,
    /// The SHA-256 of the browser's cookie.
    cookie: [u8; 32],
    journey: Journey,
}

/// What a code stands for. Of the groups, only those an administrator chose: the rest can be long,
/// and nothing of them is kept.
struct Grant {
    issuer: String,
    subject: String,
    name: Option<String>,
    email: Option<String>,
    administrator: bool,
    creator: bool,
    groups: Vec<String>,
    provider_token: Option<Secret>,
    redirect_uri: String,
    challenge: String,
}

struct Waiting {
    trips: Trips<Pending>,
    consents: Consents<consent::Asking>,
    /// What the last presses were answered.
    pressed: Answers<consent::Press>,
    codes: Codes<Grant, Id>,
    starts: Rate,
    wrong: Rate,
}

struct Server {
    provider: Arc<Provider>,
    directory: Arc<Directory>,
    data: Data,
    log: Log,
    clock: Clock,
    company: String,
    /// The server's public address: the origin its own forms come from.
    origin: String,
    proxies: Vec<IpAddr>,
    /// Whether the log was told of a forwarded address from somewhere that is no declared proxy.
    told_of_forwarder: AtomicBool,
    groups_administer: bool,
    refreshes: Allowance,
    sign_ins: Allowance<Subject>,
    lifetime: Duration,
    waiting: Mutex<Waiting>,
}

impl Server {
    fn waiting(&self) -> MutexGuard<'_, Waiting> {
        // Nothing panics while holding it, and what it holds is whole at every moment.
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn client(&self, peer: Peer, headers: &HeaderMap) -> IpAddr {
        let forwarded = headers.get_all("x-forwarded-for");
        if forwarded.iter().next().is_some() && !declared(peer.0, &self.proxies) && !self.told_of_forwarder.swap(true, Ordering::Relaxed) {
            let said = "a request carried X-Forwarded-For from an address that is not in reverse_proxy.addresses: it is \
                        ignored, and everybody who comes through that address shares its limits";
            (self.log)(Line::warn("forwarded_address_ignored").said("why", said));
        }
        let forwarded = forwarded.iter().filter_map(|value| value.to_str().ok());
        client(peer.0, forwarded, &self.proxies)
    }
}

/// The routes under `/oauth` and the browser's `/sign-in`. Add them before [`crate::http::guard`], and serve them with
/// [`crate::http::serve`], which says where each request comes from.
pub fn router(config: &Config, provider: Provider, data: Data, log: Log, clock: Clock) -> SignInDoor {
    let provider = Arc::new(provider);
    let directory = Directory::new(provider.clone(), data.clone(), log.clone(), clock.clone(), config.admin_group.is_some());
    let server = Server {
        provider,
        directory: directory.clone(),
        data,
        log,
        clock,
        company: escaped(&config.name),
        origin: config.public_url.clone(),
        proxies: config.proxy_addresses.clone(),
        told_of_forwarder: AtomicBool::new(false),
        groups_administer: config.admin_group.is_some(),
        lifetime: Duration::from_secs(u64::from(config.sign_in_days) * 24 * 3600),
        refreshes: limits::refreshes(),
        sign_ins: limits::sign_ins(),
        waiting: Mutex::new(Waiting {
            trips: Trips::default(),
            consents: Consents::default(),
            pressed: Answers::default(),
            codes: Codes::default(),
            starts: Rate::new(STARTS),
            wrong: Rate::new(WRONG),
        }),
    };
    let router = Router::new()
        .route("/oauth/authorize", get(authorize))
        .route("/sign-in", get(browser_sign_in))
        .route(CALLBACK_PATH, get(callback))
        .route(CONSENT_PATH, get(consent::show).post(consent::answer))
        .route(CONSENT_STYLE_PATH, get(consent::style))
        .route("/oauth/token", post(token))
        .route("/oauth/revoke", post(revoke))
        .with_state(Arc::new(server));
    SignInDoor { router, directory: Some(directory) }
}

/// The parameters of a query or of a form body.
pub(crate) struct Parameters(Vec<(String, String)>);

impl Parameters {
    /// `None` when something in it is not the encoding it claims to be.
    pub(crate) fn read(text: &str) -> Option<Self> {
        let pairs = text.split('&').filter(|pair| !pair.is_empty());
        let pairs = pairs.map(|pair| {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            Some((decoded(name)?, decoded(value)?))
        });
        pairs.collect::<Option<_>>().map(Self)
    }

    /// The value of a parameter given once.
    pub(crate) fn one(&self, name: &str) -> Option<&str> {
        let mut values = self.0.iter().filter(|(n, _)| n == name);
        values.next().filter(|_| values.next().is_none()).map(|(_, value)| value.as_str())
    }

    /// Whether any parameter is there twice, which OAuth forbids.
    pub(crate) fn repeats(&self) -> bool {
        let mut names: Vec<_> = self.0.iter().map(|(name, _)| name).collect();
        names.sort_unstable();
        names.windows(2).any(|two| two.first() == two.last())
    }
}

fn decoded(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.bytes();
    while let Some(byte) = rest.next() {
        bytes.push(match byte {
            b'+' => b' ',
            b'%' => {
                let mut digit = || char::from(rest.next()?).to_digit(16);
                u8::try_from(digit()? * 16 + digit()?).ok()?
            }
            byte => byte,
        });
    }
    String::from_utf8(bytes).ok()
}

/// `http://127.0.0.1:<port>/callback`, exactly: where the app listens, on any port.
fn is_loopback_redirect(uri: &str) -> bool {
    let port = uri.strip_prefix("http://127.0.0.1:").and_then(|rest| rest.strip_suffix("/callback"));
    port.is_some_and(|port| !port.starts_with('0') && port.bytes().all(|b| b.is_ascii_digit()) && port.parse::<u16>().is_ok())
}

fn is_base64url(text: &str) -> bool {
    text.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}

fn sha256(text: &str) -> [u8; 32] {
    let mut hash = [0; 32];
    hash.copy_from_slice(digest(&SHA256, text.as_bytes()).as_ref());
    hash
}

async fn authorize(
    State(server): State<Arc<Server>>,
    Extension(peer): Extension<Peer>,
    headers: HeaderMap,
    RawQuery(query): RawQuery,
) -> Response {
    let refused = || page(&server.company, &headers, StatusCode::BAD_REQUEST);
    let Some(asked) = Parameters::read(&query.unwrap_or_default()) else { return refused() };
    let redirect_uri = asked.one("redirect_uri").filter(|uri| is_loopback_redirect(uri));
    let (Some(APP), Some(redirect_uri)) = (asked.one("client_id"), redirect_uri) else { return refused() };

    // From here on the address is the app's, and mistakes go back to it.
    let state = asked.one("state");
    let state = state.filter(|s| (1..=LONGEST_STATE).contains(&s.len()) && s.bytes().all(|b| (0x20..0x7f).contains(&b)));
    let back = |error: &str| {
        let mut fields = vec![("error", error)];
        fields.extend(state.map(|state| ("state", state)));
        redirect(redirect_uri, &fields)
    };
    let challenge = asked.one("code_challenge").filter(|c| c.len() == 43 && is_base64url(c));
    if asked.repeats() {
        return back("invalid_request");
    }
    match asked.one("response_type") {
        Some("code") => {}
        Some(_) => return back("unsupported_response_type"),
        None => return back("invalid_request"),
    }
    let (Some(state), Some(challenge), Some("S256")) = (state, challenge, asked.one("code_challenge_method")) else {
        return back("invalid_request");
    };

    let from = server.client(peer, &headers);
    let now = (server.clock)();
    let (trip, cookie) = match begin(&server, from, now).await {
        Ok(started) => started,
        Err(NotStarted::Later(over)) => return over.on(page(&server.company, &headers, StatusCode::TOO_MANY_REQUESTS)),
        Err(NotStarted::Failed) => return back("temporarily_unavailable"),
    };
    let app = Asked { redirect_uri: redirect_uri.to_owned(), state: state.to_owned(), challenge: challenge.to_owned() };
    set_out(&server, from, now, trip, cookie, Journey::App(app))
}

/// Why no trip to the provider starts.
enum NotStarted {
    /// This address started too many.
    Later(Over),
    /// The log says why.
    Failed,
}

/// A trip and the cookie that will tie it to this browser, within the address's rate.
async fn begin(server: &Server, from: IpAddr, now: SystemTime) -> Result<(Trip, String), NotStarted> {
    {
        let mut waiting = server.waiting();
        if let Some(wait) = waiting.starts.over(from, now) {
            let reached = Reached { first: waiting.starts.tell(from), ..Reached::new("sign_in_starts") };
            return Err(NotStarted::Later(Over { reached, wait }));
        }
        waiting.starts.count(from, now);
    }
    server.provider.begin(now).await.and_then(|trip| Ok((trip, random()?))).map_err(|why| {
        (server.log)(Line::warn("sign_in_not_started").said("why", why.for_log()));
        NotStarted::Failed
    })
}

/// Keeps the trip and sends the browser to the provider.
fn set_out(server: &Server, from: IpAddr, now: SystemTime, trip: Trip, cookie: String, journey: Journey) -> Response {
    let location = trip.url().to_owned();
    let set = format!("{COOKIE}={cookie}; Path=/; Max-Age=600; Secure; HttpOnly; SameSite=Lax");
    let pending = Pending { cookie: sha256(&cookie), journey, trip };
    server.waiting().trips.keep(pending.trip.state().to_owned(), from, now, pending);
    ([(header::SET_COOKIE, set)], see_other(location)).into_response()
}

/// Longer than any page's address.
const LONGEST_PATH: usize = 1024;

/// A path of this server and nothing else. A browser reads `//host` and `/\host` as another
/// server, and drops tabs and line breaks before it reads.
fn is_own_path(to: &str) -> bool {
    to.len() <= LONGEST_PATH && to.starts_with('/') && !to.starts_with("//") && to.bytes().all(|b| b.is_ascii_graphic() && b != b'\\')
}

async fn browser_sign_in(
    State(server): State<Arc<Server>>,
    Extension(peer): Extension<Peer>,
    headers: HeaderMap,
    RawQuery(query): RawQuery,
) -> Response {
    let query = Parameters::read(&query.unwrap_or_default());
    let to = query.as_ref().and_then(|query| query.one("to")).filter(|to| is_own_path(to)).unwrap_or("/").to_owned();
    let from = server.client(peer, &headers);
    let now = (server.clock)();
    let nowhere = |status| page(&server.company, &headers, status);
    match begin(&server, from, now).await {
        Ok((trip, cookie)) => set_out(&server, from, now, trip, cookie, Journey::Browser { to }),
        Err(NotStarted::Later(over)) => over.on(nowhere(StatusCode::TOO_MANY_REQUESTS)),
        Err(NotStarted::Failed) => nowhere(StatusCode::SERVICE_UNAVAILABLE),
    }
}

/// Counted among the sign-ins that let nobody in.
fn refused_sign_in(mut response: Response) -> Response {
    response.extensions_mut().insert(SignInRefused);
    response
}

/// The values the browser sent for one of our cookies.
pub(crate) fn cookies<'h>(headers: &'h HeaderMap, wanted: &'static str) -> impl Iterator<Item = &'h str> {
    let pairs = headers.get_all(header::COOKIE).iter().filter_map(|value| value.to_str().ok()).flat_map(|v| v.split(';'));
    pairs.filter_map(|pair| pair.trim().split_once('=')).filter(move |(name, _)| *name == wanted).map(|(_, value)| value)
}

async fn callback(State(server): State<Arc<Server>>, headers: HeaderMap, RawQuery(query): RawQuery) -> Response {
    let refused = || page(&server.company, &headers, StatusCode::BAD_REQUEST);
    let back = Parameters::read(&query.unwrap_or_default()).filter(|back| !back.repeats());
    let Some((back, state)) = back.as_ref().and_then(|back| Some((back, back.one("state")?))) else { return refused() };
    let now = (server.clock)();
    // Only the browser that started the trip takes it; anyone else leaves it where it is.
    let ours = |pending: &Pending| cookies(&headers, COOKIE).any(|cookie| sha256(cookie) == pending.cookie);
    let pending = server.waiting().trips.take(state, now, ours);
    let Some(Pending { trip, journey, .. }) = pending else {
        let why = "not one this browser started in the last ten minutes";
        (server.log)(Line::warn("sign_in_refused").said("why", why));
        return refused_sign_in(refused());
    };
    let returned = Return { state: Some(state), code: back.one("code"), error: back.one("error") };
    let identity = server.provider.finish(trip, returned, now).await;
    let forget = (header::SET_COOKIE, format!("{COOKIE}=; Path=/; Max-Age=0; Secure; HttpOnly; SameSite=Lax"));
    let answer = match journey {
        Journey::App(app) => consent::ask(&server, &headers, identity, app, now).await,
        Journey::Browser { to } => into_session(&server, &headers, identity, to, now).await,
    };
    (AppendHeaders([forget]), answer).into_response()
}

/// The end of a browser's trip: a new session, and the path it asked for.
async fn into_session(server: &Server, headers: &HeaderMap, identity: Result<Identity, Failure>, to: String, now: SystemTime) -> Response {
    let nowhere = |status| page(&server.company, headers, status);
    let identity = match identity {
        Ok(identity) => identity,
        Err(why) => {
            (server.log)(Line::warn("sign_in_not_completed").said("why", why.for_log()));
            return match why.is_temporary() {
                true => nowhere(StatusCode::SERVICE_UNAVAILABLE),
                false => refused_sign_in(nowhere(StatusCode::FORBIDDEN)),
            };
        }
    };
    let person = match known(server, &identity.issuer, &identity.subject).await {
        Ok(known) => known.map(|(person, _)| person),
        Err(why) => {
            let mut response = nowhere(StatusCode::INTERNAL_SERVER_ERROR);
            response.extensions_mut().insert(kind_of(&why));
            return response;
        }
    };
    if let Err(over) = count_sign_in(server, &identity.issuer, &identity.subject, person, now) {
        return over.on(too_many(&server.company, headers, over.wait));
    }
    // The session the browser brought, if any, ends: there is one for each sign-in.
    let brought: Vec<String> = cookies(headers, SESSION_COOKIE).map(str::to_owned).collect();
    let groups_administer = server.groups_administer;
    let opened = server.data.run(move |store| {
        for token in brought {
            match store.session(time(now), &token) {
                Ok(actor) => {
                    if let Some(session) = actor.session {
                        store.transaction(time(now), |tx| tx.end_session(&actor, session))?;
                    }
                }
                Err(Error::Unauthorized) => {}
                Err(why) => return Err(why),
            }
        }
        let who = SignIn {
            issuer: &identity.issuer,
            subject: &identity.subject,
            name: identity.name.as_deref().unwrap_or_default(),
            email: identity.email.as_ref().map(|email| email.address.as_str()),
            device_name: "",
            administrator_by_group: groups_administer.then_some(identity.may_administer_server),
            project_creator: identity.in_creator_group,
            groups: &identity.groups,
        };
        let opened = store.open_session(time(now), &who)?;
        if let Some(token) = identity.refresh_token {
            store.keep_provider_token(Held::Session(opened.session), token.expose())?;
        }
        Ok(opened)
    });
    match opened.await {
        Ok(opened) => {
            let session = format!("{SESSION_COOKIE}={}; Path=/; Secure; HttpOnly; SameSite=Lax", opened.token);
            (AppendHeaders([(header::SET_COOKIE, session)]), see_other(to)).into_response()
        }
        Err(Error::AccountClosed) => {
            (server.log)(Line::warn("sign_in_not_completed").said("why", "this account is closed"));
            refused_sign_in(nowhere(StatusCode::FORBIDDEN))
        }
        Err(why) => {
            let mut response = nowhere(StatusCode::INTERNAL_SERVER_ERROR);
            response.extensions_mut().insert(kind_of(&why));
            response
        }
    }
}

/// Who the provider vouched for, if this server knows them, and whether their account is closed.
async fn known(server: &Server, issuer: &str, subject: &str) -> Result<Option<(Id, bool)>, Error> {
    let (issuer, subject) = (issuer.to_owned(), subject.to_owned());
    server.data.run(move |store| store.known_person(&issuer, &subject)).await
}

/// Counts a completed sign-in within the person's share. `person` is who the log names past it.
fn count_sign_in(server: &Server, issuer: &str, subject: &str, person: Option<Id>, now: SystemTime) -> Result<(), Over> {
    server.sign_ins.take(Subject(sha256(&format!("{issuer}\0{subject}"))), now).map_err(|mut over| {
        over.reached.by = person.map(|person| ("person", person));
        over
    })
}

/// A form body, as the token and revocation endpoints take it.
fn form_of(headers: &HeaderMap, body: &[u8]) -> Option<Parameters> {
    let kind = headers.get(header::CONTENT_TYPE)?.to_str().ok()?.split(';').next()?.trim();
    if !kind.eq_ignore_ascii_case("application/x-www-form-urlencoded") {
        return None;
    }
    Parameters::read(std::str::from_utf8(body).ok()?).filter(|form| !form.repeats())
}

async fn token(State(server): State<Arc<Server>>, Extension(peer): Extension<Peer>, headers: HeaderMap, body: Bytes) -> Response {
    let from = server.client(peer, &headers);
    let now = (server.clock)();
    let Some(form) = form_of(&headers, &body) else { return oauth_error(StatusCode::BAD_REQUEST, "invalid_request") };
    if form.one("client_id").is_some_and(|id| id != APP) {
        return oauth_error(StatusCode::BAD_REQUEST, "invalid_client");
    }
    let answer = match form.one("grant_type") {
        Some("authorization_code") => exchange(&server, &form, now).await,
        Some("refresh_token") => refresh(&server, &form, now).await,
        Some(_) => Err(Refused::Request("unsupported_grant_type")),
        None => Err(Refused::Request("invalid_request")),
    };
    match answer {
        Ok(tokens) => tokens,
        Err(Refused::Request(error)) => oauth_error(StatusCode::BAD_REQUEST, error),
        Err(Refused::Dead) => oauth_error(StatusCode::BAD_REQUEST, "invalid_grant"),
        // What was presented is looked at first: the count only chooses how to say no.
        Err(Refused::Guess) => {
            let mut waiting = server.waiting();
            match waiting.wrong.over(from, now) {
                Some(wait) => {
                    let reached = Reached { first: waiting.wrong.tell(from), ..Reached::new("token_guesses") };
                    Over { reached, wait }.on(oauth_error(StatusCode::TOO_MANY_REQUESTS, "temporarily_unavailable"))
                }
                None => {
                    waiting.wrong.count(from, now);
                    oauth_error(StatusCode::BAD_REQUEST, "invalid_grant")
                }
            }
        }
        Err(Refused::Store(why)) => faulty(StatusCode::INTERNAL_SERVER_ERROR, "server_error", &why),
    }
}

/// Why no tokens are given.
enum Refused {
    /// The request is not as OAuth says.
    Request(&'static str),
    /// What this server never made: counted against whoever presents it.
    Guess,
    /// A code or a token of this server's that opens nothing any more. Not a guess.
    Dead,
    Store(Error),
}

fn time(now: SystemTime) -> Time {
    let since = now.duration_since(UNIX_EPOCH).unwrap_or_default();
    Time::from_millis(i64::try_from(since.as_millis()).unwrap_or(i64::MAX))
}

async fn exchange(server: &Arc<Server>, form: &Parameters, now: SystemTime) -> Result<Response, Refused> {
    let (Some(APP), Some(code), Some(redirect_uri), Some(verifier), Some(device_name)) = (
        form.one("client_id"),
        form.one("code"),
        form.one("redirect_uri"),
        // The lengths of RFC 7636.
        form.one("code_verifier").filter(|v| (43..=128).contains(&v.len())),
        // Shown in the person's list of computers: one that would show as nothing is refused.
        form.one("device_name").filter(|name| (1..=200).contains(&name.chars().count()) && !cleaned(name, 200).is_empty()),
    ) else {
        return Err(Refused::Request("invalid_request"));
    };
    let hash = sha256(code);
    let presented = server.waiting().codes.present(&hash, now);
    let grant = match presented {
        Presented::Unknown => return Err(Refused::Guess),
        Presented::Again(None) => return Err(Refused::Dead),
        Presented::Again(Some(device)) => {
            server.data.run(move |store| store.code_reused(time(now), device)).await.map_err(Refused::Store)?;
            return Err(Refused::Dead);
        }
        Presented::Fresh(grant) => grant,
    };
    let challenge = URL_SAFE_NO_PAD.encode(digest(&SHA256, verifier.as_bytes()));
    if !same(&challenge, &grant.challenge) {
        return Err(Refused::Guess);
    }
    if redirect_uri != grant.redirect_uri {
        return Err(Refused::Dead);
    }
    let (server_too, device_name) = (server.clone(), device_name.to_owned());
    // All in one call, which runs to its end even if the client goes away.
    let signed_in = server.data.run(move |store| {
        let server = server_too;
        let who = SignIn {
            issuer: &grant.issuer,
            subject: &grant.subject,
            name: grant.name.as_deref().unwrap_or_default(),
            email: grant.email.as_deref(),
            device_name: &device_name,
            administrator_by_group: server.groups_administer.then_some(grant.administrator),
            project_creator: grant.creator,
            groups: &grant.groups,
        };
        let (_, tokens) = store.sign_in(time(now), &who, server.lifetime)?;
        if let Some(token) = grant.provider_token {
            store.keep_provider_token(Held::Device(tokens.device), token.expose())?;
        }
        let reused = server.waiting().codes.gave(&hash, tokens.device);
        if reused {
            store.code_reused(time(now), tokens.device)?;
        }
        Ok((!reused).then_some(tokens))
    });
    match signed_in.await {
        Ok(Some(tokens)) => Ok(granted(&tokens)),
        Ok(None) | Err(Error::AccountClosed) => Err(Refused::Dead),
        Err(why) => Err(Refused::Store(why)),
    }
}

async fn refresh(server: &Server, form: &Parameters, now: SystemTime) -> Result<Response, Refused> {
    let Some(token) = form.one("refresh_token").map(str::to_owned) else { return Err(Refused::Request("invalid_request")) };
    // Only a token this server signed names a device: nobody spends another's share by guessing.
    let signed = token.clone();
    let device = server.data.run(move |store| Ok(store.signed_device(&signed))).await.map_err(Refused::Store)?;
    if let Some(Err(over)) = device.map(|device| server.refreshes.over(device, now)) {
        return Ok(over.on(oauth_error(StatusCode::TOO_MANY_REQUESTS, "temporarily_unavailable")));
    }
    // The provider is asked first, so that the tokens given are what it says now.
    let presented = token.clone();
    let held = server.data.run(move |store| store.refreshing(time(now), &presented)).await.map_err(Refused::Store)?;
    if let Some(held) = held {
        server.directory.refresh(held, FOR_A_DEVICE).await.map_err(Refused::Store)?;
    }
    // The clock again: asking took some.
    let now = (server.clock)();
    match server.data.run(move |store| store.refresh(time(now), &token)).await.map_err(Refused::Store)? {
        Refresh::Rotated(tokens) => {
            server.refreshes.count(tokens.device, now);
            Ok(granted(&tokens))
        }
        Refresh::Forged => Err(Refused::Guess),
        Refresh::Refused => Err(Refused::Dead),
        Refresh::AccountClosed { server_id, person_id } => Ok(answer(
            StatusCode::BAD_REQUEST,
            &json!({ "error": "invalid_grant", "account": "closed",
                     "server_id": server_id.to_string(), "person_id": person_id.to_string() }),
        )),
    }
}

async fn revoke(State(server): State<Arc<Server>>, headers: HeaderMap, body: Bytes) -> Response {
    let form = form_of(&headers, &body);
    let Some(token) = form.as_ref().and_then(|form| form.one("token")).map(str::to_owned) else {
        return oauth_error(StatusCode::BAD_REQUEST, "invalid_request");
    };
    let now = time((server.clock)());
    match server.data.run(move |store| store.revoke_token(now, &token)).await {
        Ok(()) => StatusCode::OK.into_response(),
        Err(why) => faulty(StatusCode::SERVICE_UNAVAILABLE, "temporarily_unavailable", &why),
    }
}

fn answer(status: StatusCode, body: &Value) -> Response {
    (status, [(header::CONTENT_TYPE, "application/json")], body.to_string()).into_response()
}

fn oauth_error(status: StatusCode, error: &str) -> Response {
    answer(status, &json!({ "error": error }))
}

/// The server's own failure, whose kind goes on the request's log line.
fn faulty(status: StatusCode, error: &str, why: &Error) -> Response {
    let mut response = oauth_error(status, error);
    response.extensions_mut().insert(kind_of(why));
    response
}

fn granted(tokens: &Tokens) -> Response {
    let body = json!({ "access_token": tokens.access_token, "token_type": "Bearer", "expires_in": ACCESS_LIFETIME.as_secs(),
                       "refresh_token": tokens.refresh_token, "device_id": tokens.device.to_string() });
    answer(StatusCode::OK, &body)
}

fn see_other(location: String) -> Response {
    (StatusCode::SEE_OTHER, [(header::LOCATION, location)]).into_response()
}

/// Back to the app, on the address that was checked.
fn redirect(redirect_uri: &str, fields: &[(&str, &str)]) -> Response {
    let query: Vec<_> = fields.iter().map(|(name, value)| format!("{name}={}", encoded(value))).collect();
    see_other(format!("{redirect_uri}?{}", query.join("&")))
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

/// French when the browser prefers it to English.
fn prefers_french(headers: &HeaderMap) -> bool {
    let accepted = headers.get(header::ACCEPT_LANGUAGE).and_then(|value| value.to_str().ok()).unwrap_or_default();
    let mut best = (0.0, false);
    for choice in accepted.split(',') {
        let mut parts = choice.split(';').map(str::trim);
        let language = parts.next().unwrap_or_default().split('-').next().unwrap_or_default().to_ascii_lowercase();
        let weight = parts.find_map(|p| p.strip_prefix("q=")).map_or(Some(1.0), |q| q.parse::<f32>().ok());
        if let (Some(weight), "fr" | "en") = (weight, language.as_str())
            && weight > best.0
        {
            best = (weight, language == "fr");
        }
    }
    best.1
}

/// A page of the server's own, for a person: no script, nothing from outside. `head` adds to the
/// head, and `body` is markup whose every name from outside is already [`escaped`].
fn document(headers: &HeaderMap, status: StatusCode, title: &str, head: &str, body: &str) -> Response {
    let language = if prefers_french(headers) { "fr" } else { "en" };
    let html = format!(
        "<!doctype html>\n<html lang=\"{language}\">\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <meta name=\"color-scheme\" content=\"light dark\">\n<title>{title}</title>\n{head}\
         <main>\n<h1>{title}</h1>\n{body}</main>\n</html>\n"
    );
    (status, [(header::CONTENT_TYPE, "text/html; charset=utf-8")], html).into_response()
}

/// A sign-in that did not happen.
fn page(company: &str, headers: &HeaderMap, status: StatusCode) -> Response {
    let (title, before, after) = match prefers_french(headers) {
        true => ("La connexion n'a pas abouti", "La connexion à", "n'a pas abouti. Revenez dans Khairan et réessayez."),
        false => ("Signing in did not work", "Signing in to", "did not work. Go back to Khairan and try again."),
    };
    document(headers, status, title, "", &format!("<p>{before} {company} {after}</p>\n"))
}

/// The person signed in too often, and waits `wait` seconds.
fn too_many(company: &str, headers: &HeaderMap, wait: u64) -> Response {
    let minutes = wait.div_ceil(60);
    let (title, said) = match prefers_french(headers) {
        true => ("Trop de connexions", format!("Votre compte s'est connecté trop souvent à {company}. Réessayez dans {minutes} min.")),
        false => ("Too many sign-ins", format!("Your account signed in to {company} too often. Try again in {minutes} min.")),
    };
    document(headers, StatusCode::TOO_MANY_REQUESTS, title, "", &format!("<p>{said}</p>\n"))
}
