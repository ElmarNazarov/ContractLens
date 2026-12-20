//! Refusals of the authorization code (CL-FR-38, CL-NFR-18): malformed credentials files, unusable
//! key sets, algorithms outside the allowed list, and the limits and life cycle of service principals.
mod support;

use axum::http::{HeaderMap, StatusCode};
use contractlens_server::auth::{
    AuthConfig, Authenticator, OidcConfig, load_jwks, parse_token_list,
};
use serde_json::json;
use support::team;

fn file(name: &str, text: &str) -> String {
    let p = std::env::temp_dir().join(format!("cl-{name}-{}.json", uuid::Uuid::new_v4().simple()));
    std::fs::write(&p, text).unwrap();
    p.to_string_lossy().into_owned()
}

#[test]
fn malformed_token_entries_are_refused_as_a_whole() {
    let h = "0a".repeat(32);
    for bad in [
        "lonely".to_string(),
        format!(":{h}"),
        "x:".to_string(),
        format!("x:{}", &h[1..]),
        format!("x:{}", "zz".repeat(32)),
        // One bad entry refuses the list: a typo must not silently drop a credential.
        format!("good:{h}\nbad:{}", "g".repeat(64)),
    ] {
        let e = parse_token_list(&bad).expect_err(&bad);
        assert!(e.contains("principal:sha256hex"), "{bad}: {e}");
    }
    let l = parse_token_list(&format!("x:{}", h.to_uppercase())).unwrap();
    assert_eq!(l[0].sha256, h, "hashes are compared in lower case");
    assert!(parse_token_list("# nobody\n\n , \n").unwrap().is_empty());
}

#[test]
fn an_unusable_key_set_is_refused_with_its_reason() {
    for (text, why) in [(r#"{"keys":[]}"#, "no keys"), ("not json", "jwks")] {
        let p = file("jwks", text);
        let e = load_jwks(&p).unwrap_err();
        assert!(e.contains(why), "{text}: {e}");
        std::fs::remove_file(&p).unwrap();
    }
    assert!(load_jwks("/no/such/jwks.json").is_err());
}

#[test]
fn a_symmetric_algorithm_is_refused_even_when_the_key_names_it() {
    // The key set is public: were HS256 accepted because a key says so, anyone could sign.
    let x = "A".repeat(43);
    let p = file(
        "jwks",
        &json!({"keys": [{"kty": "EC", "crv": "P-256", "x": x, "y": x, "kid": "k", "alg": "HS256"}]}).to_string(),
    );
    let with = |algorithms: Option<Vec<String>>| {
        Authenticator::new(
            false,
            AuthConfig {
                oidc: Some(OidcConfig {
                    issuer: "https://idp.example.test".into(),
                    audience: "contractlens-api".into(),
                    jwks_file: p.clone(),
                    principal_claim: "sub".into(),
                    algorithms,
                }),
                ..Default::default()
            },
        )
    };
    let e = with(Some(vec!["HS256".into()])).err().unwrap();
    assert!(e.contains("HS256") && e.contains("asymmetric"), "{e}");
    let a = with(None).unwrap();
    let mut head = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256);
    head.kid = Some("k".into());
    let exp = contractlens_server::db::now_ms() / 1000 + 600;
    let claims = json!({"iss": "https://idp.example.test", "aud": "contractlens-api", "sub": "eve", "exp": exp});
    let key = jsonwebtoken::EncodingKey::from_secret(x.as_bytes()).unwrap();
    let tok = jsonwebtoken::encode(&head, &claims, &key).unwrap();
    let mut h = HeaderMap::new();
    h.insert("authorization", format!("Bearer {tok}").parse().unwrap());
    assert!(a.authenticate(&h).is_err());
    std::fs::remove_file(&p).unwrap();
}

#[test]
fn a_broken_tokens_file_keeps_the_credentials_in_force() {
    let hash = contractlens_server::auth::token_hash;
    let p = file("tokens", &format!("ci:{}\n", hash("first")));
    let a = Authenticator::new(
        false,
        AuthConfig {
            tokens_file: Some(p.clone()),
            ..Default::default()
        },
    )
    .unwrap();
    let who = |tok: &str| {
        let mut h = HeaderMap::new();
        h.insert("authorization", format!("Bearer {tok}").parse().unwrap());
        a.authenticate(&h).ok().map(|p| p.id)
    };
    let write = |text: &str, later: u64| {
        std::fs::write(&p, text).unwrap();
        let t = std::time::SystemTime::now() + std::time::Duration::from_secs(later);
        let f = std::fs::File::options().write(true).open(&p).unwrap();
        f.set_modified(t).unwrap();
    };
    assert!(!a.reload_if_changed().unwrap(), "nothing changed");
    assert_eq!(who("first").as_deref(), Some("ci"));
    write("ci:oops\n", 10);
    assert!(a.reload_if_changed().is_err());
    assert_eq!(who("first").as_deref(), Some("ci"));
    write(&format!("ci:{}\n", hash("second")), 20);
    assert!(a.reload_if_changed().unwrap());
    assert_eq!((who("first"), who("second")), (None, Some("ci".into())));
    assert!(!a.reload_if_changed().unwrap());
    std::fs::remove_file(&p).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn service_principals_have_limits_and_stay_revoked() {
    let t = team("svclimits", &["owner"], json!({})).await;
    let o = Some("owner");
    let p = t
        .ok_as(o, "POST", "/v1/projects", Some(json!({"name": "p"})))
        .await;
    let uri = format!(
        "/v1/projects/{}/service-principals",
        p["id"].as_str().unwrap()
    );
    for bad in [
        json!({"name": ""}),
        json!({"name": "   "}),
        json!({"name": "n".repeat(101)}),
        json!({"name": "ci", "ttlSeconds": 0}),
        json!({"name": "ci", "ttlSeconds": 90 * 86_400 + 1}),
    ] {
        let (s, e) = t.as_(o, "POST", &uri, Some(bad.clone())).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{bad}: {e}");
        assert_eq!(e["code"], "INVALID_INPUT", "{bad}: {e}");
    }
    let longest = json!({"name": "n".repeat(100), "ttlSeconds": 90 * 86_400});
    let sp = t.ok_as(o, "POST", &uri, Some(longest)).await;
    let one = format!("/v1/service-principals/{}", sp["id"].as_str().unwrap());
    let zero = Some(json!({"ttlSeconds": 0}));
    let (s, e) = t.as_(o, "POST", &format!("{one}/rotate"), zero).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{e}");

    let first = t.ok_as(o, "POST", &format!("{one}/revoke"), None).await;
    assert!(first["revokedAt"].is_u64(), "{first}");
    // Revoking again changes nothing, and a rotation never brings the principal back.
    let again = t.ok_as(o, "POST", &format!("{one}/revoke"), None).await;
    assert_eq!(again["revokedAt"], first["revokedAt"]);
    let (s, e) = t.as_(o, "POST", &format!("{one}/rotate"), None).await;
    assert_eq!(s, StatusCode::CONFLICT, "{e}");
    assert!(e.get("token").is_none(), "{e}");
}
