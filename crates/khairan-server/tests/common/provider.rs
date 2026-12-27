//! A made-up OpenID Connect provider on a loopback port, with a certificate of a made-up authority.
//! It behaves unless a test tells it how not to.

use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::{Arc, Mutex};

use aws_lc_rs::digest::{SHA256, digest};
use axum::Router;
use axum::body::Body;
use axum::extract::{RawQuery, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use jsonwebtoken::jwk::Jwk;
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use khairan_server::http::{Limits, serve};
use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::rustls::pki_types::{PrivateKeyDer, ServerName};
use tokio_rustls::rustls::{ClientConfig, RootCertStore, ServerConfig};
use tokio_rustls::{TlsAcceptor, TlsConnector};

/// The time every sign-in of the tests happens at, in seconds.
pub(crate) const NOW: u64 = 1_798_000_000;
pub(crate) const HOST: &str = "id.orbis.example";
pub(crate) const KEYS_HOST: &str = "keys.orbis.example";
pub(crate) const CLIENT_ID: &str = "khairan-server";
pub(crate) const SECRET: &str = "made-up secret:+/";

/// A signing key and what the provider publishes of it.
#[derive(Clone)]
pub(crate) struct Key {
    algorithm: Algorithm,
    pub(crate) kid: &'static str,
    private: EncodingKey,
    public_pem: String,
}

impl Key {
    pub(crate) fn rsa(kid: &'static str) -> Self {
        let pair = KeyPair::generate_for(&rcgen::PKCS_RSA_SHA256).unwrap();
        // The library wants the PKCS#1 key that the PKCS#8 one wraps after a header of this length.
        let private = EncodingKey::from_rsa_der(&pair.serialize_der()[26..]);
        Self { algorithm: Algorithm::RS256, kid, private, public_pem: pair.public_key_pem() }
    }

    pub(crate) fn ec(kid: &'static str) -> Self {
        let pair = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let private = EncodingKey::from_ec_der(&pair.serialize_der());
        Self { algorithm: Algorithm::ES256, kid, private, public_pem: pair.public_key_pem() }
    }

    fn published(&self) -> Value {
        let mut jwk = serde_json::to_value(Jwk::from_encoding_key(&self.private, self.algorithm).unwrap()).unwrap();
        jwk["kid"] = json!(self.kid);
        jwk["use"] = json!("sig");
        jwk
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Signature {
    Right,
    /// Another key under the published key's id.
    OtherKey,
    None,
    /// HMAC keyed with the public key, which anybody can read.
    PublicKeyAsSecret,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Discovery {
    Right,
    Redirect,
    TooLarge,
    NeverEnds,
    Down,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum TokenEndpoint {
    Right,
    Answers(u16, &'static str),
    NeverAnswers,
    /// Answers as it should, after longer than a request usually waits.
    #[allow(dead_code, reason = "each test binary uses a part of the fake provider")]
    Late,
}

pub(crate) struct Behaviour {
    pub(crate) token_endpoint: TokenEndpoint,
    pub(crate) key: Key,
    pub(crate) signature: Signature,
    /// Signs with a key that the list of keys does not hold yet.
    pub(crate) unpublished: Option<Key>,
    pub(crate) discovery: Discovery,
    /// Replaces members of the discovery document.
    pub(crate) discovery_changes: Value,
    /// Who signs in.
    pub(crate) person: Value,
    /// Who else may: a browser that sends the cookie `person=<key>` signs in as that one.
    pub(crate) people: HashMap<String, Value>,
    /// Replaces claims of the identity token; `null` removes one.
    pub(crate) claim_changes: Value,
    /// The algorithm the published key says it is for, when not the one it signs with.
    pub(crate) declared_algorithm: Option<&'static str>,
    /// What the published key says it is used for, when not signatures.
    pub(crate) declared_use: Option<&'static str>,
    /// Whether a sign-in comes with a refresh token.
    pub(crate) refresh_tokens: bool,
    /// Whether each use of a refresh token gives another in its place.
    pub(crate) rotates: bool,
    /// Whether a refresh is answered with an identity token.
    pub(crate) refresh_identity: bool,
}

#[derive(Default)]
pub(crate) struct Seen {
    pub(crate) discovery_reads: usize,
    pub(crate) key_reads: usize,
    pub(crate) token_requests: usize,
    pub(crate) last_code: String,
    pub(crate) last_scope: String,
    pub(crate) refreshes: usize,
    /// The refresh tokens that work, with whose they are.
    pub(crate) refresh_tokens: HashMap<String, Option<Value>>,
    issued: usize,
    codes: HashMap<String, Grant>,
}

struct Grant {
    nonce: String,
    challenge: String,
    redirect_uri: String,
    person: Option<Value>,
    used: bool,
}

#[derive(Clone)]
struct Shared {
    issuer: String,
    behaviour: Arc<Mutex<Behaviour>>,
    seen: Arc<Mutex<Seen>>,
}

pub(crate) struct Fake {
    pub(crate) issuer: String,
    pub(crate) authority_pem: String,
    shared: Shared,
    client: Arc<ClientConfig>,
    port: u16,
}

pub(crate) fn lea() -> Value {
    json!({ "sub": "7f3a", "name": "Léa Martin", "email": "lea.martin@orbis.example", "email_verified": true,
            "groups": ["staff", "khairan-admins"] })
}

fn pairs(text: &str) -> HashMap<String, String> {
    let decode = |part: &str| {
        let mut bytes = Vec::new();
        let mut rest = part.bytes();
        while let Some(byte) = rest.next() {
            match byte {
                b'+' => bytes.push(b' '),
                b'%' => {
                    let hex = [rest.next().unwrap(), rest.next().unwrap()];
                    bytes.push(u8::from_str_radix(std::str::from_utf8(&hex).unwrap(), 16).unwrap());
                }
                byte => bytes.push(byte),
            }
        }
        String::from_utf8(bytes).unwrap()
    };
    text.split('&').filter_map(|pair| pair.split_once('=')).map(|(k, v)| (decode(k), decode(v))).collect()
}

fn json_answer(status: StatusCode, value: &Value) -> Response {
    (status, [(header::CONTENT_TYPE, "application/json")], value.to_string()).into_response()
}

async fn discovery(State(shared): State<Shared>) -> Response {
    shared.seen.lock().unwrap().discovery_reads += 1;
    let (mode, changes) = {
        let behaviour = shared.behaviour.lock().unwrap();
        (behaviour.discovery, behaviour.discovery_changes.clone())
    };
    let issuer = &shared.issuer;
    let mut document = json!({
        "issuer": issuer,
        "authorization_endpoint": format!("{issuer}/authorize"),
        "token_endpoint": format!("{issuer}/token"),
        "jwks_uri": format!("{issuer}/keys"),
    });
    for (key, value) in changes.as_object().into_iter().flatten() {
        document[key] = value.clone();
    }
    match mode {
        Discovery::Right => json_answer(StatusCode::OK, &document),
        Discovery::Redirect => (StatusCode::FOUND, [(header::LOCATION, "https://elsewhere.example/")]).into_response(),
        Discovery::TooLarge => {
            document["padding"] = json!("x".repeat(2 * 1024 * 1024));
            json_answer(StatusCode::OK, &document)
        }
        Discovery::NeverEnds => Body::from_stream(futures_util::stream::pending::<Result<Vec<u8>, Infallible>>()).into_response(),
        Discovery::Down => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

async fn authorize(State(shared): State<Shared>, headers: HeaderMap, RawQuery(query): RawQuery) -> Response {
    let query = pairs(&query.unwrap());
    assert_eq!(query["response_type"], "code");
    assert_eq!(query["client_id"], CLIENT_ID);
    assert_eq!(query["code_challenge_method"], "S256");
    assert!(query["scope"].split(' ').any(|scope| scope == "openid"), "{query:?}");
    let cookie = headers.get(header::COOKIE).and_then(|value| value.to_str().ok()?.split("; ").find_map(|c| c.strip_prefix("person=")));
    let person = cookie.map(|key| shared.behaviour.lock().unwrap().people[key].clone());
    let mut seen = shared.seen.lock().unwrap();
    seen.last_scope.clone_from(&query["scope"]);
    let code = format!("made-up-code-{}", seen.codes.len() + 1);
    let grant = Grant {
        nonce: query["nonce"].clone(),
        challenge: query["code_challenge"].clone(),
        redirect_uri: query["redirect_uri"].clone(),
        person,
        used: false,
    };
    seen.codes.insert(code.clone(), grant);
    seen.last_code.clone_from(&code);
    let back = format!("{}?code={code}&state={}", query["redirect_uri"], query["state"]);
    (StatusCode::FOUND, [(header::LOCATION, back)]).into_response()
}

async fn token(State(shared): State<Shared>, headers: HeaderMap, body: String) -> Response {
    let form = pairs(&body);
    let refused = |error: &str| json_answer(StatusCode::BAD_REQUEST, &json!({ "error": error }));
    let basic = headers.get(header::AUTHORIZATION).map(|value| {
        let encoded = value.to_str().unwrap().strip_prefix("Basic ").unwrap();
        let decoded = String::from_utf8(STANDARD.decode(encoded).unwrap()).unwrap();
        let (id, secret) = decoded.split_once(':').unwrap();
        pairs(&format!("id={id}&secret={secret}"))
    });
    let (id, secret) = match &basic {
        Some(basic) => (basic.get("id"), basic.get("secret")),
        None => (form.get("client_id"), form.get("client_secret")),
    };
    if id.map(String::as_str) != Some(CLIENT_ID) || secret.map(String::as_str) != Some(SECRET) {
        return refused("invalid_client");
    }
    let mode = shared.behaviour.lock().unwrap().token_endpoint;
    match mode {
        TokenEndpoint::Right => {}
        TokenEndpoint::Answers(status, body) => return (StatusCode::from_u16(status).unwrap(), body).into_response(),
        TokenEndpoint::NeverAnswers => std::future::pending().await,
        TokenEndpoint::Late => tokio::time::sleep(std::time::Duration::from_millis(3_500)).await,
    }
    let mut seen = shared.seen.lock().unwrap();
    let behaviour = shared.behaviour.lock().unwrap();
    let refreshing = form["grant_type"] == "refresh_token";
    let mut claims = json!({ "iss": shared.issuer, "aud": CLIENT_ID, "iat": NOW, "exp": NOW + 300 });
    let (person, give) = if refreshing {
        seen.refreshes += 1;
        let Some(person) = seen.refresh_tokens.get(&form["refresh_token"]).cloned() else { return refused("invalid_grant") };
        if behaviour.rotates {
            seen.refresh_tokens.remove(&form["refresh_token"]);
        }
        (person, behaviour.rotates)
    } else {
        seen.token_requests += 1;
        let Some(grant) = seen.codes.get_mut(&form["code"]).filter(|grant| !grant.used) else { return refused("invalid_grant") };
        grant.used = true;
        let challenge = URL_SAFE_NO_PAD.encode(digest(&SHA256, form["code_verifier"].as_bytes()));
        if form["grant_type"] != "authorization_code" || challenge != grant.challenge || form["redirect_uri"] != grant.redirect_uri {
            return refused("invalid_grant");
        }
        claims["nonce"] = json!(grant.nonce);
        (grant.person.clone(), behaviour.refresh_tokens)
    };
    let mut answer = json!({ "access_token": "unused", "token_type": "Bearer" });
    if give {
        seen.issued += 1;
        let token = format!("made-up-provider-refresh-{}", seen.issued);
        answer["refresh_token"] = json!(token);
        seen.refresh_tokens.insert(token, person.clone());
    }
    for changes in [person.as_ref().unwrap_or(&behaviour.person), &behaviour.claim_changes] {
        for (key, value) in changes.as_object().into_iter().flatten() {
            if value.is_null() {
                claims.as_object_mut().unwrap().remove(key);
            } else {
                claims[key] = value.clone();
            }
        }
    }
    if refreshing && !behaviour.refresh_identity {
        return json_answer(StatusCode::OK, &answer);
    }
    let key = behaviour.unpublished.as_ref().unwrap_or(&behaviour.key);
    let sign = |algorithm, private: &EncodingKey| {
        let mut header = Header::new(algorithm);
        header.kid = Some(key.kid.to_owned());
        jsonwebtoken::encode(&header, &claims, private).unwrap()
    };
    let id_token = match behaviour.signature {
        Signature::Right => sign(key.algorithm, &key.private),
        Signature::OtherKey => sign(Algorithm::ES256, &Key::ec(key.kid).private),
        Signature::PublicKeyAsSecret => sign(Algorithm::HS256, &EncodingKey::from_secret(key.public_pem.as_bytes()).unwrap()),
        Signature::None => {
            let header = json!({ "alg": "none", "kid": key.kid }).to_string();
            format!("{}.{}.", URL_SAFE_NO_PAD.encode(header), URL_SAFE_NO_PAD.encode(claims.to_string()))
        }
    };
    answer["id_token"] = json!(id_token);
    json_answer(StatusCode::OK, &answer)
}

async fn keys(State(shared): State<Shared>) -> Response {
    shared.seen.lock().unwrap().key_reads += 1;
    let published = {
        let behaviour = shared.behaviour.lock().unwrap();
        let mut published = behaviour.key.published();
        if let Some(declared) = behaviour.declared_algorithm {
            published["alg"] = json!(declared);
        }
        if let Some(declared) = behaviour.declared_use {
            published["use"] = json!(declared);
        }
        published
    };
    // A provider may publish kinds of keys this server does not know.
    json_answer(StatusCode::OK, &json!({ "keys": [{ "kty": "made-up", "kid": "other" }, published] }))
}

/// A server certificate for `names`, signed by a made-up authority made for it.
pub(crate) fn certified(names: Vec<String>) -> (ServerConfig, CertifiedIssuer<'static, KeyPair>) {
    let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let authority = CertifiedIssuer::self_signed(params, KeyPair::generate().unwrap()).unwrap();
    let pair = KeyPair::generate().unwrap();
    let certificate = CertificateParams::new(names).unwrap().signed_by(&pair, &authority).unwrap();
    let provider = Arc::new(tokio_rustls::rustls::crypto::aws_lc_rs::default_provider());
    let tls = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![certificate.der().clone()], PrivateKeyDer::try_from(pair.serialize_der()).unwrap())
        .unwrap();
    (tls, authority)
}

pub(crate) async fn start(key: Key) -> Fake {
    let (tls, authority) = certified(vec![HOST.to_owned(), KEYS_HOST.to_owned()]);
    let provider = Arc::new(tokio_rustls::rustls::crypto::aws_lc_rs::default_provider());
    let mut roots = RootCertStore::empty();
    roots.add(authority.der().clone()).unwrap();
    let client = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let issuer = format!("https://{HOST}:{port}");
    let shared = Shared {
        issuer: issuer.clone(),
        behaviour: Arc::new(Mutex::new(Behaviour {
            key,
            signature: Signature::Right,
            unpublished: None,
            discovery: Discovery::Right,
            token_endpoint: TokenEndpoint::Right,
            discovery_changes: json!({}),
            person: lea(),
            people: HashMap::new(),
            claim_changes: json!({}),
            declared_algorithm: None,
            declared_use: None,
            refresh_tokens: false,
            rotates: false,
            refresh_identity: true,
        })),
        seen: Arc::default(),
    };
    let router = Router::new()
        .route("/.well-known/openid-configuration", get(discovery))
        .route("/authorize", get(authorize))
        .route("/token", post(token))
        .route("/keys", get(keys))
        .with_state(shared.clone());
    let acceptor = TlsAcceptor::from(Arc::new(tls));
    tokio::spawn(serve(listener, router, Some(acceptor), Limits::default(), std::future::pending()));
    Fake { issuer, authority_pem: authority.pem(), shared, client: Arc::new(client), port }
}

impl Fake {
    pub(crate) fn behave(&self, change: impl FnOnce(&mut Behaviour)) {
        change(&mut self.shared.behaviour.lock().unwrap());
    }

    pub(crate) fn seen<T>(&self, read: impl FnOnce(&Seen) -> T) -> T {
        read(&self.shared.seen.lock().unwrap())
    }

    /// The person's browser: opens the address and returns what the provider sends it back with.
    pub(crate) async fn browse(&self, url: &str) -> HashMap<String, String> {
        let path = url.strip_prefix(&self.issuer).expect("the person is sent to the provider");
        let stream = TcpStream::connect(("127.0.0.1", self.port)).await.unwrap();
        let name = ServerName::try_from(HOST).unwrap();
        let mut stream = TlsConnector::from(self.client.clone()).connect(name, stream).await.unwrap();
        let request = format!("GET {path} HTTP/1.1\r\nHost: {HOST}\r\nConnection: close\r\n\r\n");
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut answer = String::new();
        let _ = stream.read_to_string(&mut answer).await;
        let location = answer.lines().find_map(|line| line.strip_prefix("location: ")).expect(&answer);
        pairs(location.split_once('?').unwrap().1)
    }
}
