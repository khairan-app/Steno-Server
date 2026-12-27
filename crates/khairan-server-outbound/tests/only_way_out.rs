//! Guarantee G9 and the trust of certificates, read from the sources and the dependencies: what a
//! test of behaviour cannot see is somebody adding another way out.
#![cfg(test)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

const OUTBOUND: &str = "khairan-server-outbound";

fn root() -> PathBuf {
    // Resolved: written with `..`, every path below it would name the outbound crate.
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

/// Every file compiled into the product, with its lines that are not comments.
fn sources() -> Vec<(String, String)> {
    let mut found = Vec::new();
    let mut folders: Vec<PathBuf> = fs::read_dir(root().join("crates")).unwrap().map(|c| c.unwrap().path().join("src")).collect();
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let text = fs::read_to_string(&path).unwrap();
            let code: Vec<&str> = text.lines().filter(|line| !line.trim_start().starts_with("//")).collect();
            found.push((path.display().to_string(), code.join("\n")));
        }
    }
    assert!(found.len() >= 4, "the sources were not found");
    found
}

fn assert_absent(sources: &[(String, String)], words: &[&str]) {
    for (path, code) in sources {
        for word in words {
            assert!(!code.to_lowercase().contains(&word.to_lowercase()), "{word} in {path}");
        }
    }
}

/// What an address of the project holds. `khairan-app` alone is the app's public OAuth client.
const PROJECT_HOSTS: [&str; 4] = ["khairan.app", "khairan-app.", "github.com/khairan", "githubusercontent"];

/// The other absolute addresses the web application may hold, each with why. One ending in `/`
/// allows what is under it, any other only itself. None is ever asked for: the pages' policy
/// allows their own origin only.
const ADDRESSES: [(&str, &str); 5] = [
    ("http://www.w3.org/2000/svg", "the name of the SVG namespace"),
    ("http://www.w3.org/1999/xhtml", "the name of the HTML namespace"),
    ("http://www.w3.org/1999/xlink", "the name of the XLink namespace"),
    ("https://svelte.dev/e/", "written in the messages of Svelte's errors"),
    ("https://github.com/sveltejs/svelte/", "in the licence of Svelte, which travels with the build"),
];

/// The web application: what is compiled into the pages (not their tests nor the notes beside them)
/// and, when the pages were built, what the binary holds.
fn web() -> Vec<(String, String)> {
    let mut found = Vec::new();
    let web = root().join("web");
    let mut paths = vec![web.join("index.html"), web.join("src")];
    let built = web.join("dist/index.html").is_file();
    // Where the pages were just built, their not being looked at would be a check skipped.
    assert!(built || std::env::var_os("REQUIRE_WEB_BUILD").is_none(), "web/dist is not there to be checked");
    if built {
        paths.push(web.join("dist"));
    }
    while let Some(path) = paths.pop() {
        if path.is_dir() {
            paths.extend(fs::read_dir(path).unwrap().map(|entry| entry.unwrap().path()));
            continue;
        }
        let name = path.file_name().unwrap().to_str().unwrap();
        // A `.gz` is the same file again, packed.
        if [".test.ts", ".md", ".gz"].iter().any(|end| name.ends_with(end)) {
            continue;
        }
        found.push((path.display().to_string(), String::from_utf8_lossy(&fs::read(&path).unwrap()).into_owned()));
    }
    assert!(found.iter().any(|(path, _)| path.ends_with("App.svelte")), "the web sources were not found");
    found
}

/// The addresses in `text`: with a scheme, or with `//` where an attribute or a string starts.
fn addresses(text: &str) -> Vec<String> {
    let end = |c: char| c.is_whitespace() || "\"'`<>()[]{}\\,;".contains(c);
    let lower = text.to_ascii_lowercase();
    let mut found = Vec::new();
    for (at, _) in lower.match_indices("//") {
        let before = &lower[..at];
        let scheme = ["http:", "https:", "ws:", "wss:", "ftp:"].into_iter().filter(|s| before.ends_with(s)).max_by_key(|s| s.len());
        let relative = before.ends_with(['"', '\'', '`', '(', '=']) && lower[at + 2..].starts_with(|c: char| c.is_ascii_alphanumeric());
        let start = match scheme {
            Some(scheme) => at - scheme.len(),
            None if relative => at,
            None => continue,
        };
        let rest = &text[at + 2..];
        let length = rest.find(end).unwrap_or(rest.len());
        found.push(text[start..at + 2 + length].to_owned());
    }
    found
}

fn allowed(address: &str) -> bool {
    ADDRESSES.iter().any(|&(known, _why)| address == known || (known.ends_with('/') && address.starts_with(known)))
}

#[test]
fn no_project_host_in_sources() {
    assert_absent(&sources(), &PROJECT_HOSTS);
    let web = web();
    assert_absent(&web, &PROJECT_HOSTS);
    for (path, text) in &web {
        for address in addresses(text) {
            assert!(allowed(&address), "{address} in {path}: not an address the pages may hold (ADDRESSES)");
        }
    }
}

#[test]
fn the_addresses_of_a_page_are_seen() {
    let text = r#"<script src="//cdn.example/a.js"></script> fetch('HTTPS://Example.com/x?y') url(//fonts.example) new WebSocket(`wss://${host}`)"#;
    assert_eq!(addresses(text), ["//cdn.example/a.js", "HTTPS://Example.com/x?y", "//fonts.example", "wss://$"]);
    // Neither a comment nor the test of a path is an address.
    assert_eq!(addresses("// a comment\n!path.startsWith('//')"), Vec::<String>::new());
    assert!(!allowed("http://www.w3.org/2000/svg.example.com") && !allowed("https://svelte.dev.example/e/x"));
}

#[test]
fn no_insecure_tls_option() {
    // The names under which rustls lets verification be replaced. The configuration has no key for
    // it either: an unknown key stops the server.
    assert_absent(&sources(), &["dangerous", "ServerCertVerifier", "insecure_skip", "accept_invalid"]);
}

#[test]
fn only_the_outbound_crate_opens_connections() {
    let ours: Vec<_> = sources().into_iter().filter(|(path, _)| !path.contains(OUTBOUND)).collect();
    assert!(ours.iter().any(|(path, _)| path.ends_with("http.rs")), "the server's sources were not found");
    // A crate feature turned on for one crate is on for all: `hyper::client` compiles everywhere.
    assert_absent(&ours, &["TcpStream::connect", "TcpSocket", "UdpSocket", "hyper::client", "hyper_util::client", "to_socket_addrs"]);
}

#[test]
fn only_the_outbound_crate_depends_on_an_http_client() {
    let out = Command::new(env!("CARGO"))
        .args(["metadata", "--format-version", "1", "--no-deps", "--offline", "--locked"])
        .current_dir(root())
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let metadata: Value = serde_json::from_slice(&out.stdout).unwrap();
    let packages = metadata["packages"].as_array().unwrap();
    assert!(packages.iter().any(|p| p["name"] == OUTBOUND));
    for package in packages.iter().filter(|p| p["name"] != OUTBOUND) {
        for dependency in package["dependencies"].as_array().unwrap() {
            // What only tests use is not in the product.
            if dependency["kind"] == "dev" {
                continue;
            }
            let name = dependency["name"].as_str().unwrap();
            let features = dependency["features"].as_array().unwrap();
            let client_features = features.iter().any(|f| f.as_str().unwrap().starts_with("client"));
            let is_client = ["reqwest", "ureq", "curl", "isahc", "hyper-rustls", "openidconnect", "oauth2"].contains(&name)
                || (name.starts_with("hyper") && (client_features || features.iter().any(|f| f == "full")))
                || name == "rustls-native-certs";
            assert!(!is_client, "{} depends on an HTTP client: {name}", package["name"]);
        }
    }
}
