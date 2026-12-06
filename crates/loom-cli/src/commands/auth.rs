use loom_core::credentials::{
    CredentialStore, DEFAULT_LOOMHUB_SERVER_URL, StoredCredential, default_credentials_path,
    normalize_auth_server_url,
};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Deserialize)]
struct DeviceCodeStartResponse {
    device_code: String,
    user_code: String,
    verification_uri: String,
    verification_uri_complete: String,
    expires_in: u64,
    interval: u64,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum DeviceTokenPollResponse {
    AuthorizationPending,
    AccessDenied,
    Expired,
    Approved {
        access_token: String,
        handle: String,
        #[serde(default)]
        scopes: Vec<String>,
        #[serde(default)]
        expires_at_ms: Option<u64>,
    },
}

#[derive(Debug, Serialize, Deserialize)]
struct WhoamiResponse {
    uid: String,
    handle: String,
    display_name: String,
    #[serde(default)]
    scopes: Vec<String>,
    token_prefix: String,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn detect_client_name() -> String {
    for key in ["COMPUTERNAME", "HOSTNAME"] {
        if let Ok(val) = std::env::var(key) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return format!("loom-cli ({trimmed})");
            }
        }
    }
    format!("loom-cli ({})", std::env::consts::OS)
}

fn try_open_browser(url: &str) -> bool {
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return false;
    }

    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(url)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .is_ok()
    }

    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("rundll32.exe")
            .arg("url.dll,FileProtocolHandler")
            .arg(url)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .is_ok()
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(url)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .is_ok()
    }
}

pub async fn cmd_auth_login(
    server: Option<String>,
    token: Option<String>,
    no_browser: bool,
    json: bool,
) -> anyhow::Result<()> {
    let (origin, server_base) = normalize_auth_server_url(server.as_deref())?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()?;

    // Direct PAT / headless token login (`loom auth login --token loom_pat_...`)
    if let Some(raw_tok) = token.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        let whoami_url = format!("{server_base}/v1/auth/whoami");
        let resp = client
            .get(&whoami_url)
            .bearer_auth(&raw_tok)
            .send()
            .await?;
        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            anyhow::bail!("token verification failed against {whoami_url} ({status}): {body}");
        }
        let whoami: WhoamiResponse = resp.json().await?;
        let mut store = CredentialStore::load_default()?;
        store.upsert(StoredCredential {
            origin: origin.clone(),
            server_url: server_base.clone(),
            access_token: raw_tok,
            handle: whoami.handle.clone(),
            scopes: whoami.scopes.clone(),
            token_prefix: Some(whoami.token_prefix.clone()),
            expires_at_ms: None,
            updated_at_ms: now_ms(),
        });
        let saved_path = store.save_default()?;

        if json {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "status": "logged_in",
                    "method": "token",
                    "origin": origin,
                    "server_url": server_base,
                    "handle": whoami.handle,
                    "scopes": whoami.scopes,
                    "credentials_file": saved_path,
                }))?
            );
        } else {
            println!("Logged in to {origin} as @{}", whoami.handle);
            println!("  Scopes:      {}", whoami.scopes.join(", "));
            println!("  Credentials: {}", saved_path.display());
        }
        return Ok(());
    }

    // Interactive Browser Device Authorization Flow (`loom auth login`)
    let start_url = format!("{server_base}/v1/auth/device/code");
    let start_resp = client
        .post(&start_url)
        .json(&serde_json::json!({
            "client_name": detect_client_name(),
            "scopes": ["repo:read", "repo:write"],
        }))
        .send()
        .await?;

    if !start_resp.status().is_success() {
        let status = start_resp.status();
        let body = start_resp.text().await.unwrap_or_default();
        anyhow::bail!("failed to start device login at {start_url} ({status}): {body}");
    }

    let start_info: DeviceCodeStartResponse = start_resp.json().await?;

    eprintln!("! One-time device verification code: {}", start_info.user_code);
    if !no_browser && try_open_browser(&start_info.verification_uri_complete) {
        eprintln!(
            "- Opened {} in your browser.",
            start_info.verification_uri_complete
        );
    } else {
        eprintln!(
            "- Open this URL in your browser or phone to approve:\n  {}",
            start_info.verification_uri_complete
        );
        eprintln!(
            "  (Or visit {} and enter code {})",
            start_info.verification_uri, start_info.user_code
        );
    }
    eprintln!("Waiting for approval...");

    let poll_url = format!("{server_base}/v1/auth/device/token");
    let poll_interval = Duration::from_secs(start_info.interval.clamp(1, 10));
    let deadline = Instant::now() + Duration::from_secs(start_info.expires_in.max(30));

    while Instant::now() < deadline {
        tokio::time::sleep(poll_interval).await;

        let poll_resp = client
            .post(&poll_url)
            .json(&serde_json::json!({
                "device_code": start_info.device_code,
            }))
            .send()
            .await?;

        if !poll_resp.status().is_success() {
            let status = poll_resp.status();
            let body = poll_resp.text().await.unwrap_or_default();
            anyhow::bail!("device token polling failed ({status}): {body}");
        }

        let outcome: DeviceTokenPollResponse = poll_resp.json().await?;
        match outcome {
            DeviceTokenPollResponse::AuthorizationPending => continue,
            DeviceTokenPollResponse::AccessDenied => {
                anyhow::bail!("device authorization request was denied in browser");
            }
            DeviceTokenPollResponse::Expired => {
                anyhow::bail!("device verification code expired; run `loom auth login` again");
            }
            DeviceTokenPollResponse::Approved {
                access_token,
                handle,
                scopes,
                expires_at_ms,
            } => {
                let prefix = format!(
                    "{}...",
                    &access_token[..access_token.len().min(13)]
                );
                let mut store = CredentialStore::load_default()?;
                store.upsert(StoredCredential {
                    origin: origin.clone(),
                    server_url: server_base.clone(),
                    access_token,
                    handle: handle.clone(),
                    scopes: scopes.clone(),
                    token_prefix: Some(prefix),
                    expires_at_ms,
                    updated_at_ms: now_ms(),
                });
                let saved_path = store.save_default()?;

                if json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "status": "logged_in",
                            "method": "device_code",
                            "origin": origin,
                            "server_url": server_base,
                            "handle": handle,
                            "scopes": scopes,
                            "credentials_file": saved_path,
                        }))?
                    );
                } else {
                    println!("Logged in to {origin} as @{handle}");
                    println!("  Scopes:      {}", scopes.join(", "));
                    println!("  Credentials: {}", saved_path.display());
                }
                return Ok(());
            }
        }
    }

    anyhow::bail!("timed out waiting for device approval; run `loom auth login` again")
}

pub async fn cmd_auth_status(server: Option<String>, json: bool) -> anyhow::Result<()> {
    let store = CredentialStore::load_default()?;
    let cred_path = default_credentials_path()?;

    let target_origin = if let Some(ref s) = server {
        Some(normalize_auth_server_url(Some(s))?.0)
    } else {
        None
    };

    let entries: Vec<&StoredCredential> = store
        .hosts
        .values()
        .filter(|c| target_origin.as_ref().is_none_or(|o| &c.origin == o))
        .collect();

    if entries.is_empty() {
        if json {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "logged_in": false,
                    "default_server": DEFAULT_LOOMHUB_SERVER_URL,
                    "credentials_file": cred_path,
                    "accounts": [],
                }))?
            );
        } else {
            println!(
                "Not logged in to any LoomHub server (run `loom auth login` to authenticate with {}).",
                DEFAULT_LOOMHUB_SERVER_URL
            );
        }
        return Ok(());
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()?;
    let mut statuses = Vec::new();

    for cred in entries {
        let whoami_url = format!("{}/v1/auth/whoami", cred.server_url.trim_end_matches('/'));
        let verified = match client
            .get(&whoami_url)
            .bearer_auth(&cred.access_token)
            .send()
            .await
        {
            Ok(resp) if resp.status().is_success() => resp.json::<WhoamiResponse>().await.ok(),
            _ => None,
        };

        statuses.push(serde_json::json!({
            "origin": cred.origin,
            "server_url": cred.server_url,
            "handle": verified.as_ref().map(|w| w.handle.as_str()).unwrap_or(&cred.handle),
            "scopes": verified.as_ref().map(|w| &w.scopes).unwrap_or(&cred.scopes),
            "token_prefix": cred.token_prefix,
            "active": verified.is_some(),
        }));
    }

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "logged_in": true,
                "credentials_file": cred_path,
                "accounts": statuses,
            }))?
        );
    } else {
        for item in &statuses {
            let origin = item["origin"].as_str().unwrap_or("");
            let handle = item["handle"].as_str().unwrap_or("");
            let active = item["active"].as_bool().unwrap_or(false);
            let state_label = if active { "active" } else { "unverified/expired" };
            println!("{origin}: logged in as @{handle} [{state_label}]");
        }
        println!("Credentials file: {}", cred_path.display());
    }

    Ok(())
}

pub async fn cmd_auth_logout(server: Option<String>, json: bool) -> anyhow::Result<()> {
    let (origin, server_base) = normalize_auth_server_url(server.as_deref())?;
    let mut store = CredentialStore::load_default()?;
    let removed = store.remove_by_url(&origin);

    if let Some(ref cred) = removed {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()?;
        let revoke_url = format!("{server_base}/v1/auth/revoke");
        let _ = client
            .post(&revoke_url)
            .bearer_auth(&cred.access_token)
            .send()
            .await;
        store.save_default()?;
    }

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "origin": origin,
                "logged_out": removed.is_some(),
                "handle": removed.as_ref().map(|c| &c.handle),
            }))?
        );
    } else if let Some(cred) = removed {
        println!("Logged out @{0} from {origin}", cred.handle);
    } else {
        println!("No stored credentials found for {origin}");
    }

    Ok(())
}
