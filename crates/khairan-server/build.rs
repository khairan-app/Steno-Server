//! Puts the built web application (`web/dist`) in the binary: writes the list that
//! `src/pages.rs` includes.
//!
//! A developer without Node.js builds and tests the server all the same: without `web/dist` the
//! list is empty and the pages say that they were not built. A release build, the one that gets
//! installed, fails instead. No variable to set, so none to forget.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::{env, fs, io};

fn main() -> io::Result<()> {
    let web = PathBuf::from(env::var("CARGO_MANIFEST_DIR").map_err(io::Error::other)?).join("../../web");
    let dist = web.join("dist");
    let mut list = String::from("&[\n");
    if dist.join("index.html").is_file() {
        println!("cargo::rerun-if-changed={}", dist.display());
        file(&mut list, &dist, "index.html")?;
        let mut assets = fs::read_dir(dist.join("assets"))?.map(|entry| entry.map(|e| e.file_name())).collect::<io::Result<Vec<_>>>()?;
        assets.sort();
        for name in assets {
            let name = name.into_string().map_err(|_name| io::Error::other("a built file's name is not UTF-8"))?;
            if !name.ends_with(".gz") {
                file(&mut list, &dist, &format!("assets/{name}"))?;
            }
        }
    } else if env::var("PROFILE").is_ok_and(|profile| profile == "release") {
        return Err(io::Error::other("web/dist is missing: a release build needs the web pages. Run `npm ci && npm run build` in web/"));
    } else {
        // `web` always exists, so this does not run again at every build, and does once `dist` appears.
        println!("cargo::rerun-if-changed={}", web.display());
    }
    list.push_str("]\n");
    let out = PathBuf::from(env::var("OUT_DIR").map_err(io::Error::other)?);
    fs::write(out.join("pages.rs"), list)
}

/// One entry of the list: the file, and its `.gz` copy when the web build made one.
fn file(list: &mut String, dist: &Path, name: &str) -> io::Result<()> {
    let path = fs::canonicalize(dist.join(name))?;
    let packed = dist.join(format!("{name}.gz"));
    let gzip = match packed.is_file() {
        true => format!("Some(include_bytes!({:?}))", fs::canonicalize(packed)?),
        false => "None".to_owned(),
    };
    // Writing to a string cannot fail.
    let _ = writeln!(list, "    File {{ path: {:?}, body: include_bytes!({path:?}), gzip: {gzip} }},", format!("/{name}"));
    Ok(())
}
