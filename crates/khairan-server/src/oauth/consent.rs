//! The person lets the app sign in (docs/design.md, section 5). The provider said who they are, and
//! the server gives the app nothing before they press « Autoriser » on a page of its own: another
//! program of their computer cannot sign in through the session their browser has, unseen.
//!
//! What waits for the press is in memory, bounded, tied to the browser and to one sign-in, and taken
//! once. It opens nothing: no code exists before the press. The same press of the same browser is
//! given the same answer again for two seconds, no other: it is the second click of a double click.

use std::sync::Arc;
use std::time::SystemTime;

use axum::body::Bytes;
use axum::extract::{RawQuery, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse as _, Response};

use super::waiting::CONSENT_LASTS;
use super::{
    Asked, Grant, Parameters, Server, cookies, count_sign_in, document, escaped, form_of, is_base64url, known, page, prefers_french,
    redirect, refused_sign_in, see_other, sha256,
};
use crate::api::{form_from_here, kind_of};
use crate::http::{ConsentPage, Line};
use crate::sign_in::{Failure, Identity, random};

/// The page and where its form goes.
pub(super) const CONSENT_PATH: &str = "/oauth/consent";
/// How the page is drawn: a file, since the page allows no inline style.
pub(super) const CONSENT_STYLE_PATH: &str = "/oauth/consent.css";
/// Ties what waits to the browser that was asked. Two pages open in one browser share it.
const COOKIE: &str = "__Host-khairan-consent";

const STYLE: &str = ":root{color-scheme:light dark;background:Canvas;color:CanvasText}\n\
                     body{font:1rem/1.5 system-ui,sans-serif;margin:0;padding:1rem;overflow-wrap:anywhere}\n\
                     main{max-width:32rem;margin:2rem auto}\n\
                     form{display:flex;flex-wrap:wrap;gap:1rem}\n\
                     button{font:inherit;padding:.5rem 1.25rem;background:Canvas;color:CanvasText;border:1px solid;border-radius:.375rem}\n";

/// What waits for a press.
pub(super) struct Asking {
    /// The SHA-256 of the browser's cookie.
    cookie: [u8; 32],
    grant: Grant,
    /// The app's own `state`, given back with the answer.
    state: String,
}

/// One button of one page, in one browser.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Press {
    request: [u8; 32],
    cookie: [u8; 32],
    allows: bool,
}

/// The end of the app's trip: the person is asked, or the app is told why not.
pub(super) async fn ask(
    server: &Server,
    headers: &HeaderMap,
    identity: Result<Identity, Failure>,
    app: Asked,
    now: SystemTime,
) -> Response {
    let (mut identity, request) = match identity.and_then(|identity| Ok((identity, random()?))) {
        Ok(vouched) => vouched,
        Err(why) => {
            (server.log)(Line::warn("sign_in_not_completed").said("why", why.for_log()));
            let error = if why.is_temporary() { "temporarily_unavailable" } else { "access_denied" };
            let back = back(&app.redirect_uri, &app.state, ("error", error));
            return if why.is_temporary() { back } else { refused_sign_in(back) };
        }
    };
    // A browser that has the cookie of another page keeps it, so that both can be answered.
    let kept = cookies(headers, COOKIE).find(|value| value.len() == 43 && is_base64url(value)).map(str::to_owned);
    let Ok(cookie) = kept.map_or_else(random, Ok) else {
        return back(&app.redirect_uri, &app.state, ("error", "temporarily_unavailable"));
    };
    let said = std::mem::take(&mut identity.groups);
    let groups = match server.data.run(move |store| store.chosen_among(said)).await {
        Ok(groups) => groups,
        // Not "in no group", which would take the person's roles away: no sign-in.
        Err(why) => {
            let mut back = back(&app.redirect_uri, &app.state, ("error", "temporarily_unavailable"));
            back.extensions_mut().insert(kind_of(&why));
            return back;
        }
    };
    let owner = format!("{}\0{}", identity.issuer, identity.subject);
    let grant = Grant {
        issuer: identity.issuer,
        subject: identity.subject,
        name: identity.name,
        email: identity.email.map(|email| email.address),
        administrator: identity.may_administer_server,
        creator: identity.in_creator_group,
        groups,
        provider_token: identity.refresh_token,
        redirect_uri: app.redirect_uri,
        challenge: app.challenge,
    };
    let asking = Asking { cookie: sha256(&cookie), grant, state: app.state };
    server.waiting().consents.keep(sha256(&request), owner, now, asking);
    let set = format!("{COOKIE}={cookie}; Path=/; Max-Age={}; Secure; HttpOnly; SameSite=Lax", CONSENT_LASTS.as_secs());
    // A page of its own address, so that reloading it shows it again.
    ([(header::SET_COOKIE, set)], see_other(format!("{CONSENT_PATH}?request={request}"))).into_response()
}

/// Whether this browser is the one that was asked.
fn asked_here(headers: &HeaderMap, asking: &Asking) -> bool {
    cookies(headers, COOKIE).any(|cookie| sha256(cookie) == asking.cookie)
}

/// The page is gone: answered, left too long, another browser's, or the server started again.
fn gone(server: &Server, headers: &HeaderMap) -> Response {
    let (title, said) = match prefers_french(headers) {
        true => (
            "Cette demande n'est plus valable",
            "Elle a déjà reçu une réponse ou a attendu trop longtemps. Revenez dans Khairan : si vous n'y êtes pas connecté, recommencez.",
        ),
        false => (
            "This request is no longer valid",
            "It was already answered, or it waited too long. Go back to Khairan: if you are not signed in there, start again.",
        ),
    };
    (server.log)(Line::warn("sign_in_refused").said("why", "no sign-in of this browser waits for this press"));
    refused_sign_in(document(headers, StatusCode::BAD_REQUEST, title, "", &format!("<p>{said}</p>\n")))
}

pub(super) async fn show(State(server): State<Arc<Server>>, headers: HeaderMap, RawQuery(query): RawQuery) -> Response {
    let query = Parameters::read(&query.unwrap_or_default());
    let request = query.as_ref().and_then(|query| query.one("request")).filter(|r| r.len() == 43 && is_base64url(r));
    let now = (server.clock)();
    let found = request.and_then(|request| {
        let waiting = server.waiting();
        let asking = waiting.consents.show(&sha256(request), now).filter(|asking| asked_here(&headers, asking))?;
        let who = asking.grant.name.clone().or_else(|| asking.grant.email.clone());
        Some((request, who, asking.grant.redirect_uri.clone()))
    });
    let Some((request, who, redirect_uri)) = found else { return gone(&server, &headers) };
    let company = &server.company;
    let french = prefers_french(&headers);
    let who = who.map(|who| format!("<strong><bdi>{}</bdi></strong>", escaped(&who)));
    let who = who.unwrap_or_else(|| {
        let unnamed = if french { "un compte sans nom dans l'annuaire" } else { "an account the directory gives no name" };
        unnamed.to_owned()
    });
    let (title, asks, may, refuse, allow, deny) = match french {
        true => (
            "Autoriser Khairan à se connecter ?",
            format!("L'application Khairan de cet ordinateur demande à se connecter à {company} en tant que {who}."),
            "Elle pourra lire et partager tout ce que vous pouvez y lire et y partager.",
            "Si vous ne venez pas d'appuyer sur « Se connecter » dans Khairan, refusez.",
            "Autoriser",
            "Refuser",
        ),
        false => (
            "Allow Khairan to sign in?",
            format!("The Khairan app on this computer asks to sign in to {company} as {who}."),
            "It will be able to read and share whatever you can read and share there.",
            "If you did not just press “Sign in” in Khairan, refuse.",
            "Allow",
            "Refuse",
        ),
    };
    let body = format!(
        "<p>{asks}</p>\n<p>{may}</p>\n<p>{refuse}</p>\n\
         <form method=\"post\" action=\"{CONSENT_PATH}\">\n<input type=\"hidden\" name=\"request\" value=\"{request}\">\n\
         <button name=\"answer\" value=\"allow\">{allow}</button>\n<button name=\"answer\" value=\"refuse\">{deny}</button>\n</form>\n"
    );
    let head = format!("<link rel=\"stylesheet\" href=\"{CONSENT_STYLE_PATH}\">\n");
    let mut response = document(&headers, StatusCode::OK, title, &head, &body);
    // Where the app listens, without the path: the address was checked when the trip started.
    let app = redirect_uri.strip_suffix("/callback").unwrap_or_default().to_owned();
    response.extensions_mut().insert(ConsentPage { app });
    response
}

pub(super) async fn style() -> Response {
    ([(header::CONTENT_TYPE, "text/css; charset=utf-8")], STYLE).into_response()
}

/// The press. Only a form of this server's page, from the browser that was asked, takes what waits.
pub(super) async fn answer(State(server): State<Arc<Server>>, headers: HeaderMap, body: Bytes) -> Response {
    if !form_from_here(&headers, &server.origin) {
        (server.log)(Line::warn("sign_in_refused").said("why", "a press that did not come from a page of this server"));
        return refused_sign_in(page(&server.company, &headers, StatusCode::FORBIDDEN));
    }
    let form = form_of(&headers, &body);
    let pressed = form.as_ref().and_then(|form| Some((form.one("request")?, form.one("answer")?)));
    let Some((request, answer @ ("allow" | "refuse"))) = pressed else {
        return page(&server.company, &headers, StatusCode::BAD_REQUEST);
    };
    let (request, allows) = (sha256(request), answer == "allow");
    let now = (server.clock)();
    let taken = {
        let mut waiting = server.waiting();
        let taken = waiting.consents.take(&request, now, |asking| asked_here(&headers, asking));
        if taken.is_none() {
            // The second click of a double click: the same answer, for the browser that dropped the first.
            let mut presses = cookies(&headers, COOKIE).map(|cookie| Press { request, cookie: sha256(cookie), allows });
            if let Some(location) = presses.find_map(|press| waiting.pressed.again(&press, now)) {
                return see_other(location.to_owned());
            }
        }
        taken
    };
    let Some(Asking { cookie, grant, state }) = taken else { return gone(&server, &headers) };
    let response = decide(&server, grant, &state, allows, now).await;
    if let Some(location) = response.headers().get(header::LOCATION).and_then(|location| location.to_str().ok()) {
        server.waiting().pressed.keep(Press { request, cookie, allows }, (server.clock)(), location.to_owned());
    }
    response
}

/// What the app is told of the press: a code, or why there is none.
async fn decide(server: &Server, grant: Grant, state: &str, allows: bool, now: SystemTime) -> Response {
    let redirect_uri = grant.redirect_uri.clone();
    let denied = |why: &str| {
        (server.log)(Line::warn("sign_in_not_completed").said("why", why));
        refused_sign_in(back(&redirect_uri, state, ("error", "access_denied")))
    };
    if !allows {
        return denied("the person refused to let the app sign in");
    }
    let failed = || back(&redirect_uri, state, ("error", "temporarily_unavailable"));
    let person = match known(server, &grant.issuer, &grant.subject).await {
        Ok(Some((_, true))) => return denied("this account is closed"),
        Ok(known) => known.map(|(person, _)| person),
        Err(why) => {
            let mut response = failed();
            response.extensions_mut().insert(kind_of(&why));
            return response;
        }
    };
    if let Err(over) = count_sign_in(server, &grant.issuer, &grant.subject, person, now) {
        return over.on(failed());
    }
    let Ok(code) = random() else { return failed() };
    let owner = format!("{}\0{}", grant.issuer, grant.subject);
    // The clock again: the code's minute starts now.
    server.waiting().codes.keep(sha256(&code), owner, (server.clock)(), grant);
    back(&redirect_uri, state, ("code", &code))
}

/// Back to the app with its `state`.
fn back(redirect_uri: &str, state: &str, answer: (&str, &str)) -> Response {
    redirect(redirect_uri, &[answer, ("state", state)])
}
