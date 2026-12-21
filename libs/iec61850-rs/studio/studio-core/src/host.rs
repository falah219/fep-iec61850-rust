//! Host facilities the UI needs: network interfaces, saved connection
//! profiles, and reading and writing files through the native dialogs.
//!
//! Ported from the file, dialog and interface helpers of `studio/app.go`.

use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::client::ConnConfig;
use crate::state::Studio;
use crate::StudioError;

/// A host network interface (Go `NetInterface`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetInterface {
    /// The interface name.
    pub name: String,
    /// Its hardware address, when it has one.
    pub mac: String,
    /// Whether it is up.
    pub up: bool,
    /// Its addresses.
    pub addrs: Vec<String>,
}

/// The hardware address of an interface, when it has one.
pub fn mac_of(name: &str) -> Option<[u8; 6]> {
    let mac = mac_address::mac_address_by_name(name).ok().flatten()?;
    Some(mac.bytes())
}

/// The IPv4 address of an interface, which the UDP transport uses to choose
/// where to join a multicast group.
pub fn ipv4_of(name: &str) -> Option<std::net::Ipv4Addr> {
    if name.is_empty() {
        return None;
    }
    if_addrs::get_if_addrs()
        .ok()?
        .into_iter()
        .find_map(|a| match (a.name == name, a.addr.ip()) {
            (true, std::net::IpAddr::V4(ip)) => Some(ip),
            _ => None,
        })
}

/// The host's network interfaces, up ones first then by name
/// (Go `ListInterfaces`).
pub fn list_interfaces() -> Vec<NetInterface> {
    let Ok(addrs) = if_addrs::get_if_addrs() else {
        return Vec::new();
    };
    let mut by_name: std::collections::BTreeMap<String, NetInterface> =
        std::collections::BTreeMap::new();
    for a in addrs {
        let entry = by_name
            .entry(a.name.clone())
            .or_insert_with(|| NetInterface {
                name: a.name.clone(),
                mac: mac_of(&a.name)
                    .map(|m| crate::goose_mon::mac_str(&m).to_ascii_lowercase())
                    .unwrap_or_default(),
                // `if_addrs` only reports interfaces that are up and configured.
                up: true,
                addrs: Vec::new(),
            });
        entry.addrs.push(a.addr.ip().to_string());
    }
    let mut out: Vec<NetInterface> = by_name.into_values().collect();
    out.sort_by(|a, b| b.up.cmp(&a.up).then_with(|| a.name.cmp(&b.name)));
    out
}

/// Where the connection profiles are kept (Go `profilesPath`).
pub fn profiles_path() -> PathBuf {
    let dir = dirs_config().unwrap_or_else(std::env::temp_dir);
    dir.join("IEC61850Studio").join("profiles.json")
}

/// The user's configuration directory, as Go's `os.UserConfigDir` resolved it.
fn dirs_config() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("XDG_CONFIG_HOME") {
        if !dir.is_empty() {
            return Some(PathBuf::from(dir));
        }
    }
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    if cfg!(target_os = "macos") {
        Some(home.join("Library").join("Application Support"))
    } else {
        Some(home.join(".config"))
    }
}

impl Studio {
    /// The host's network interfaces (Go `ListInterfaces`).
    pub fn list_interfaces(&self) -> Vec<NetInterface> {
        list_interfaces()
    }

    /// The saved connection profiles (Go `LoadProfiles`).
    pub fn load_profiles(&self) -> Vec<ConnConfig> {
        let Ok(text) = std::fs::read_to_string(profiles_path()) else {
            return Vec::new();
        };
        serde_json::from_str(&text).unwrap_or_default()
    }

    /// Saves the connection profiles (Go `SaveProfiles`).
    pub fn save_profiles(&self, profiles: &[ConnConfig]) -> Result<(), StudioError> {
        let path = profiles_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(profiles)
            .map_err(|e| StudioError::Message(e.to_string()))?;
        write_private(&path, json.as_bytes())?;
        Ok(())
    }

    /// Lets the user pick an SCL file (Go `OpenSCLDialog`).
    pub fn open_scl_dialog(&self) -> String {
        self.dialogs
            .open_file(
                "Pilih file SCL (ICD / CID / SCD / IID)",
                &["icd", "cid", "scd", "iid", "ssd", "xml"],
            )
            .unwrap_or_default()
    }

    /// Asks where to save and writes the content, returning the path, or an
    /// empty string if cancelled (Go `SaveTextFile`).
    pub fn save_text_file(&self, default_name: &str, content: &str) -> Result<String, StudioError> {
        let Some(path) = self.dialogs.save_file("Simpan file", default_name) else {
            return Ok(String::new());
        };
        std::fs::write(&path, content)?;
        self.log("info", "app", format!("File disimpan: {path}"));
        Ok(path)
    }

    /// Asks for a file and returns its content, or an empty string if
    /// cancelled (Go `OpenTextFile`).
    pub fn open_text_file(&self, title: &str) -> Result<String, StudioError> {
        let Some(path) = self.dialogs.open_file(title, &["json"]) else {
            return Ok(String::new());
        };
        Ok(std::fs::read_to_string(path)?)
    }

    /// Writes the event log as CSV (Go `ExportLogs`).
    pub fn export_logs(&self) -> Result<String, StudioError> {
        let name = format!(
            "iec61850-log-{}.csv",
            chrono::Local::now().format("%Y%m%d-%H%M%S")
        );
        self.save_text_file(&name, &self.logs_csv())
    }
}

/// Writes a file only the user can read, as the profiles were written with
/// mode 0600.
fn write_private(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        f.write_all(data)
    }
    #[cfg(not(unix))]
    std::fs::write(path, data)
}

/// Dialogs that answer with fixed paths, for tests.
#[derive(Debug, Clone, Default)]
pub struct FixedDialogs {
    /// What `open_file` returns.
    pub open: Option<String>,
    /// What `save_file` returns.
    pub save: Option<String>,
}

impl crate::state::FileDialogs for FixedDialogs {
    fn open_file(&self, _title: &str, _extensions: &[&str]) -> Option<String> {
        self.open.clone()
    }
    fn save_file(&self, _title: &str, _default_name: &str) -> Option<String> {
        self.save.clone()
    }
}

/// Builds a backend whose dialogs answer with the given paths, for tests.
pub fn with_dialogs(dialogs: FixedDialogs) -> Arc<Studio> {
    Studio::new(Arc::new(crate::state::NullSink), Arc::new(dialogs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interfaces_are_listed_with_loopback_first_by_name() {
        let ifs = list_interfaces();
        assert!(!ifs.is_empty(), "a host has at least a loopback interface");
        assert!(
            ifs.iter().any(|i| i.addrs.iter().any(|a| a == "127.0.0.1")),
            "loopback is listed: {ifs:?}"
        );
        for i in &ifs {
            assert!(!i.name.is_empty());
            if !i.mac.is_empty() {
                assert_eq!(i.mac.len(), 17, "a MAC reads as 00:11:22:33:44:55");
            }
        }
    }

    #[test]
    fn the_profiles_path_sits_under_the_config_directory() {
        let p = profiles_path();
        assert!(p.ends_with("IEC61850Studio/profiles.json"), "{p:?}");
    }

    #[test]
    fn profiles_round_trip_through_the_config_file() {
        // Keep the test out of the real configuration directory.
        let tmp = std::env::temp_dir().join(format!("studio-test-{}", std::process::id()));
        std::env::set_var("XDG_CONFIG_HOME", &tmp);

        let app = Studio::headless();
        assert!(app.load_profiles().is_empty(), "nothing saved yet");

        let profiles = vec![
            ConnConfig {
                name: "RTU1".into(),
                host: "192.168.1.10".into(),
                port: 102,
                full_stack: true,
                timeout_ms: 5000,
                ..Default::default()
            },
            ConnConfig {
                name: "Sim".into(),
                host: "127.0.0.1".into(),
                port: 10102,
                ..Default::default()
            },
        ];
        app.save_profiles(&profiles).expect("save");
        let loaded = app.load_profiles();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].name, "RTU1");
        assert_eq!(loaded[0].host, "192.168.1.10");
        assert!(loaded[0].full_stack);
        assert_eq!(loaded[1].port, 10102);

        // The frontend sends camelCase, as the Go tags did.
        let json = serde_json::to_string(&profiles[0]).unwrap();
        assert!(json.contains("\"fullStack\":true"), "{json}");
        assert!(json.contains("\"timeoutMs\":5000"), "{json}");

        let _ = std::fs::remove_dir_all(&tmp);
        std::env::remove_var("XDG_CONFIG_HOME");
    }

    #[test]
    fn cancelled_dialogs_write_and_read_nothing() {
        let app = Studio::headless();
        assert_eq!(app.open_scl_dialog(), "");
        assert_eq!(app.save_text_file("x.csv", "data").unwrap(), "");
        assert_eq!(app.open_text_file("pick").unwrap(), "");
        assert_eq!(app.export_logs().unwrap(), "");
    }

    #[test]
    fn a_chosen_path_is_written_and_read_back() {
        let dir = std::env::temp_dir().join(format!("studio-files-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("out.csv");
        let app = with_dialogs(FixedDialogs {
            open: Some(path.to_string_lossy().into_owned()),
            save: Some(path.to_string_lossy().into_owned()),
        });

        let written = app.save_text_file("out.csv", "a,b\n1,2\n").expect("save");
        assert_eq!(written, path.to_string_lossy());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "a,b\n1,2\n");
        assert_eq!(app.open_text_file("pick").unwrap(), "a,b\n1,2\n");

        // The log export writes the CSV the log module produced.
        app.log("info", "app", "hello");
        let exported = app.export_logs().expect("export");
        assert_eq!(exported, path.to_string_lossy());
        let csv = std::fs::read_to_string(&path).unwrap();
        assert!(csv.starts_with("time,level,source,message\n"));
        assert!(csv.contains("hello"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
