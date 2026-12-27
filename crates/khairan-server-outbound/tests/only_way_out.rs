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

#[test]
fn no_project_host_in_sources() {
    // `khairan-app` alone is the app's public OAuth client, not an address.
    assert_absent(&sources(), &["khairan.app", "khairan-app.", "github.com/khairan", "githubusercontent"]);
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
