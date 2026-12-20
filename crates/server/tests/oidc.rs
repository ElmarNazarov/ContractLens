//! OIDC bearer tokens against a pinned JWKS (CL-FR-38, §17.3 "team OIDC plus TLS"): valid
//! tokens authenticate as `oidc:<sub>`, every malformed, forged, expired or mis-scoped token
//! is 401, and a rotated JWKS is picked up without a restart.
use axum::body::Body;
use axum::http::{Request, StatusCode};
use base64::Engine as _;
use contractlens_server::{api, auth, state};
use http_body_util::BodyExt;
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

const ISS: &str = "https://idp.example.test/realms/contractlens";
const AUD: &str = "contractlens-api";

fn b64(b: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

struct Key {
    der: Vec<u8>,
    raw: Vec<u8>,
}

fn key(alg: &'static rcgen::SignatureAlgorithm) -> Key {
    let kp = rcgen::KeyPair::generate_for(alg).unwrap();
    Key {
        der: kp.serialize_der(),
        raw: kp.public_key_raw().to_vec(),
    }
}

fn ec_jwk(k: &Key, kid: &str) -> Value {
    assert_eq!(k.raw.len(), 65);
    json!({"kty": "EC", "crv": "P-256", "x": b64(&k.raw[1..33]), "y": b64(&k.raw[33..]), "kid": kid, "alg": "ES256", "use": "sig"})
}

fn ed_jwk(k: &Key, kid: &str) -> Value {
    json!({"kty": "OKP", "crv": "Ed25519", "x": b64(&k.raw), "kid": kid})
}

fn now() -> u64 {
    contractlens_server::db::now_ms() / 1000
}

fn claims(sub: Option<&str>) -> Value {
    let mut c = json!({"iss": ISS, "aud": AUD, "exp": now() + 600, "iat": now()});
    if let Some(s) = sub {
        c["sub"] = json!(s);
    }
    c
}

fn es256(k: &Key, kid: Option<&str>, c: &Value) -> String {
    let mut h = Header::new(Algorithm::ES256);
    h.kid = kid.map(String::from);
    jsonwebtoken::encode(&h, c, &EncodingKey::from_ec_der(&k.der)).unwrap()
}

fn eddsa(k: &Key, kid: Option<&str>, c: &Value) -> String {
    let mut h = Header::new(Algorithm::EdDSA);
    h.kid = kid.map(String::from);
    jsonwebtoken::encode(&h, c, &EncodingKey::from_ed_der(&k.der)).unwrap()
}

struct T {
    app: axum::Router,
    st: state::St,
    jwks: std::path::PathBuf,
}

async fn app(jwks: &Value) -> T {
    let d = std::env::temp_dir().join(format!("cl-oidc-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&d).unwrap();
    let path = d.join("jwks.json");
    std::fs::write(&path, jwks.to_string()).unwrap();
    let cfg: state::Config = serde_json::from_value(json!({
        "dataDir": d.to_string_lossy(), "mode": "team",
        "auth": {"tokens": [{"sha256": auth::token_hash("admin-token"), "principal": "admin"}],
                 "oidc": {"issuer": ISS, "audience": AUD, "jwksFile": path.to_string_lossy()}},
    }))
    .unwrap();
    let st = Arc::new(state::AppState::new(cfg).await.unwrap());
    T {
        app: api::router(st.clone())
            .layer(axum::middleware::from_fn(contractlens_server::middleware)),
        st,
        jwks: path,
    }
}

impl T {
    async fn get(&self, uri: &str, token: &str) -> (StatusCode, Value) {
        self.send("GET", uri, None, token).await
    }
    async fn send(
        &self,
        method: &str,
        uri: &str,
        body: Option<Value>,
        token: &str,
    ) -> (StatusCode, Value) {
        let mut b = Request::builder()
            .method(method)
            .uri(uri)
            .header("authorization", format!("Bearer {token}"));
        let body = match body {
            Some(v) => {
                b = b.header("content-type", "application/json");
                Body::from(v.to_string())
            }
            None => Body::empty(),
        };
        let r = self
            .app
            .clone()
            .oneshot(b.body(body).unwrap())
            .await
            .unwrap();
        let s = r.status();
        let bytes = r.into_body().collect().await.unwrap().to_bytes();
        (s, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn oidc_tokens_are_validated_against_the_pinned_jwks() {
    let ec = key(&rcgen::PKCS_ECDSA_P256_SHA256);
    let ed = key(&rcgen::PKCS_ED25519);
    let t = app(&json!({"keys": [ec_jwk(&ec, "k-ec"), ed_jwk(&ed, "k-ed")]})).await;
    let (s, p) = t
        .send(
            "POST",
            "/v1/projects",
            Some(json!({"name": "oidc"})),
            "admin-token",
        )
        .await;
    assert_eq!(s, StatusCode::CREATED);
    let pid = p["id"].as_str().unwrap().to_string();
    let (s, _) = t
        .send(
            "POST",
            &format!("/v1/projects/{pid}/members"),
            Some(json!({"principal": "oidc:alice", "role": "Developer"})),
            "admin-token",
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let uri = format!("/v1/projects/{pid}");

    // Valid tokens: ES256 (key with its own alg) and EdDSA (alg from the allowlist).
    let good = es256(&ec, Some("k-ec"), &claims(Some("alice")));
    let (s, v) = t.get(&uri, &good).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["members"]["oidc:alice"], "Developer");
    let (s, _) = t
        .get(&uri, &eddsa(&ed, Some("k-ed"), &claims(Some("alice"))))
        .await;
    assert_eq!(s, StatusCode::OK);
    // An authenticated non-member sees no project (404, no existence oracle).
    let (s, _) = t
        .get(&uri, &es256(&ec, Some("k-ec"), &claims(Some("bob"))))
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    let mut bad: Vec<(&str, String)> = vec![];
    let mut c = claims(Some("alice"));
    c["iss"] = json!("https://evil.example.test");
    bad.push(("wrong issuer", es256(&ec, Some("k-ec"), &c)));
    let mut c = claims(Some("alice"));
    c["aud"] = json!("another-api");
    bad.push(("wrong audience", es256(&ec, Some("k-ec"), &c)));
    let mut c = claims(Some("alice"));
    c["exp"] = json!(now() - 3600);
    bad.push(("expired", es256(&ec, Some("k-ec"), &c)));
    let mut c = claims(Some("alice"));
    c.as_object_mut().unwrap().remove("exp");
    bad.push(("missing exp", es256(&ec, Some("k-ec"), &c)));
    let mut c = claims(Some("alice"));
    c.as_object_mut().unwrap().remove("aud");
    bad.push(("missing aud", es256(&ec, Some("k-ec"), &c)));
    let mut c = claims(Some("alice"));
    c["nbf"] = json!(now() + 3600);
    bad.push(("not yet valid", es256(&ec, Some("k-ec"), &c)));
    bad.push((
        "unknown kid",
        es256(&ec, Some("k-other"), &claims(Some("alice"))),
    ));
    bad.push((
        "no kid with two keys",
        es256(&ec, None, &claims(Some("alice"))),
    ));
    bad.push((
        "missing principal claim",
        es256(&ec, Some("k-ec"), &claims(None)),
    ));
    let mut c = claims(Some("alice"));
    c["sub"] = json!("");
    bad.push(("empty principal claim", es256(&ec, Some("k-ec"), &c)));
    // Signed by a key that is not pinned, under a pinned kid.
    let rogue = key(&rcgen::PKCS_ECDSA_P256_SHA256);
    bad.push((
        "foreign key",
        es256(&rogue, Some("k-ec"), &claims(Some("alice"))),
    ));
    // Algorithm confusion: HS256 with the public key bytes (or its JWK text) as HMAC secret.
    let mut h = Header::new(Algorithm::HS256);
    h.kid = Some("k-ec".into());
    bad.push((
        "HS256 with the public key",
        jsonwebtoken::encode(
            &h,
            &claims(Some("alice")),
            &EncodingKey::from_secret(&ec.raw).unwrap(),
        )
        .unwrap(),
    ));
    bad.push((
        "HS256 with the JWK text",
        jsonwebtoken::encode(
            &h,
            &claims(Some("alice")),
            &EncodingKey::from_secret(ec_jwk(&ec, "k-ec").to_string().as_bytes()).unwrap(),
        )
        .unwrap(),
    ));
    // A token claiming the EC key but signed EdDSA (algorithm not the key's own).
    bad.push((
        "alg differs from the key",
        eddsa(&ed, Some("k-ec"), &claims(Some("alice"))),
    ));
    // Unsigned tokens.
    let payload = b64(claims(Some("alice")).to_string().as_bytes());
    bad.push((
        "alg none",
        format!("{}.{payload}.", b64(br#"{"alg":"none","kid":"k-ec"}"#)),
    ));
    bad.push((
        "empty signature",
        format!("{}.{payload}.", b64(br#"{"alg":"ES256","kid":"k-ec"}"#)),
    ));
    bad.push(("garbage", "not-a-jwt".into()));
    for (why, tok) in &bad {
        let (s, v) = t.get(&uri, tok).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "{why}: {v}");
        assert_eq!(v["code"], "UNAUTHENTICATED", "{why}");
    }

    // JWKS rotation: a new key set replaces the old one on reload (SIGHUP or file change).
    let next = key(&rcgen::PKCS_ECDSA_P256_SHA256);
    std::fs::write(
        &t.jwks,
        json!({"keys": [ec_jwk(&next, "k-next")]}).to_string(),
    )
    .unwrap();
    t.st.auth.reload().unwrap();
    let (s, _) = t.get(&uri, &good).await;
    assert_eq!(
        s,
        StatusCode::UNAUTHORIZED,
        "the retired key no longer signs"
    );
    let (s, _) = t
        .get(&uri, &es256(&next, Some("k-next"), &claims(Some("alice"))))
        .await;
    assert_eq!(s, StatusCode::OK);
    // With one key left, a token without kid uses it.
    let (s, _) = t
        .get(&uri, &es256(&next, None, &claims(Some("alice"))))
        .await;
    assert_eq!(s, StatusCode::OK);
    // A broken JWKS does not replace working keys.
    std::fs::write(&t.jwks, "{not json").unwrap();
    assert!(t.st.auth.reload().is_err());
    let (s, _) = t
        .get(&uri, &es256(&next, Some("k-next"), &claims(Some("alice"))))
        .await;
    assert_eq!(s, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_jwks_with_symmetric_keys_or_unknown_algorithms_is_refused_at_startup() {
    let d = std::env::temp_dir().join(format!("cl-oidc-bad-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&d).unwrap();
    let path = d.join("jwks.json");
    std::fs::write(
        &path,
        r#"{"keys":[{"kty":"oct","k":"c2VjcmV0","kid":"h"}]}"#,
    )
    .unwrap();
    let cfg = |algs: Value| -> state::Config {
        serde_json::from_value(json!({"dataDir": d.to_string_lossy(), "mode": "team",
            "auth": {"oidc": {"issuer": ISS, "audience": AUD, "jwksFile": path.to_string_lossy(), "algorithms": algs}}}))
        .unwrap()
    };
    let err = state::AppState::new(cfg(Value::Null)).await.err().unwrap();
    assert!(err.contains("symmetric"), "{err}");
    let ec = key(&rcgen::PKCS_ECDSA_P256_SHA256);
    std::fs::write(&path, json!({"keys": [ec_jwk(&ec, "k")]}).to_string()).unwrap();
    let err = state::AppState::new(cfg(json!(["HS256"])))
        .await
        .err()
        .unwrap();
    assert!(err.contains("HS256"), "{err}");
    // The refused starts released the metadata store.
    state::AppState::new(cfg(json!(["ES256"])))
        .await
        .map(|_| ())
        .expect("starts");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_tokens_file_is_reloaded_when_it_changes() {
    let d = std::env::temp_dir().join(format!("cl-tokens-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&d).unwrap();
    let file = d.join("tokens");
    std::fs::write(&file, format!("old:{}\n", auth::token_hash("old-token"))).unwrap();
    let cfg: state::Config =
        serde_json::from_value(json!({"dataDir": d.to_string_lossy(), "mode": "team",
        "auth": {"tokensFile": file.to_string_lossy()}}))
        .unwrap();
    let st = Arc::new(state::AppState::new(cfg).await.unwrap());
    let app = api::router(st.clone());
    let call = |tok: &'static str| {
        let app = app.clone();
        async move {
            app.oneshot(
                Request::builder()
                    .uri("/v1/projects")
                    .header("authorization", format!("Bearer {tok}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
            .status()
        }
    };
    assert_eq!(call("old-token").await, StatusCode::OK);
    assert_eq!(call("new-token").await, StatusCode::UNAUTHORIZED);
    // Rotation with overlap: both tokens valid, then the old one removed.
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(
        &file,
        format!(
            "old:{}\nnew:{}:exp={}\n",
            auth::token_hash("old-token"),
            auth::token_hash("new-token"),
            now() + 3600
        ),
    )
    .unwrap();
    st.auth.reload().unwrap();
    assert_eq!(call("old-token").await, StatusCode::OK);
    assert_eq!(call("new-token").await, StatusCode::OK);
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(&file, format!("new:{}\n", auth::token_hash("new-token"))).unwrap();
    // Detected by modification time (the server polls every 30 s and on SIGHUP).
    let _ = st.auth.reload_if_changed().unwrap();
    st.auth.reload().unwrap();
    assert_eq!(call("old-token").await, StatusCode::UNAUTHORIZED);
    assert_eq!(call("new-token").await, StatusCode::OK);
}
