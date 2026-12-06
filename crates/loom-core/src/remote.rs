use crate::cas::CasStore;
use crate::model::{
    AstPatchRecord, Blake3Hash, CausalCapsule, FailureKind, NegativeEdge, WorkspaceSnapshot,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const REMOTE_PROTOCOL_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedRemoteUrl {
    pub base_url: String,
    pub repo_slug: String,
    pub default_dir_name: String,
}

impl ParsedRemoteUrl {
    pub fn has_base_path(&self) -> bool {
        self.base_url
            .split_once("://")
            .is_some_and(|(_, after_scheme)| after_scheme.contains('/'))
    }

    pub fn canonical_url(&self) -> String {
        let base = self.base_url.trim_end_matches('/');
        if self.has_base_path() {
            format!("{base}/repos/{}", self.repo_slug)
        } else {
            format!("{base}/{}", self.repo_slug)
        }
    }
}

fn is_valid_slug_segment(seg: &str) -> bool {
    if seg.is_empty() || seg.len() > 64 || seg == "." || seg == ".." {
        return false;
    }
    let bytes = seg.as_bytes();
    if !bytes[0].is_ascii_alphanumeric() {
        return false;
    }
    bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

pub fn parse_remote_repo_url(raw: &str) -> Result<ParsedRemoteUrl, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("remote URL cannot be empty".to_string());
    }
    if trimmed.contains('\\')
        || trimmed.contains('?')
        || trimmed.contains('#')
        || trimmed.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(format!(
            "invalid remote URL `{raw}`: unexpected query, fragment, backslash, or whitespace"
        ));
    }

    let (scheme, rest) = if let Some(r) = trimmed.strip_prefix("http://") {
        ("http", r)
    } else if let Some(r) = trimmed.strip_prefix("https://") {
        ("https", r)
    } else {
        return Err(format!(
            "unsupported remote URL `{raw}`; Loom native remote URLs must use http:// or https://"
        ));
    };

    let Some((authority, raw_path)) = rest.split_once('/') else {
        return Err(format!(
            "invalid remote URL `{raw}`: missing repository path (expected {scheme}://<host>/<repo>)"
        ));
    };
    if authority.is_empty() || authority.contains('@') {
        return Err(format!(
            "invalid remote URL `{raw}`: invalid authority `{authority}`"
        ));
    }

    let trimmed_path = raw_path.trim_matches('/');
    if trimmed_path.is_empty() {
        return Err(format!(
            "invalid remote URL `{raw}`: missing repository slug after host"
        ));
    }

    let subpath_match = trimmed_path
        .rsplit_once("/repos/")
        .or_else(|| trimmed_path.strip_prefix("repos/").map(|s| ("", s)));

    if let Some((raw_prefix, raw_slug)) = subpath_match {
        let mut prefix = raw_prefix;
        if prefix == "v1" {
            prefix = "";
        } else if let Some(stripped) = prefix.strip_suffix("/v1") {
            prefix = stripped;
        }
        if !prefix.is_empty() {
            for seg in prefix.split('/') {
                if !is_valid_slug_segment(seg) {
                    return Err(format!(
                        "invalid base path segment `{seg}` in remote URL `{raw}`"
                    ));
                }
            }
        }
        let repo_slug = validate_repo_slug(raw_slug)?;
        let default_dir_name = repo_slug
            .rsplit('/')
            .next()
            .unwrap_or("loom-repo")
            .to_string();
        let base_url = if prefix.is_empty() {
            format!("{scheme}://{authority}")
        } else {
            format!("{scheme}://{authority}/{prefix}")
        };
        return Ok(ParsedRemoteUrl {
            base_url,
            repo_slug,
            default_dir_name,
        });
    }

    let mut segments: Vec<String> = trimmed_path
        .split('/')
        .map(|s| s.to_string())
        .collect();
    if segments.len() > 2 {
        return Err(format!(
            "invalid remote URL `{raw}`: repository slug must have at most 2 path segments (`<repo>` or `<owner>/<repo>`)"
        ));
    }

    if let Some(last) = segments.last_mut()
        && let Some(stripped) = last.strip_suffix(".loom")
    {
        *last = stripped.to_string();
    }

    for seg in &segments {
        if !is_valid_slug_segment(seg) {
            return Err(format!(
                "invalid repository slug segment `{seg}` in remote URL `{raw}`"
            ));
        }
    }

    let repo_slug = segments.join("/");
    let default_dir_name = segments
        .last()
        .cloned()
        .unwrap_or_else(|| "loom-repo".to_string());

    Ok(ParsedRemoteUrl {
        base_url: format!("{scheme}://{authority}"),
        repo_slug,
        default_dir_name,
    })
}

pub fn validate_repo_slug(slug: &str) -> Result<String, String> {
    let trimmed = slug.trim().trim_matches('/');
    if trimmed.is_empty() {
        return Err("repository slug cannot be empty".to_string());
    }
    let mut segments: Vec<String> = trimmed.split('/').map(|s| s.to_string()).collect();
    if segments.len() > 2 {
        return Err(format!(
            "invalid repository slug `{slug}`: expected `<repo>` or `<owner>/<repo>`"
        ));
    }
    if let Some(last) = segments.last_mut()
        && let Some(stripped) = last.strip_suffix(".loom")
    {
        *last = stripped.to_string();
    }
    for seg in &segments {
        if !is_valid_slug_segment(seg) {
            return Err(format!("invalid repository slug segment `{seg}`"));
        }
    }
    Ok(segments.join("/"))
}

pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = a.len() ^ b.len();
    let len = a.len().min(b.len());
    for i in 0..len {
        diff |= usize::from(a[i] ^ b[i]);
    }
    diff == 0
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct RemoteRefState {
    pub head_capsule_id: Option<String>,
    pub head_snapshot_cas: Option<Blake3Hash>,
    pub updated_at_ns: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct RemoteCapabilities {
    pub presigned_cas: bool,
    pub sse_events: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_body_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct RemoteRepoInfo {
    pub repo: String,
    pub exists: bool,
    pub protocol_version: u32,
    pub capabilities: RemoteCapabilities,
    pub refs: BTreeMap<String, RemoteRefState>,
    pub capsule_count: u64,
    pub patch_count: u64,
    pub negative_edge_count: u64,
    pub cas_object_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CasTransferTarget {
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CasHasRequest {
    pub hashes: Vec<Blake3Hash>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CasHasResponse {
    pub missing: Vec<Blake3Hash>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub upload_urls: BTreeMap<String, CasTransferTarget>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct RemotePushRequest {
    pub branch: String,
    pub expected_remote_head: Option<String>,
    pub force: bool,
    pub new_head_capsule_id: Option<String>,
    pub new_head_snapshot_cas: Option<Blake3Hash>,
    pub capsules: Vec<CausalCapsule>,
    pub patches: Vec<AstPatchRecord>,
    pub negative_edges: Vec<NegativeEdge>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct RemotePushResponse {
    pub repo: String,
    pub branch: String,
    pub head_capsule_id: Option<String>,
    pub head_snapshot_cas: Option<Blake3Hash>,
    pub accepted_capsules: usize,
    pub accepted_patches: usize,
    pub accepted_negative_edges: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct RemotePullRequest {
    pub branch: String,
    pub known_capsule_ids: Vec<String>,
    pub known_patch_ids: Vec<String>,
    pub known_negative_edge_ids: Vec<String>,
    pub known_cas_hashes: Vec<Blake3Hash>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct RemotePullResponse {
    pub repo: String,
    pub branch: String,
    pub head_capsule_id: Option<String>,
    pub head_snapshot_cas: Option<Blake3Hash>,
    pub capsules: Vec<CausalCapsule>,
    pub patches: Vec<AstPatchRecord>,
    pub negative_edges: Vec<NegativeEdge>,
    pub required_cas_hashes: Vec<Blake3Hash>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub download_urls: BTreeMap<String, CasTransferTarget>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RemoteEventPayload {
    RefUpdated {
        branch: String,
        head_capsule_id: Option<String>,
        head_snapshot_cas: Option<Blake3Hash>,
        accepted_capsules: usize,
        accepted_patches: usize,
    },
    NegativeEdgeAdded {
        edge_id: String,
        failure_kind: FailureKind,
        touched_symbols: Vec<String>,
        lesson_summary: String,
    },
    Heartbeat {
        server_time_ns: u64,
    },
}

impl RemoteEventPayload {
    pub fn event_name(&self) -> &'static str {
        match self {
            Self::RefUpdated { .. } => "ref_updated",
            Self::NegativeEdgeAdded { .. } => "negative_edge_added",
            Self::Heartbeat { .. } => "heartbeat",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteEvent {
    pub id: String,
    pub seq: u64,
    pub repo: String,
    pub timestamp_ns: u64,
    pub payload: RemoteEventPayload,
}

impl RemoteEvent {
    pub fn to_sse_frame(&self) -> anyhow::Result<String> {
        let json = serde_json::to_string(self)?;
        Ok(format!(
            "id: {}\nevent: {}\ndata: {}\n\n",
            self.id,
            self.payload.event_name(),
            json
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct RemoteErrorBody {
    pub code: String,
    pub message: String,
    pub remote_head_capsule_id: Option<String>,
    pub missing_cas_hashes: Vec<Blake3Hash>,
}

pub fn collect_required_cas_hashes(
    cas: &CasStore,
    root_snapshots: &[Blake3Hash],
    capsules: &[CausalCapsule],
    patches: &[AstPatchRecord],
) -> anyhow::Result<Vec<Blake3Hash>> {
    let mut hashes: BTreeSet<Blake3Hash> = BTreeSet::new();
    let mut required_snapshots: BTreeSet<Blake3Hash> = BTreeSet::new();

    for &snap_hash in root_snapshots {
        if snap_hash != Blake3Hash::ZERO {
            required_snapshots.insert(snap_hash);
        }
    }

    for cap in capsules {
        if let Some(snap_hash) = cap.snapshot_cas_hash
            && snap_hash != Blake3Hash::ZERO
            && (root_snapshots.contains(&snap_hash) || cas.contains(&snap_hash))
        {
            required_snapshots.insert(snap_hash);
        }
        if let Some(proof_hash) = cap.proof_cas_hash
            && proof_hash != Blake3Hash::ZERO
            && cas.contains(&proof_hash)
        {
            hashes.insert(proof_hash);
        }
    }

    for snap_hash in required_snapshots {
        let raw = cas.get_bytes(&snap_hash)?;
        let snapshot: WorkspaceSnapshot = rmp_serde::from_slice(&raw)?;
        hashes.insert(snap_hash);
        for file_hash in snapshot.files.values() {
            if *file_hash != Blake3Hash::ZERO {
                if !cas.contains(file_hash) {
                    anyhow::bail!(
                        "snapshot {} references missing CAS blob {}",
                        snap_hash.short_hex(16),
                        file_hash.short_hex(16)
                    );
                }
                hashes.insert(*file_hash);
            }
        }
    }

    for patch_rec in patches {
        if let Some(before) = patch_rec.patch.cas_before
            && before != Blake3Hash::ZERO
            && cas.contains(&before)
        {
            hashes.insert(before);
        }
        if let Some(after) = patch_rec.patch.cas_after
            && after != Blake3Hash::ZERO
            && cas.contains(&after)
        {
            hashes.insert(after);
        }
        if let Some(ref bm) = patch_rec.patch.binary_manifest {
            for ch in &bm.chunk_hashes {
                if *ch != Blake3Hash::ZERO && cas.contains(ch) {
                    hashes.insert(*ch);
                }
            }
        }
    }

    Ok(hashes.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use tempfile::TempDir;

    #[test]
    fn parse_remote_repo_url_accepts_valid_and_rejects_bad() {
        let one_seg = parse_remote_repo_url("http://127.0.0.1:9418/my-repo.loom/").unwrap();
        assert_eq!(one_seg.base_url, "http://127.0.0.1:9418");
        assert_eq!(one_seg.repo_slug, "my-repo");
        assert_eq!(one_seg.default_dir_name, "my-repo");

        let two_seg = parse_remote_repo_url("https://loom.example.com/wick-lim/loom").unwrap();
        assert_eq!(two_seg.base_url, "https://loom.example.com");
        assert_eq!(two_seg.repo_slug, "wick-lim/loom");
        assert_eq!(two_seg.default_dir_name, "loom");

        assert!(parse_remote_repo_url("file:///tmp/repo").is_err());
        assert!(parse_remote_repo_url("http://localhost:9418/").is_err());
        assert!(parse_remote_repo_url("http://localhost:9418/a/b/c").is_err());
        assert!(parse_remote_repo_url("http://localhost:9418/../evil").is_err());
        assert!(parse_remote_repo_url("http://localhost:9418/repo?foo=bar").is_err());
        assert!(parse_remote_repo_url("http://user:pass@localhost:9418/repo").is_err());
    }

    #[test]
    fn constant_time_eq_checks_exact_equality() {
        assert!(constant_time_eq(b"secret-token-123", b"secret-token-123"));
        assert!(!constant_time_eq(b"secret-token-123", b"secret-token-124"));
        assert!(!constant_time_eq(b"secret", b"secret-longer"));
    }

    #[test]
    fn collect_required_cas_hashes_walks_snapshots_and_patches() {
        let dir = TempDir::new().unwrap();
        let cas = CasStore::open_default(dir.path().join("cas")).unwrap();
        let f1 = cas.put_bytes(b"fn main() {}\n").unwrap();
        let f2 = cas.put_bytes(b"pub fn helper() {}\n").unwrap();
        let mut files = BTreeMap::new();
        files.insert("src/main.rs".to_string(), f1);
        files.insert("src/lib.rs".to_string(), f2);
        let snap = WorkspaceSnapshot { files };
        let snap_bytes = rmp_serde::to_vec_named(&snap).unwrap();
        let snap_hash = cas.put_bytes(&snap_bytes).unwrap();
        let proof_hash = cas.put_bytes(b"ok").unwrap();

        let cap = CausalCapsule {
            capsule_id: "cap-1".into(),
            snapshot_cas_hash: Some(snap_hash),
            proof_cas_hash: Some(proof_hash),
            ..Default::default()
        };

        let collected = collect_required_cas_hashes(&cas, &[snap_hash], &[cap], &[]).unwrap();
        assert!(collected.contains(&snap_hash));
        assert!(collected.contains(&f1));
        assert!(collected.contains(&f2));
        assert!(collected.contains(&proof_hash));
    }

    #[test]
    fn parse_remote_repo_url_supports_subpath_mounted_serverless_urls() {
        let p1 = parse_remote_repo_url("https://app.example.com/api/loom/repos/org/proj").unwrap();
        assert_eq!(p1.base_url, "https://app.example.com/api/loom");
        assert_eq!(p1.repo_slug, "org/proj");
        assert_eq!(p1.default_dir_name, "proj");
        assert!(p1.has_base_path());
        assert_eq!(
            p1.canonical_url(),
            "https://app.example.com/api/loom/repos/org/proj"
        );
        assert_eq!(parse_remote_repo_url(&p1.canonical_url()).unwrap(), p1);

        let p2 = parse_remote_repo_url("https://api.example.com/prod/repos/my-repo.loom/").unwrap();
        assert_eq!(p2.base_url, "https://api.example.com/prod");
        assert_eq!(p2.repo_slug, "my-repo");
        assert_eq!(p2.default_dir_name, "my-repo");
        assert_eq!(
            p2.canonical_url(),
            "https://api.example.com/prod/repos/my-repo"
        );

        let p3 =
            parse_remote_repo_url("https://app.example.com/api/loom/v1/repos/org/proj").unwrap();
        assert_eq!(p3.base_url, "https://app.example.com/api/loom");
        assert_eq!(p3.repo_slug, "org/proj");
        assert_eq!(p3, p1);

        let p4 = parse_remote_repo_url("https://loom.example.com/v1/repos/org/proj").unwrap();
        assert_eq!(p4.base_url, "https://loom.example.com");
        assert_eq!(p4.repo_slug, "org/proj");
        assert!(!p4.has_base_path());
        assert_eq!(p4.canonical_url(), "https://loom.example.com/org/proj");

        assert!(parse_remote_repo_url("https://app.example.com/../repos/org/proj").is_err());
        assert!(parse_remote_repo_url("https://app.example.com/api//repos/org/proj").is_err());
        assert!(parse_remote_repo_url("https://app.example.com/api/repos/a/b/c").is_err());
    }

    #[test]
    fn remote_event_to_sse_frame_formats_expected_wire_lines() {
        let ev1 = RemoteEvent {
            id: "1".into(),
            seq: 1,
            repo: "org/proj".into(),
            timestamp_ns: 1000,
            payload: RemoteEventPayload::RefUpdated {
                branch: "main".into(),
                head_capsule_id: Some("cap-1".into()),
                head_snapshot_cas: None,
                accepted_capsules: 1,
                accepted_patches: 2,
            },
        };
        let frame1 = ev1.to_sse_frame().unwrap();
        assert!(frame1.starts_with("id: 1\nevent: ref_updated\ndata: "));
        assert!(frame1.ends_with("\n\n"));
        let json1 = frame1
            .lines()
            .find_map(|l| l.strip_prefix("data: "))
            .unwrap();
        let decoded1: RemoteEvent = serde_json::from_str(json1).unwrap();
        assert_eq!(decoded1, ev1);

        let ev2 = RemoteEvent {
            id: "2".into(),
            seq: 2,
            repo: "org/proj".into(),
            timestamp_ns: 2000,
            payload: RemoteEventPayload::NegativeEdgeAdded {
                edge_id: "ne-1".into(),
                failure_kind: FailureKind::Deadlock,
                touched_symbols: vec!["crate::foo".into()],
                lesson_summary: "avoid lock across await".into(),
            },
        };
        let frame2 = ev2.to_sse_frame().unwrap();
        assert!(frame2.starts_with("id: 2\nevent: negative_edge_added\ndata: "));
        assert!(frame2.ends_with("\n\n"));
    }

    #[test]
    fn presigned_cas_transfer_fields_omit_when_empty_and_roundtrip_when_set() {
        let empty_has = CasHasResponse {
            missing: vec![],
            upload_urls: BTreeMap::new(),
        };
        let empty_json = serde_json::to_string(&empty_has).unwrap();
        assert!(!empty_json.contains("upload_urls"));

        let empty_pull = RemotePullResponse::default();
        let empty_pull_json = serde_json::to_string(&empty_pull).unwrap();
        assert!(!empty_pull_json.contains("download_urls"));

        let mut upload_urls = BTreeMap::new();
        upload_urls.insert(
            "aa".repeat(32),
            CasTransferTarget {
                url: "https://r2.example.com/bucket/aa.zst?sig=1".into(),
                method: Some("PUT".into()),
                headers: BTreeMap::from([("x-amz-acl".into(), "private".into())]),
                encoding: Some("zstd".into()),
            },
        );
        let pop_has = CasHasResponse {
            missing: vec![],
            upload_urls,
        };
        let pop_json = serde_json::to_string(&pop_has).unwrap();
        let back: CasHasResponse = serde_json::from_str(&pop_json).unwrap();
        assert_eq!(back, pop_has);
    }
}
