//! The discovery file the zenbot / other local clients read to find the engine
//! socket and its per-start token. Mirrors `mcp-server::discovery` so every
//! local MailX endpoint follows the same conventions: 0600 atomic write,
//! unique `instance_id`, remove only what belongs to this instance.

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const DISCOVERY_FILE_NAME: &str = "engine-discovery.json";
pub const DISCOVERY_VERSION: u32 = 1;
pub const SOCKET_FILE_NAME: &str = "engine.sock";

/// Contents of `engine-discovery.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Discovery {
    pub version: u32,
    /// Absolute Unix domain socket path.
    pub endpoint: String,
    pub token: String,
    pub pid: u32,
    /// Unique per start; lets a stopping engine remove only its own file.
    pub instance_id: String,
}

pub fn discovery_path(data_dir: &Path) -> PathBuf {
    data_dir.join(DISCOVERY_FILE_NAME)
}

pub fn socket_path(data_dir: &Path) -> PathBuf {
    data_dir.join(SOCKET_FILE_NAME)
}

/// Writes through a temporary file in the same directory and renames, so a
/// reader never sees a partial file. On Unix the file is 0600.
pub fn write_atomic(path: &Path, discovery: &Discovery) -> io::Result<()> {
    let tmp = path.with_extension(format!("tmp-{}", discovery.instance_id));
    let bytes = serde_json::to_vec(discovery).map_err(io::Error::other)?;
    let result = (|| {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

pub fn read(path: &Path) -> io::Result<Discovery> {
    let bytes = fs::read(path)?;
    serde_json::from_slice(&bytes).map_err(io::Error::other)
}

/// Removes the file only when it still belongs to `instance_id`, so an old
/// engine shutting down cannot delete the file a newer one just wrote.
pub fn remove_if_mine(path: &Path, instance_id: &str) -> bool {
    match read(path) {
        Ok(found) if found.instance_id == instance_id => fs::remove_file(path).is_ok(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_read_and_remove_only_own_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = discovery_path(dir.path());
        let mine = Discovery {
            version: DISCOVERY_VERSION,
            endpoint: "/tmp/engine.sock".into(),
            token: "a".repeat(64),
            pid: 42,
            instance_id: "11111111-1111-4111-8111-111111111111".into(),
        };
        write_atomic(&path, &mine).unwrap();
        assert_eq!(read(&path).unwrap(), mine);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        // Another instance must not remove a file it does not own.
        assert!(!remove_if_mine(&path, "someone-else"));
        assert!(path.exists());
        assert!(remove_if_mine(&path, &mine.instance_id));
        assert!(!path.exists());
    }
}
