//! Content-addressed store (CAS) for raw and derived blobs: schema source texts, SMT queries,
//! compiled artifacts and bundles (§17.4, CL-FR-38).
//!
//! Objects are named by the hex of their SHA-256 digest and never change. Two backends: a
//! directory (personal mode, or a volume shared by API and workers) and a private
//! S3-compatible bucket (team profile). Every read re-hashes the bytes: a mismatch is an
//! error, never corrupted content. Writes are idempotent: a unique temporary file is fsynced
//! and renamed into place (filesystem) or the object is uploaded whole (S3), so concurrent
//! writers of one digest and crashes mid-write never leave a partial object behind.
//!
//! Garbage collection ([`crate::retention::reap_cas`]) deletes only objects that no live
//! document references and that were not written within a grace period; the race against
//! concurrent writes is closed by the pin protocol in `AppState::cas_put` and `Db::cas_reap`.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Where CAS objects live (`cas` in the server configuration).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CasConfig {
    /// `fs` (a directory, default `<dataDir>/cas`) or `s3` (an S3-compatible bucket).
    #[serde(default = "fs_kind")]
    pub kind: String,
    /// Directory of the filesystem store (default `<dataDir>/cas`).
    #[serde(default)]
    pub dir: Option<String>,
    /// S3 bucket name.
    #[serde(default)]
    pub bucket: Option<String>,
    /// S3 endpoint URL, e.g. `http://seaweedfs:8333` (absent: AWS for `region`).
    #[serde(default)]
    pub endpoint: Option<String>,
    #[serde(default = "region")]
    pub region: String,
    /// Key prefix inside the bucket (e.g. `contractlens/cas`).
    #[serde(default)]
    pub prefix: String,
    /// File holding the S3 credentials: JSON `{"accessKeyId": .., "secretAccessKey": ..}`
    /// or two lines (key id, secret). Credentials are never read from the configuration
    /// itself or the environment.
    #[serde(default)]
    pub credentials_file: Option<String>,
    /// Allow a plain-HTTP endpoint (a private in-cluster or loopback S3 service only).
    #[serde(default)]
    pub allow_http: bool,
}

fn fs_kind() -> String {
    "fs".into()
}
fn region() -> String {
    "us-east-1".into()
}

impl Default for CasConfig {
    fn default() -> Self {
        CasConfig {
            kind: fs_kind(),
            dir: None,
            bucket: None,
            endpoint: None,
            region: region(),
            prefix: String::new(),
            credentials_file: None,
            allow_http: false,
        }
    }
}

/// One stored object as listed by the store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CasObject {
    /// `sha256:<hex>`.
    pub digest: String,
    /// Last write, Unix milliseconds.
    pub modified_ms: u64,
    pub size: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum CasError {
    NotFound,
    /// The stored bytes do not hash to their name.
    Corrupt,
    Io(String),
}

impl std::fmt::Display for CasError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CasError::NotFound => write!(f, "CAS object not found"),
            CasError::Corrupt => write!(f, "CAS object corrupted"),
            CasError::Io(e) => write!(f, "CAS: {e}"),
        }
    }
}

/// The hex part of a well-formed `sha256:<64 lowercase hex>` digest.
pub fn hex_of(digest: &str) -> Option<&str> {
    digest
        .strip_prefix("sha256:")
        .filter(|h| h.len() == 64 && h.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')))
}

fn is_hex_name(n: &str) -> bool {
    n.len() == 64 && n.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

fn ms(t: std::time::SystemTime) -> u64 {
    t.duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub enum Cas {
    Fs(FsCas),
    #[cfg(feature = "s3")]
    S3(S3Cas),
}

impl Cas {
    pub async fn open(cfg: &CasConfig, data_dir: &Path) -> Result<Cas, String> {
        match cfg.kind.as_str() {
            "fs" => {
                let dir = cfg
                    .dir
                    .as_ref()
                    .map(PathBuf::from)
                    .unwrap_or_else(|| data_dir.join("cas"));
                std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
                Ok(Cas::Fs(FsCas { dir }))
            }
            #[cfg(feature = "s3")]
            "s3" => Ok(Cas::S3(S3Cas::open(cfg)?)),
            #[cfg(not(feature = "s3"))]
            "s3" => Err("built without S3 support".into()),
            other => Err(format!("unknown cas.kind '{other}' (fs or s3)")),
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Cas::Fs(_) => "fs",
            #[cfg(feature = "s3")]
            Cas::S3(_) => "s3",
        }
    }

    /// Store `bytes` under `digest` (which must be their digest). Idempotent; an existing
    /// object that no longer matches its digest is replaced.
    pub async fn put(&self, digest: &str, bytes: &[u8]) -> Result<(), String> {
        let hex = hex_of(digest).ok_or("malformed digest")?.to_string();
        match self {
            Cas::Fs(f) => {
                let (dir, bytes, digest) = (f.dir.clone(), bytes.to_vec(), digest.to_string());
                tokio::task::spawn_blocking(move || fs_put(&dir, &hex, &digest, &bytes))
                    .await
                    .map_err(|e| e.to_string())?
            }
            #[cfg(feature = "s3")]
            Cas::S3(s) => s.put(&hex, bytes).await,
        }
    }

    /// The verified bytes of `digest`.
    pub async fn get(&self, digest: &str) -> Result<Vec<u8>, CasError> {
        let hex = hex_of(digest).ok_or(CasError::NotFound)?.to_string();
        let bytes = match self {
            Cas::Fs(f) => {
                let p = f.dir.join(&hex);
                match tokio::fs::read(&p).await {
                    Ok(b) => b,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        return Err(CasError::NotFound);
                    }
                    Err(e) => return Err(CasError::Io(e.to_string())),
                }
            }
            #[cfg(feature = "s3")]
            Cas::S3(s) => s.get(&hex).await?,
        };
        if contractlens_core::digest::sha256(&bytes) != digest {
            return Err(CasError::Corrupt);
        }
        Ok(bytes)
    }

    /// Remove an object (absent objects are not an error).
    pub async fn delete(&self, digest: &str) -> Result<(), String> {
        let hex = hex_of(digest).ok_or("malformed digest")?.to_string();
        match self {
            Cas::Fs(f) => match tokio::fs::remove_file(f.dir.join(&hex)).await {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(e.to_string()),
            },
            #[cfg(feature = "s3")]
            Cas::S3(s) => s.delete(&hex).await,
        }
    }

    /// Every stored object (temporary files excluded).
    pub async fn list(&self) -> Result<Vec<CasObject>, String> {
        match self {
            Cas::Fs(f) => {
                let dir = f.dir.clone();
                tokio::task::spawn_blocking(move || {
                    let mut out = vec![];
                    for e in std::fs::read_dir(&dir)
                        .map_err(|e| e.to_string())?
                        .flatten()
                    {
                        let name = e.file_name().to_string_lossy().to_string();
                        if !is_hex_name(&name) {
                            continue;
                        }
                        let Ok(md) = e.metadata() else { continue };
                        out.push(CasObject {
                            digest: format!("sha256:{name}"),
                            modified_ms: md.modified().map(ms).unwrap_or(0),
                            size: md.len(),
                        });
                    }
                    out.sort_by(|a, b| a.digest.cmp(&b.digest));
                    Ok(out)
                })
                .await
                .map_err(|e| e.to_string())?
            }
            #[cfg(feature = "s3")]
            Cas::S3(s) => s.list().await,
        }
    }

    /// Delete temporary files left by interrupted writes that are older than `cutoff_ms`.
    /// Returns how many were removed (S3 uploads are atomic and leave none).
    pub async fn sweep_tmp(&self, cutoff_ms: u64) -> Result<usize, String> {
        match self {
            Cas::Fs(f) => {
                let dir = f.dir.clone();
                tokio::task::spawn_blocking(move || sweep_tmp_dir(&dir, cutoff_ms))
                    .await
                    .map_err(|e| e.to_string())?
            }
            #[cfg(feature = "s3")]
            Cas::S3(_) => Ok(0),
        }
    }

    /// The directory of a filesystem store.
    pub fn dir(&self) -> Option<&Path> {
        match self {
            Cas::Fs(f) => Some(&f.dir),
            #[cfg(feature = "s3")]
            Cas::S3(_) => None,
        }
    }
}

pub struct FsCas {
    dir: PathBuf,
}

/// Write-once install of one object: verify an existing file (refreshing its modification
/// time), otherwise write a uniquely named temporary file in the same directory, fsync it,
/// rename it over the target (atomic; concurrent writers install identical bytes) and fsync
/// the directory. The temporary file is removed on every error path.
fn fs_put(dir: &Path, hex: &str, digest: &str, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let p = dir.join(hex);
    if let Ok(existing) = std::fs::read(&p)
        && contractlens_core::digest::sha256(&existing) == digest
    {
        // Refresh the modification time: the object was written again now.
        if let Ok(f) = std::fs::OpenOptions::new().write(true).open(&p) {
            let _ = f.set_modified(std::time::SystemTime::now());
        }
        return Ok(());
    }
    let tmp = dir.join(format!(".{hex}.{}.tmp", uuid::Uuid::new_v4().simple()));
    let res = (|| -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, &p)?;
        sync_dir(dir);
        Ok(())
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res.map_err(|e| format!("CAS write: {e}"))
}

/// fsync a directory so a rename into it survives a power loss (no-op where directories
/// cannot be opened, e.g. on Windows).
pub(crate) fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// Remove `*.tmp` files under `dir` (one level) last modified before `cutoff_ms`.
pub(crate) fn sweep_tmp_dir(dir: &Path, cutoff_ms: u64) -> Result<usize, String> {
    let mut n = 0;
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Ok(0);
    };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !name.ends_with(".tmp") {
            continue;
        }
        let Ok(md) = e.metadata() else { continue };
        if !md.is_file() || md.modified().map(ms).unwrap_or(u64::MAX) >= cutoff_ms {
            continue;
        }
        if std::fs::remove_file(e.path()).is_ok() {
            n += 1;
        }
    }
    Ok(n)
}

#[cfg(feature = "s3")]
pub struct S3Cas {
    store: object_store::aws::AmazonS3,
    prefix: String,
}

#[cfg(feature = "s3")]
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct S3Credentials {
    access_key_id: String,
    secret_access_key: String,
}

#[cfg(feature = "s3")]
fn read_credentials(path: &str) -> Result<S3Credentials, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    let text = text.trim();
    if text.starts_with('{') {
        return serde_json::from_str(text).map_err(|e| format!("{path}: {e}"));
    }
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    match (lines.next(), lines.next()) {
        (Some(k), Some(s)) => Ok(S3Credentials {
            access_key_id: k.to_string(),
            secret_access_key: s.to_string(),
        }),
        _ => Err(format!(
            "{path}: expected JSON {{accessKeyId, secretAccessKey}} or two lines"
        )),
    }
}

#[cfg(feature = "s3")]
impl S3Cas {
    fn open(cfg: &CasConfig) -> Result<S3Cas, String> {
        use object_store::aws::AmazonS3Builder;
        let bucket = cfg
            .bucket
            .as_deref()
            .filter(|b| !b.is_empty())
            .ok_or("cas.bucket is required for cas.kind s3")?;
        let creds_path = cfg
            .credentials_file
            .as_deref()
            .ok_or("cas.credentialsFile is required for cas.kind s3")?;
        let creds = read_credentials(creds_path)?;
        let mut b = AmazonS3Builder::new()
            .with_bucket_name(bucket)
            .with_region(&cfg.region)
            .with_access_key_id(creds.access_key_id)
            .with_secret_access_key(creds.secret_access_key);
        if let Some(ep) = &cfg.endpoint {
            if ep.starts_with("http://") && !cfg.allow_http {
                return Err(
                    "cas.endpoint is plain HTTP; set cas.allowHttp only for a private endpoint"
                        .into(),
                );
            }
            b = b
                .with_endpoint(ep)
                .with_allow_http(cfg.allow_http)
                .with_virtual_hosted_style_request(false);
        }
        let store = b.build().map_err(|e| format!("cas: {e}"))?;
        let prefix = cfg.prefix.trim_matches('/').to_string();
        Ok(S3Cas { store, prefix })
    }

    fn path(&self, hex: &str) -> object_store::path::Path {
        if self.prefix.is_empty() {
            object_store::path::Path::from(hex)
        } else {
            object_store::path::Path::from(format!("{}/{hex}", self.prefix))
        }
    }

    async fn put(&self, hex: &str, bytes: &[u8]) -> Result<(), String> {
        use object_store::ObjectStoreExt;
        let path = self.path(hex);
        // HEAD, then verify an existing object of the right size by its digest; anything
        // else (absent, wrong size, corrupted) is written whole: an S3 PUT is atomic, and
        // concurrent writers of one digest upload identical bytes.
        match self.store.head(&path).await {
            Ok(m) if m.size == bytes.len() as u64 => {
                let want = contractlens_core::digest::sha256(bytes);
                if let Ok(r) = self.store.get(&path).await
                    && let Ok(have) = r.bytes().await
                    && contractlens_core::digest::sha256(&have) == want
                {
                    return Ok(());
                }
            }
            Ok(_) | Err(object_store::Error::NotFound { .. }) => {}
            Err(e) => return Err(format!("CAS head: {e}")),
        }
        self.store
            .put(&path, object_store::PutPayload::from(bytes.to_vec()))
            .await
            .map(|_| ())
            .map_err(|e| format!("CAS put: {e}"))
    }

    async fn get(&self, hex: &str) -> Result<Vec<u8>, CasError> {
        use object_store::ObjectStoreExt;
        match self.store.get(&self.path(hex)).await {
            Ok(r) => r
                .bytes()
                .await
                .map(|b| b.to_vec())
                .map_err(|e| CasError::Io(e.to_string())),
            Err(object_store::Error::NotFound { .. }) => Err(CasError::NotFound),
            Err(e) => Err(CasError::Io(e.to_string())),
        }
    }

    async fn delete(&self, hex: &str) -> Result<(), String> {
        use object_store::ObjectStoreExt;
        match self.store.delete(&self.path(hex)).await {
            Ok(()) | Err(object_store::Error::NotFound { .. }) => Ok(()),
            Err(e) => Err(format!("CAS delete: {e}")),
        }
    }

    async fn list(&self) -> Result<Vec<CasObject>, String> {
        use futures_util::TryStreamExt;
        use object_store::ObjectStore;
        let prefix =
            (!self.prefix.is_empty()).then(|| object_store::path::Path::from(self.prefix.as_str()));
        let metas: Vec<object_store::ObjectMeta> = self
            .store
            .list(prefix.as_ref())
            .try_collect()
            .await
            .map_err(|e| format!("CAS list: {e}"))?;
        let mut out: Vec<CasObject> = metas
            .into_iter()
            .filter_map(|m| {
                let name = m.location.filename()?.to_string();
                is_hex_name(&name).then(|| CasObject {
                    digest: format!("sha256:{name}"),
                    modified_ms: m.last_modified.timestamp_millis().max(0) as u64,
                    size: m.size,
                })
            })
            .collect();
        out.sort_by(|a, b| a.digest.cmp(&b.digest));
        Ok(out)
    }
}

/// CAS references held by a document: string values under keys named `sha256` or ending in
/// `Ref`, and the strings of arrays under keys ending in `Refs` (the naming convention for
/// every field that points into the CAS). Other digests (`irDigest`, `sourceDigest`, ...)
/// name content, not stored objects, and do not keep anything alive.
pub fn refs_in(v: &serde_json::Value, out: &mut std::collections::BTreeSet<String>) {
    use serde_json::Value;
    match v {
        Value::Object(o) => {
            for (k, x) in o {
                let is_ref = k == "sha256" || k.ends_with("Ref");
                match x {
                    Value::String(s) if is_ref && hex_of(s).is_some() => {
                        out.insert(s.clone());
                    }
                    Value::Array(a) if k.ends_with("Refs") => {
                        for s in a.iter().filter_map(Value::as_str) {
                            if hex_of(s).is_some() {
                                out.insert(s.to_string());
                            }
                        }
                    }
                    _ => refs_in(x, out),
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|x| refs_in(x, out)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refs_follow_the_naming_convention() {
        let d = |c: char| format!("sha256:{}", c.to_string().repeat(64));
        let doc = serde_json::json!({
            "textRef": d('a'), "sourceDigest": d('b'), "irDigest": d('c'),
            "result": {"artifacts": [{"sha256": d('d')}], "report": {"results": [{"smtRef": d('e')}, {"smtRef": null}]}},
            "witnessRefs": [d('f')], "note": d('0'),
        });
        let mut out = std::collections::BTreeSet::new();
        refs_in(&doc, &mut out);
        let want: std::collections::BTreeSet<String> =
            ['a', 'd', 'e', 'f'].into_iter().map(d).collect();
        assert_eq!(out, want);
    }

    #[test]
    fn malformed_digests_are_rejected() {
        assert!(hex_of("sha256:abc").is_none());
        assert!(hex_of(&format!("sha256:{}", "A".repeat(64))).is_none());
        assert!(hex_of(&format!("sha256:{}", "../".repeat(21) + "a")).is_none());
        assert!(hex_of(&format!("sha256:{}", "0".repeat(64))).is_some());
    }
}
