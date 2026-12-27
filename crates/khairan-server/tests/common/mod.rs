//! What the tests share: a temporary folder of their own, and a made-up configuration in it.
#![allow(dead_code, reason = "each test binary uses a part of these helpers")]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// A folder under the build directory, removed at the end of the test. Not the system's temporary
/// directory: on Linux it is world-writable, where the server refuses to keep its data.
pub(crate) struct Folder(pub PathBuf);

impl Folder {
    pub(crate) fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let name = format!("{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    /// Writes a file with the given permissions and returns its path.
    pub(crate) fn file(&self, name: &str, content: &str, mode: u32) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, content).unwrap();
        chmod(&path, mode);
        path
    }

    /// A configuration that loads, listening on `listen`, and its path.
    pub(crate) fn site(&self, listen: &str) -> String {
        let data = self.dir("data", 0o700);
        let secret = self.file("secret", "made-up-client-secret\n", 0o600);
        let text = format!(
            "data_dir = \"{}\"\npublic_url = \"https://khairan.orbis.example\"\nname = \"Orbis\"\n\
             listen = \"{listen}\"\n[identity_provider]\nissuer = \"https://login.orbis.example\"\n\
             client_id = \"khairan-server\"\nclient_secret_file = \"{}\"\n[access]\nadmin_group = \"admins\"\n",
            data.display(),
            secret.display()
        );
        self.file("config.toml", &text, 0o600).display().to_string()
    }

    pub(crate) fn dir(&self, name: &str, mode: u32) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(&path).unwrap();
        chmod(&path, mode);
        path
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(crate) fn chmod(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}
