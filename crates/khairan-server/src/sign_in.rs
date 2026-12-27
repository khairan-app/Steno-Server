//! Signing a person in with the company's identity provider (OpenID Connect, authorization code with
//! PKCE): the trip to the provider, and what comes back from it, checked.
//!
//! Everything the provider and the browser say is untrusted. Nothing is ever decided from an e-mail
//! address.

use khairan_server_store::{cleaned, is_unclean};
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use aws_lc_rs::constant_time::verify_slices_are_equal;
use aws_lc_rs::digest::{SHA256, digest};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use jsonwebtoken::jwk::{Jwk, PublicKeyUse};
use jsonwebtoken::{Algorithm, DecodingKey, Validation};
use khairan_server_outbound::{Limits, Outbound, http};
use serde_json::{Value, json};

use crate::config::{Config, Secret};

/// Where the provider sends the browser back, on the server's public address. The operator registers
/// `<public_url>/oauth/callback` at the provider.
pub const CALLBACK_PATH: &str = "/oauth/callback";

/// How long the discovery document and the keys are used before they are read again.
const KEPT: Duration = Duration::from_secs(3600);
/// The least time between two readings asked for by an unknown key.
const BETWEEN_READINGS: Duration = Duration::from_secs(60);
/// How long a reading that failed is answered from memory.
const FAILURE_KEPT: Duration = Duration::from_secs(5);
/// How far the provider's clock and this one may differ, in seconds.
const TOLERANCE: u64 = 60;
const MOST_GROUPS: usize = 1000;

/// Asymmetric signatures only: with a symmetric one, whoever holds the key that checks can sign.
const ACCEPTED: [Algorithm; 9] = [
    Algorithm::RS256,
    Algorithm::RS384,
    Algorithm::RS512,
    Algorithm::PS256,
    Algorithm::PS384,
    Algorithm::PS512,
    Algorithm::ES256,
    Algorithm::ES384,
    Algorithm::EdDSA,
];

/// The client that reaches the provider of this configuration, and nothing else.
pub fn outbound(config: &Config, limits: Limits) -> Result<Outbound, khairan_server_outbound::Error> {
    let provider = &config.identity_provider;
    let issuer = provider.issuer.strip_prefix("https://").unwrap_or_default();
    let mut hosts = vec![issuer.split('/').next().unwrap_or_default().to_owned()];
    hosts.extend(provider.other_hosts.iter().cloned());
    Outbound::new(&hosts, provider.authorities.clone(), limits)
}

/// A sign-in that did not happen. The browser learns nothing of the cause; the operator's log names
/// it, without a token, a code, a name or an address of anybody.
#[derive(Debug)]
pub struct Failure {
    why: String,
    temporary: bool,
}

impl Failure {
    pub fn for_log(&self) -> &str {
        &self.why
    }

    /// The provider failed, or could not be read: trying again may work. Otherwise the person was
    /// refused, by the provider or by what this server checks.
    pub fn is_temporary(&self) -> bool {
        self.temporary
    }

    pub fn for_browser(&self) -> &'static str {
        "Signing in did not work."
    }
}

fn failure(why: impl Into<String>) -> Failure {
    Failure { why: why.into(), temporary: false }
}

fn unavailable(why: impl Into<String>) -> Failure {
    Failure { why: why.into(), temporary: true }
}

/// One trip to the provider. Finishing it takes it: its values serve once.
pub struct Trip {
    url: String,
    state: String,
    nonce: String,
    verifier: String,
}

impl Trip {
    /// Where to send the browser.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// What the browser brings back, to find the trip again.
    pub fn state(&self) -> &str {
        &self.state
    }
}

impl fmt::Debug for Trip {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Trip(hidden)")
    }
}

/// The query of the browser's return, decoded.
#[derive(Clone, Copy)]
pub struct Return<'a> {
    pub state: Option<&'a str>,
    pub code: Option<&'a str>,
    pub error: Option<&'a str>,
}

impl fmt::Debug for Return<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Return(hidden)")
    }
}

impl Renewed {
    fn read(body: &Value) -> Self {
        let text = |member: &str| body[member].as_str().filter(|text| !text.is_empty()).map(|text| Secret::new(text.to_owned()));
        Self { refresh_token: text("refresh_token"), id_token: text("id_token") }
    }
}

/// A person, as the provider vouches for them at this sign-in. Who they are is `issuer` and
/// `subject`; the rest is for display, and `groups` for their rights.
pub struct Identity {
    pub issuer: String,
    pub subject: String,
    pub name: Option<String>,
    pub email: Option<Email>,
    pub groups: Vec<String>,
    /// Member of `access.admin_group`: manages the server. Grants no right to read any project (G6).
    pub may_administer_server: bool,
    /// Member of one of `access.project_creators`. `false` when the company names none.
    pub in_creator_group: bool,
    /// What the provider gave to be asked about this person again, at a sign-in.
    pub refresh_token: Option<Secret>,
}

/// What the provider answered to a refresh token. It may hold less than at a sign-in.
#[derive(Debug)]
pub struct Renewed {
    /// In place of the one that was used.
    pub refresh_token: Option<Secret>,
    /// Without one, nothing is learnt of the person.
    pub id_token: Option<Secret>,
}

/// Shows nothing of the person: an identity that ends up in a log must not name anybody.
impl fmt::Debug for Identity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Identity(hidden)")
    }
}

/// For display only.
pub struct Email {
    pub address: String,
    /// Whether the provider says it checked that the address is the person's.
    pub verified: bool,
}

impl fmt::Debug for Email {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Email(hidden)")
    }
}

/// What was read from the provider.
struct Known {
    read_at: SystemTime,
    authorization_endpoint: String,
    token_endpoint: String,
    secret_in_form: bool,
    groups_scope: bool,
    offline_scope: bool,
    keys: Vec<Jwk>,
}

#[derive(Default)]
struct Cache {
    known: Option<Arc<Known>>,
    /// The last reading asked for by an unknown key.
    asked_again: Option<SystemTime>,
    failed: Option<(SystemTime, String)>,
}

/// The configured identity provider. Nothing is read from it until somebody signs in.
pub struct Provider {
    issuer: String,
    client_id: String,
    client_secret: Secret,
    redirect_uri: String,
    groups_claim: String,
    allowed_groups: Option<Vec<String>>,
    admin_group: Option<String>,
    project_creators: Vec<String>,
    outbound: Outbound,
    cache: Mutex<Cache>,
    /// Held while the provider is read, so that those who arrive meanwhile wait for the answer.
    reading: tokio::sync::Mutex<()>,
}

impl fmt::Debug for Provider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Provider").field("issuer", &self.issuer).finish_non_exhaustive()
    }
}

impl Provider {
    /// `outbound` is the client made by [`outbound`].
    pub fn new(config: &Config, outbound: Outbound) -> Self {
        let provider = &config.identity_provider;
        Self {
            issuer: provider.issuer.clone(),
            client_id: provider.client_id.clone(),
            client_secret: provider.client_secret.clone(),
            redirect_uri: format!("{}{CALLBACK_PATH}", config.public_url),
            groups_claim: provider.groups_claim.clone(),
            allowed_groups: config.allowed_groups.clone(),
            admin_group: config.admin_group.clone(),
            project_creators: config.project_creators.clone().unwrap_or_default(),
            outbound,
            cache: Mutex::default(),
            reading: tokio::sync::Mutex::default(),
        }
    }

    /// Starts a trip. The caller keeps it for the browser it sends, and for that browser only:
    /// otherwise someone could make another person finish their sign-in.
    pub async fn begin(&self, now: SystemTime) -> Result<Trip, Failure> {
        let known = self.known(now).await?;
        let (state, nonce, verifier) = (random()?, random()?, random()?);
        let challenge = URL_SAFE_NO_PAD.encode(digest(&SHA256, verifier.as_bytes()));
        let mut scope = "openid profile email".to_owned();
        for (listed, more) in [(known.groups_scope, " groups"), (known.offline_scope, " offline_access")] {
            if listed {
                scope.push_str(more);
            }
        }
        let query = form(&[
            ("response_type", "code"),
            ("client_id", &self.client_id),
            ("redirect_uri", &self.redirect_uri),
            ("scope", &scope),
            ("state", &state),
            ("nonce", &nonce),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
        ]);
        let endpoint = &known.authorization_endpoint;
        let join = if endpoint.contains('?') { '&' } else { '?' };
        Ok(Trip { url: format!("{endpoint}{join}{query}"), state, nonce, verifier })
    }

    /// Ends a trip with what the browser brought back.
    pub async fn finish(&self, trip: Trip, back: Return<'_>, now: SystemTime) -> Result<Identity, Failure> {
        if !back.state.is_some_and(|state| same(state, &trip.state)) {
            return Err(failure("the browser did not bring back the state of this sign-in"));
        }
        if let Some(error) = back.error {
            let why = format!("the provider refused the sign-in: {}", error_code(error));
            // The two codes of RFC 6749 that speak of the provider, not of the person.
            let temporary = matches!(error, "server_error" | "temporarily_unavailable");
            return Err(Failure { why, temporary });
        }
        let code = back.code.filter(|code| !code.is_empty() && code.len() <= 4096);
        let code = code.ok_or_else(|| failure("the browser brought back no code from the provider"))?;
        let known = self.known(now).await?;
        let answer = self.exchange(&known, code, &trip.verifier).await?;
        let token = answer.id_token.ok_or_else(|| unavailable("the provider gave no identity token"))?;
        let claims = self.verified(token.expose(), known, now).await?;
        let identity = self.identity(&claims, Some(&trip.nonce), now)?;
        self.allowed(&identity)?;
        Ok(Identity { refresh_token: answer.refresh_token, ..identity })
    }

    /// Asks again about a person, with the token the provider gave. A failure that is not temporary
    /// is its refusal.
    pub async fn renew(&self, refresh_token: &str, now: SystemTime) -> Result<Renewed, Failure> {
        let known = self.known(now).await?;
        let (status, body) = self.ask(&known, vec![("grant_type", "refresh_token"), ("refresh_token", refresh_token)]).await?;
        if status != http::StatusCode::OK {
            let error = error_code(body["error"].as_str().unwrap_or_default());
            let why = format!("the provider did not renew: HTTP {}, {error}", status.as_u16());
            // Only the words that are about this person, in an answer about this request. A wrong
            // secret or a server that fails would otherwise sign the whole company out.
            let no = ["invalid_grant", "access_denied", "interaction_required", "login_required", "consent_required"];
            let refused = matches!(status.as_u16(), 400 | 401 | 403) && no.contains(&error);
            return Err(Failure { why, temporary: !refused });
        }
        if !body.is_object() {
            return Err(unavailable("the provider did not answer with JSON"));
        }
        Ok(Renewed::read(&body))
    }

    /// What a renewed identity token says of the person signed in as `subject`, checked as at a
    /// sign-in but for the nonce.
    ///
    /// A token that does not pass is not believed and says nothing of the person: the failure is
    /// temporary, or a key published late would sign the whole company out. What refuses is a token
    /// that passes and is of somebody else, or outside `access.allowed_groups`.
    pub async fn word(&self, token: &str, subject: &str, now: SystemTime) -> Result<Identity, Failure> {
        let believed = async {
            let known = self.known(now).await?;
            let claims = self.verified(token, known, now).await?;
            self.identity(&claims, None, now)
        };
        let identity = believed.await.map_err(|why| Failure { temporary: true, ..why })?;
        if identity.subject != subject {
            return Err(failure("the identity token is of another person than the one who signed in"));
        }
        self.allowed(&identity)?;
        Ok(identity)
    }

    fn allowed(&self, identity: &Identity) -> Result<(), Failure> {
        match &self.allowed_groups {
            Some(allowed) if !identity.groups.iter().any(|group| allowed.contains(group)) => {
                Err(failure("this person is in none of the groups of access.allowed_groups"))
            }
            _ => Ok(()),
        }
    }

    fn cache(&self) -> std::sync::MutexGuard<'_, Cache> {
        // Nothing panics while holding it, and what it holds is whole at every moment.
        self.cache.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn known(&self, now: SystemTime) -> Result<Arc<Known>, Failure> {
        match self.kept(now) {
            Some(known) => Ok(known),
            None => self.read(now, None).await,
        }
    }

    fn kept(&self, now: SystemTime) -> Option<Arc<Known>> {
        let kept = self.cache().known.clone();
        kept.filter(|known| now.duration_since(known.read_at).is_ok_and(|age| age < KEPT))
    }

    /// Reads the provider again, unless somebody just did: `stale` is what the caller found wanting.
    /// A failure is kept a few seconds, or every sign-in would ask a provider that is down.
    async fn read(&self, now: SystemTime, stale: Option<&Arc<Known>>) -> Result<Arc<Known>, Failure> {
        let _turn = self.reading.lock().await;
        if let Some(known) = self.kept(now).filter(|known| !stale.is_some_and(|stale| Arc::ptr_eq(stale, known))) {
            return Ok(known);
        }
        if let Some((at, why)) = &self.cache().failed
            // Whoever waited for that very reading asked before it failed: no reading lasts a minute.
            && now.duration_since(*at).map_or_else(|before| before.duration() < BETWEEN_READINGS, |age| age < FAILURE_KEPT)
        {
            return Err(unavailable(why.clone()));
        }
        let started = Instant::now();
        // Whatever is wrong with what it serves, the provider could not be read.
        let read = self.fetch(now).await.map(Arc::new).map_err(|why| Failure { temporary: true, ..why });
        let mut cache = self.cache();
        match &read {
            Ok(known) => (cache.known, cache.failed) = (Some(known.clone()), None),
            Err(why) => cache.failed = Some((now + started.elapsed(), why.why.clone())),
        }
        read
    }

    /// The discovery document and the keys.
    async fn fetch(&self, now: SystemTime) -> Result<Known, Failure> {
        let well_known = format!("{}/.well-known/openid-configuration", self.issuer.trim_end_matches('/'));
        let document = self.json(&well_known).await?;
        if document["issuer"].as_str() != Some(self.issuer.as_str()) {
            return Err(failure("the discovery document is of another issuer than identity_provider.issuer"));
        }
        let endpoint = |member: &str| {
            let url = document[member].as_str().filter(|url| !url.contains('#'));
            let url = url.ok_or_else(|| failure(format!("the discovery document gives no {member}")))?;
            self.outbound.check(url).map_err(|why| failure(format!("the discovery document's {member}: {why}")))?;
            Ok::<_, Failure>(url.to_owned())
        };
        let (authorization_endpoint, token_endpoint, jwks_uri) =
            (endpoint("authorization_endpoint")?, endpoint("token_endpoint")?, endpoint("jwks_uri")?);
        let lists = |member: &str, value: &str| document[member].as_array().map(|list| list.iter().any(|v| v.as_str() == Some(value)));
        // `client_secret_basic` is the default when the document says nothing.
        let methods = "token_endpoint_auth_methods_supported";
        let secret_in_form = lists(methods, "client_secret_basic") == Some(false) && lists(methods, "client_secret_post") == Some(true);
        let groups_scope = lists("scopes_supported", "groups") == Some(true);
        let offline_scope = lists("scopes_supported", "offline_access") == Some(true);

        let published = self.json(&jwks_uri).await?;
        let keys = published["keys"].as_array().ok_or_else(|| failure("the provider publishes no list of keys"))?;
        // A key of a kind this server does not know does not hide the others.
        let keys = keys.iter().take(100).filter_map(|key| serde_json::from_value(key.clone()).ok()).collect();

        Ok(Known { read_at: now, authorization_endpoint, token_endpoint, secret_in_form, groups_scope, offline_scope, keys })
    }

    async fn json(&self, url: &str) -> Result<Value, Failure> {
        let request = http::Request::get(url).header("accept", "application/json").body(String::new());
        let request = request.map_err(|_error| failure("an address of the provider cannot be requested"))?;
        let host = request.uri().host().unwrap_or_default().to_owned();
        let answer = self.outbound.send(request).await.map_err(|why| failure(format!("the provider: {why}")))?;
        if answer.status() != http::StatusCode::OK {
            return Err(failure(format!("the provider at {host} answered HTTP {}", answer.status().as_u16())));
        }
        serde_json::from_slice(answer.body()).map_err(|_error| failure(format!("{host} did not answer with JSON")))
    }

    /// Trades the code for the identity token.
    async fn exchange(&self, known: &Known, code: &str, verifier: &str) -> Result<Renewed, Failure> {
        let fields =
            vec![("grant_type", "authorization_code"), ("code", code), ("redirect_uri", &self.redirect_uri), ("code_verifier", verifier)];
        let (status, body) = self.ask(known, fields).await?;
        if status != http::StatusCode::OK {
            let error = error_code(body["error"].as_str().unwrap_or_default());
            let why = format!("the provider refused the code: HTTP {}, {error}", status.as_u16());
            // Only a `4xx` is an answer about this sign-in, and not one that says to come later.
            let temporary = !status.is_client_error() || matches!(status.as_u16(), 408 | 429);
            return Err(Failure { why, temporary });
        }
        Ok(Renewed::read(&body))
    }

    /// Sends the token endpoint a form, with the client's secret, and reads what it answers.
    async fn ask<'a>(&'a self, known: &Known, mut fields: Vec<(&'a str, &'a str)>) -> Result<(http::StatusCode, Value), Failure> {
        fields.push(("client_id", &self.client_id));
        let mut request = http::Request::post(&known.token_endpoint)
            .header("accept", "application/json")
            .header("content-type", "application/x-www-form-urlencoded");
        if known.secret_in_form {
            fields.push(("client_secret", self.client_secret.expose()));
        } else {
            let pair = format!("{}:{}", encoded(&self.client_id), encoded(self.client_secret.expose()));
            request = request.header("authorization", format!("Basic {}", STANDARD.encode(pair)));
        }
        let request = request.body(form(&fields)).map_err(|_error| failure("the token request cannot be made"))?;
        let answer = self.outbound.send(request).await.map_err(|why| unavailable(format!("the provider: {why}")))?;
        Ok((answer.status(), serde_json::from_slice(answer.body()).unwrap_or_default()))
    }

    /// The claims of the token, once its signature is checked with a key the provider publishes.
    async fn verified(&self, token: &str, mut known: Arc<Known>, now: SystemTime) -> Result<Value, Failure> {
        let header = jsonwebtoken::decode_header(token).ok().filter(|header| ACCEPTED.contains(&header.alg));
        let header =
            header.ok_or_else(|| failure("the identity token cannot be read, or is signed with an algorithm that is not accepted"))?;
        let kid = header.kid.as_deref();
        if signing_key(&known.keys, kid).is_none() && self.may_read_again(&known, now) {
            known = self.read(now, Some(&known)).await?;
        }
        let key = signing_key(&known.keys, kid)
            .ok_or_else(|| failure("the identity token is signed with a key the provider does not publish"))?;
        // Both are written with the names of the JOSE registry.
        if key.common.key_algorithm.is_some_and(|alg| json!(alg) != json!(header.alg)) {
            return Err(failure("the identity token is signed with another algorithm than its key's"));
        }
        // The claims are checked here, against the time given: the library only checks the signature.
        let mut signature_only = Validation::new(header.alg);
        signature_only.required_spec_claims.clear();
        signature_only.validate_exp = false;
        signature_only.validate_aud = false;
        DecodingKey::from_jwk(key)
            .and_then(|key| jsonwebtoken::decode::<Value>(token, &key, &signature_only))
            .map(|data| data.claims)
            .map_err(|_error| failure("the signature of the identity token is wrong"))
    }

    fn may_read_again(&self, known: &Known, now: SystemTime) -> bool {
        let mut cache = self.cache();
        let last = cache.asked_again.map_or(known.read_at, |asked| asked.max(known.read_at));
        let may = now.duration_since(last).is_ok_and(|age| age >= BETWEEN_READINGS);
        if may {
            cache.asked_again = Some(now);
        }
        may
    }

    fn identity(&self, claims: &Value, nonce: Option<&str>, now: SystemTime) -> Result<Identity, Failure> {
        let refuse = |why: &str| Err(failure(format!("the identity token {why}")));
        if claims["iss"].as_str() != Some(self.issuer.as_str()) {
            return refuse("is of another issuer");
        }
        // No other audience is trusted, so a token also meant for someone else is refused.
        let ours = |value: &Value| value.as_str() == Some(self.client_id.as_str());
        let audience = &claims["aud"];
        if !ours(audience) && !audience.as_array().is_some_and(|all| !all.is_empty() && all.iter().all(ours)) {
            return refuse("is for another audience");
        }
        if claims.get("azp").is_some_and(|party| !ours(party)) {
            return refuse("names another authorized party");
        }
        let now = now.duration_since(UNIX_EPOCH).map_or(u64::MAX, |since| since.as_secs());
        let latest = now.saturating_add(TOLERANCE) as f64;
        let earliest = now.saturating_sub(TOLERANCE) as f64;
        if !claims["exp"].as_f64().is_some_and(|expiry| expiry > earliest) {
            return refuse("has expired, or says no expiry");
        }
        let from_the_future = |claim: &Value| !claim.as_f64().is_some_and(|time| time <= latest);
        if from_the_future(&claims["iat"]) || claims.get("nbf").is_some_and(from_the_future) {
            return refuse("is from the future, or says no time of issue");
        }
        if nonce.is_some_and(|nonce| !claims["nonce"].as_str().is_some_and(|theirs| same(theirs, nonce))) {
            return refuse("does not carry the nonce of this sign-in");
        }
        // The key of a person: refused rather than cleaned, which could turn it into another's.
        let Some(subject) = claims["sub"].as_str().filter(|sub| sub.len() <= 255 && is_one_clean_line(sub)) else {
            return refuse("has no usable subject");
        };

        let groups = self.groups(claims)?;
        let text = |claim: &str, most: usize| claims[claim].as_str().map(|t| cleaned(t, most)).filter(|t| !t.is_empty());
        Ok(Identity {
            issuer: self.issuer.clone(),
            subject: subject.to_owned(),
            name: text("name", 200).or_else(|| text("preferred_username", 200)),
            email: text("email", 254).map(|address| Email { address, verified: claims["email_verified"] == Value::Bool(true) }),
            may_administer_server: self.admin_group.as_ref().is_some_and(|admins| groups.contains(admins)),
            in_creator_group: groups.iter().any(|group| self.project_creators.contains(group)),
            groups,
            refresh_token: None,
        })
    }

    fn groups(&self, claims: &Value) -> Result<Vec<String>, Failure> {
        // Read as "no group", a list left out would silently take a person's rights away.
        let names = &claims["_claim_names"];
        let elsewhere = !names[self.groups_claim.as_str()].is_null() || !names["groups"].is_null();
        let has_groups = claims.get("hasgroups").is_some_and(|value| value != false && value != "false");
        if elsewhere || has_groups {
            return Err(failure(
                "the provider left the groups out of the identity token because a person has too many groups: make \
                 it send only the groups this server needs",
            ));
        }
        let unreadable = || failure(format!("the groups claim is not a list of at most {MOST_GROUPS} group names"));
        let all: Vec<&str> = match &claims[self.groups_claim.as_str()] {
            Value::Null => Vec::new(),
            Value::String(one) => vec![one],
            Value::Array(all) if all.len() <= MOST_GROUPS => all.iter().map(Value::as_str).collect::<Option<_>>().ok_or_else(unreadable)?,
            _ => return Err(unreadable()),
        };
        // A name that is not one clean line matches no configured group: left out, never altered.
        let usable = |group: &&str| group.chars().count() <= 256 && is_one_clean_line(group);
        Ok(all.into_iter().filter(usable).map(str::to_owned).collect())
    }
}

fn signing_key<'a>(keys: &'a [Jwk], kid: Option<&str>) -> Option<&'a Jwk> {
    let mut signing = keys.iter().filter(|key| key.common.public_key_use.as_ref().is_none_or(|used| *used == PublicKeyUse::Signature));
    match kid {
        Some(kid) => signing.find(|key| key.common.key_id.as_deref() == Some(kid)),
        // Without an id, only a provider with a single key says which one it used.
        None => signing.next().filter(|_| signing.next().is_none()),
    }
}

/// 256 bits from the system's random source.
pub(crate) fn random() -> Result<String, Failure> {
    let mut bytes = [0; 32];
    aws_lc_rs::rand::fill(&mut bytes).map_err(|_error| unavailable("the system gave no random bytes"))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// Compared in a time that does not depend on where they differ.
pub(crate) fn same(theirs: &str, ours: &str) -> bool {
    verify_slices_are_equal(theirs.as_bytes(), ours.as_bytes()).is_ok()
}

/// The codes of RFC 6749 and OpenID Connect. Any other word was chosen by whoever sent it, and
/// is not written in the log.
const ERROR_CODES: [&str; 18] = [
    "access_denied",
    "account_selection_required",
    "consent_required",
    "interaction_required",
    "invalid_client",
    "invalid_grant",
    "invalid_request",
    "invalid_request_object",
    "invalid_request_uri",
    "invalid_scope",
    "login_required",
    "registration_not_supported",
    "request_not_supported",
    "request_uri_not_supported",
    "server_error",
    "temporarily_unavailable",
    "unauthorized_client",
    "unsupported_grant_type",
];

/// An OAuth error code, or words of our own when it does not look like one.
fn error_code(error: &str) -> &str {
    if ERROR_CODES.contains(&error) { error } else { "with no known error code" }
}

pub(crate) fn encoded(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

fn form(fields: &[(&str, &str)]) -> String {
    let pairs: Vec<_> = fields.iter().map(|(name, value)| format!("{name}={}", encoded(value))).collect();
    pairs.join("&")
}

fn is_one_clean_line(text: &str) -> bool {
    !text.is_empty() && !text.chars().any(is_unclean)
}
