//! The web application: static files built from `web/`, kept in the binary (`build.rs`).
//!
//! **No path of the disk is ever made from a request**: a request's path is only compared with the
//! names of the files that were built.

use axum::Router;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse as _, Response};

use crate::http;

/// One built file: its path as it is asked for, its bytes, and their gzip copy when there is one.
#[derive(Debug)]
pub struct File {
    pub path: &'static str,
    pub body: &'static [u8],
    pub gzip: Option<&'static [u8]>,
}

/// What `web/dist` held when the server was compiled. Empty when it was not built, which only a
/// debug build allows.
pub static BUILT: &[File] = include!(concat!(env!("OUT_DIR"), "/pages.rs"));

/// The server's own paths: an unknown one among them is unknown, never a page of the application.
const RESERVED: [&str; 6] = ["/api", "/web/api", "/oauth", "/healthz", "/readyz", "/metrics"];

/// Where the built files are, but `index.html`. Their names hold a hash of their content.
const ASSETS: &str = "/assets/";

const NOT_BUILT: &str = "<!doctype html><meta charset=\"utf-8\"><title>Khairan</title>\
                         <p>The pages of this server were not built. See <code>web/</code>, then build the server again.</p>";

/// Marks the answers that are the application's, which [`http::guard`] gives the headers of a page
/// instead of those of an API answer. Only this module makes one.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Page {
    /// A file that never changes under its name.
    pub(crate) immutable: bool,
}

/// Adds the application to `router`, as what answers the paths that no route names.
pub fn pages(router: Router, files: &'static [File]) -> Router {
    router.fallback(move |method: Method, uri: Uri, headers: HeaderMap| async move { answer(files, &method, uri.path(), &headers) })
}

fn answer(files: &'static [File], method: &Method, path: &str, headers: &HeaderMap) -> Response {
    let reserved = RESERVED.iter().any(|own| path.strip_prefix(own).is_some_and(|rest| rest.is_empty() || rest.starts_with('/')));
    if reserved || !(method == Method::GET || method == Method::HEAD) {
        return http::error(StatusCode::NOT_FOUND);
    }
    let asset = path.starts_with(ASSETS);
    let wanted = if asset { path } else { "/index.html" };
    let mut response = match files.iter().find(|file| file.path == wanted) {
        Some(file) => built(file, headers),
        None if asset => return http::error(StatusCode::NOT_FOUND),
        None => (StatusCode::SERVICE_UNAVAILABLE, [(header::CONTENT_TYPE, "text/html; charset=utf-8")], NOT_BUILT).into_response(),
    };
    response.extensions_mut().insert(Page { immutable: asset });
    response
}

fn built(file: &'static File, headers: &HeaderMap) -> Response {
    let kind = match file.path.rsplit_once('.').map(|(_, extension)| extension) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    };
    let gzip = file.gzip.filter(|_| takes_gzip(headers));
    let body = gzip.unwrap_or(file.body);
    let mut response = ([(header::CONTENT_TYPE, kind), (header::VARY, "accept-encoding")], body).into_response();
    if gzip.is_some() {
        response.headers_mut().insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    }
    response
}

/// Whether `Accept-Encoding` names gzip without refusing it. A client that only says `*` gets the
/// plain bytes, which it can always read.
fn takes_gzip(headers: &HeaderMap) -> bool {
    let offered = headers.get_all(header::ACCEPT_ENCODING).iter().filter_map(|value| value.to_str().ok());
    offered.flat_map(|value| value.split(',')).any(|offer| {
        let mut parts = offer.split(';').map(str::trim);
        let named = parts.next().is_some_and(|name| name.eq_ignore_ascii_case("gzip"));
        named && !parts.any(|p| p.strip_prefix("q=").is_some_and(|q| q.trim_matches(['0', '.']).is_empty()))
    })
}
