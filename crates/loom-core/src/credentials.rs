use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const DEFAULT_LOOMHUB_SERVER_URL: &str = "https://loomhub.web.app/api/loom";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoredCredential {
    pub origin: String,
    pub server_url: String,
    pub access_token: String,
    pub handle: String,
    #[serde(default)]
    pub scopes: Vec<String>,
    #[serde(default)]
    pub token_prefix: Option<String>,
    #[serde(default)]
    pub expires_at_ms: Option<u64>,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CredentialStore {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub hosts: BTreeMap<String, StoredCredential>,
}

fn default_version() -> u32 {
    1
}

impl Default for CredentialStore {
    fn default() -> Self {
        Self {
            version: 1,
            hosts: BTreeMap::new(),
        }
    }
}

pub fn default_credentials_path() -> anyhow::Result<PathBuf> {
    if let Some(override_path) = std::env::var_os("LOOM_CREDENTIALS_FILE")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
    {
        return Ok(override_path);
    }

    let home = std::env::var_os("HOME")
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE").filter(|s| !s.is_empty()))
        .map(PathBuf::from)
        .ok_or_else(|| {
            anyhow::anyhow!("unable to determine home directory (HOME / USERPROFILE unset)")
        })?;

    Ok(home.join(".loom").join("credentials.json"))
}

/// Extract normalized `scheme://authority` (lowercase) from an HTTP(S) URL.
pub fn extract_origin_key(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let (scheme, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        ("https", r)
    } else {
        let r = trimmed.strip_prefix("http://")?;
        ("http", r)
    };
    let authority = rest.split('/').next()?.trim();
    if authority.is_empty() || authority.contains('@') || authority.chars().any(char::is_whitespace)
    {
        return None;
    }
    Some(format!("{scheme}://{}", authority.to_ascii_lowercase()))
}

/// Normalize a LoomHub / Loom remote server base URL for `/v1/auth/*` endpoints.
pub fn normalize_auth_server_url(raw: Option<&str>) -> anyhow::Result<(String, String)> {
    let env_default = std::env::var("LOOMHUB_URL")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let chosen = raw
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(env_default.as_deref())
        .unwrap_or(DEFAULT_LOOMHUB_SERVER_URL);

    let origin = extract_origin_key(chosen).ok_or_else(|| {
        anyhow::anyhow!(
            "invalid server URL `{chosen}` (expected https://<host>[/api/loom] or http://<host>:<port>)"
        )
    })?;

    let mut clean = chosen.trim_end_matches('/').to_string();
    if let Some(stripped) = clean.strip_suffix("/v1") {
        clean = stripped.to_string();
    }
    // If user passed `https://loomhub.web.app` bare origin for LoomHub, keep clean origin (both `/v1/auth/*` and `/api/loom/v1/auth/*` work)
    Ok((origin, clean))
}

impl CredentialStore {
    pub fn load_from(path: &Path) -> anyhow::Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let text = std::fs::read_to_string(path)?;
        if text.trim().is_empty() {
            return Ok(Self::default());
        }
        let parsed: Self = serde_json::from_str(&text)?;
        Ok(parsed)
    }

    pub fn load_default() -> anyhow::Result<Self> {
        let path = default_credentials_path()?;
        Self::load_from(&path)
    }

    pub fn save_to(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
            }
        }
        let json = serde_json::to_string_pretty(self)?;
        let tmp_path = path.with_extension("json.tmp");
        std::fs::write(&tmp_path, json.as_bytes())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o600));
        }
        std::fs::rename(&tmp_path, path)?;
        Ok(())
    }

    pub fn save_default(&self) -> anyhow::Result<PathBuf> {
        let path = default_credentials_path()?;
        self.save_to(&path)?;
        Ok(path)
    }

    pub fn upsert(&mut self, cred: StoredCredential) {
        self.hosts.insert(cred.origin.clone(), cred);
    }

    pub fn remove_by_url(&mut self, url_or_origin: &str) -> Option<StoredCredential> {
        let key = extract_origin_key(url_or_origin)?;
        self.hosts.remove(&key)
    }

    pub fn get_for_url(&self, url_or_origin: &str) -> Option<&StoredCredential> {
        let key = extract_origin_key(url_or_origin)?;
        let cred = self.hosts.get(&key)?;
        if let Some(exp) = cred.expires_at_ms {
            let now_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            if now_ms > exp {
                return None;
            }
        }
        Some(cred)
    }

    pub fn lookup_token_for_url(&self, url_or_origin: &str) -> Option<String> {
        let cred = self.get_for_url(url_or_origin)?;
        let trimmed = cred.access_token.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_matching_works_across_subpath_and_root_remotes() {
        assert_eq!(
            extract_origin_key("https://loomhub.web.app/api/loom/repos/wick-lim/engine"),
            Some("https://loomhub.web.app".to_string())
        );
        assert_eq!(
            extract_origin_key("http://127.0.0.1:8788/wick-lim/demo"),
            Some("http://127.0.0.1:8788".to_string())
        );

        let tmp = tempfile::tempdir().unwrap();
        let cred_file = tmp.path().join("credentials.json");
        let mut store = CredentialStore::default();
        store.upsert(StoredCredential {
            origin: "https://loomhub.web.app".to_string(),
            server_url: "https://loomhub.web.app/api/loom".to_string(),
            access_token: "loom_pat_test123".to_string(),
            handle: "wick-lim".to_string(),
            scopes: vec!["repo:read".to_string(), "repo:write".to_string()],
            token_prefix: Some("loom_pat_tes...".to_string()),
            expires_at_ms: None,
            updated_at_ms: 1000,
        });
        store.save_to(&cred_file).unwrap();

        let loaded = CredentialStore::load_from(&cred_file).unwrap();
        assert_eq!(
            loaded.lookup_token_for_url("https://loomhub.web.app/api/loom/repos/wick-lim/loom"),
            Some("loom_pat_test123".to_string())
        );
    }
}
