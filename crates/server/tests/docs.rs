//! The operations documentation matches the code: every configuration key, environment variable
//! and metric family is documented, and nothing documented is missing from the code.
use std::collections::BTreeSet;
use std::path::PathBuf;

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(repo().join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

fn camel(s: &str) -> String {
    let mut out = String::new();
    let mut up = false;
    for c in s.chars() {
        if c == '_' {
            up = true;
        } else if up {
            out.extend(c.to_uppercase());
            up = false;
        } else {
            out.push(c);
        }
    }
    out
}

/// Field names (camelCase) of `pub struct name { ... }` in a source file.
fn fields(src: &str, name: &str) -> Vec<String> {
    let start = src
        .find(&format!("pub struct {name} {{"))
        .unwrap_or_else(|| panic!("struct {name} not found"));
    let body = &src[start..];
    let body = &body[..body.find("\n}").unwrap()];
    body.lines()
        .skip(1)
        .map(str::trim)
        .filter(|l| l.starts_with("pub ") && l.contains(':'))
        .map(|l| {
            camel(
                l.trim_start_matches("pub ")
                    .split(':')
                    .next()
                    .unwrap()
                    .trim(),
            )
        })
        .collect()
}

fn vars(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let b = text.as_bytes();
    let mut i = 0;
    while let Some(off) = text[i..].find("CONTRACTLENS_") {
        let s = i + off;
        let mut e = s + "CONTRACTLENS_".len();
        while e < b.len() && (b[e].is_ascii_uppercase() || b[e].is_ascii_digit() || b[e] == b'_') {
            e += 1;
        }
        out.insert(text[s..e].trim_end_matches('_').to_string());
        i = e;
    }
    out
}

fn metric_names(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut i = 0;
    while let Some(off) = text[i..].find("contractlens_") {
        let s = i + off;
        let mut e = s + "contractlens_".len();
        let b = text.as_bytes();
        while e < b.len() && (b[e].is_ascii_lowercase() || b[e].is_ascii_digit() || b[e] == b'_') {
            e += 1;
        }
        let name = &text[s..e];
        // Exposition suffixes of histograms are not separate families.
        let base = ["_bucket", "_count", "_sum"]
            .iter()
            .find_map(|suf| name.strip_suffix(suf))
            .unwrap_or(name);
        // Crate names in prose (contractlens_server) are not metrics.
        if ![
            "contractlens_server",
            "contractlens_core",
            "contractlens_wasm_runtime",
        ]
        .contains(&base)
        {
            out.insert(base.to_string());
        }
        i = e;
    }
    out
}

#[test]
fn configuration_reference_covers_every_key_and_variable() {
    let doc = read("docs/operations/configuration.md");
    let mut missing = vec![];
    let mut want = |prefix: &str, src: &str, name: &str, skip: &[&str]| {
        for f in fields(&read(src), name) {
            if skip.contains(&f.as_str()) {
                continue;
            }
            let key = format!("`{prefix}{f}`");
            if !doc.contains(&key) {
                missing.push(key);
            }
        }
    };
    want(
        "",
        "crates/server/src/state.rs",
        "Config",
        &["auth", "tls", "telemetry", "quotas", "cas", "retention"],
    );
    want("cas.", "crates/server/src/cas.rs", "CasConfig", &[]);
    want(
        "retention.",
        "crates/server/src/retention.rs",
        "RetentionConfig",
        &[],
    );
    want(
        "auth.",
        "crates/server/src/auth.rs",
        "AuthConfig",
        &["oidc"],
    );
    want("auth.oidc.", "crates/server/src/auth.rs", "OidcConfig", &[]);
    want("tls.", "crates/server/src/lifecycle.rs", "TlsConfig", &[]);
    want(
        "telemetry.",
        "crates/server/src/telemetry.rs",
        "TelemetryConfig",
        &[],
    );
    want("quotas.", "crates/server/src/quota.rs", "QuotaConfig", &[]);
    for f in fields(&read("crates/server/src/auth.rs"), "TokenEntry") {
        if !doc.contains(&format!("`{f}`")) {
            missing.push(format!("auth.tokens[].{f}"));
        }
    }
    assert!(
        missing.is_empty(),
        "undocumented configuration keys: {missing:?}"
    );

    // Variables the server reads (configuration, probe) are documented; documented variables exist.
    let documented = vars(&doc);
    let mut read_by_server = vars(&read("crates/server/src/main.rs"));
    read_by_server.extend(vars(&read("crates/server/src/lifecycle.rs")));
    let undocumented: Vec<_> = read_by_server.difference(&documented).collect();
    assert!(
        undocumented.is_empty(),
        "undocumented variables: {undocumented:?}"
    );
    let mut code = BTreeSet::new();
    for dir in [
        "crates/server/src",
        "crates/cli/src",
        "crates/verify/src",
        "crates/compile/src",
    ] {
        for e in walk(&repo().join(dir)) {
            code.extend(vars(&std::fs::read_to_string(e).unwrap()));
        }
    }
    let stale: Vec<_> = documented.difference(&code).collect();
    assert!(
        stale.is_empty(),
        "documented variables no code reads: {stale:?}"
    );
}

fn walk(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut out = vec![];
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
    out
}

#[test]
fn metrics_reference_matches_the_registry() {
    let doc = metric_names(&read("docs/operations/metrics.md"));
    let code = metric_names(&read("crates/server/src/metrics.rs"));
    let undocumented: Vec<_> = code.difference(&doc).collect();
    assert!(
        undocumented.is_empty(),
        "undocumented metrics: {undocumented:?}"
    );
    let unknown: Vec<_> = doc.difference(&code).collect();
    assert!(
        unknown.is_empty(),
        "documented metrics the server does not expose: {unknown:?}"
    );
    // The metric contract (alerts and dashboards depend on these names).
    for name in [
        "contractlens_http_requests_total",
        "contractlens_http_request_duration_seconds",
        "contractlens_jobs",
        "contractlens_job_duration_seconds",
        "contractlens_obligations_total",
        "contractlens_solver_duration_seconds",
        "contractlens_solver_timeouts_total",
        "contractlens_witnesses_total",
        "contractlens_queue_depth",
        "contractlens_lease_expired_total",
        "contractlens_stale_results_total",
        "contractlens_artifact_bytes_total",
        "contractlens_provider_calls_total",
        "contractlens_cas_bytes",
        "contractlens_retention_purged_total",
        "contractlens_backup_last_success_timestamp_seconds",
    ] {
        assert!(
            code.contains(name),
            "{name} is part of the metrics contract"
        );
    }
}

#[test]
fn runbook_is_linked_and_its_links_resolve() {
    for (file, needle) in [
        ("README.md", "docs/operations/runbook.md"),
        ("SECURITY.md", "docs/operations/runbook.md"),
    ] {
        assert!(read(file).contains(needle), "{file} links the runbook");
    }
    for page in ["runbook.md", "configuration.md", "metrics.md"] {
        let text = read(&format!("docs/operations/{page}"));
        let mut rest = text.as_str();
        while let Some(i) = rest.find("](") {
            let after = &rest[i + 2..];
            let end = after.find(')').unwrap();
            let target = &after[..end];
            if !target.starts_with("http") && !target.starts_with('#') {
                let path = repo()
                    .join("docs/operations")
                    .join(target.split('#').next().unwrap());
                assert!(path.exists(), "{page}: broken link {target}");
            }
            rest = &after[end..];
        }
    }
    // Commands the runbook tells operators to run exist.
    let runbook = read("docs/operations/runbook.md");
    for (cmd, file) in [
        ("scripts/backup.sh", "scripts/backup.sh"),
        ("deploy/compose/init.sh", "deploy/compose/init.sh"),
        (
            "deploy/helm/contractlens",
            "deploy/helm/contractlens/Chart.yaml",
        ),
    ] {
        if runbook.contains(cmd) {
            assert!(
                repo().join(file).exists(),
                "{cmd} is referenced but missing"
            );
        }
    }
}
