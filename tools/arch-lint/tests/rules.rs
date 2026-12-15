//! The lint passes on the real workspace and fails on deliberate violations (ADR-0002 validation).
use serde_json::{json, Value};

fn real_metadata() -> Value {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let out = std::process::Command::new(cargo)
        .args(["metadata", "--format-version", "1"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("cargo metadata runs");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("valid metadata json")
}

#[test]
fn real_workspace_has_no_violations() {
    let v = arch_lint::check(&real_metadata(), true).expect("lint runs");
    assert!(v.is_empty(), "violations: {v:#?}");
}

/// Builds a tiny metadata document. `ws` are workspace crates, `edges` are (from, to) normal dependencies.
fn synthetic(ws: &[&str], external: &[&str], edges: &[(&str, &str)]) -> Value {
    let id = |n: &str| format!("{n} 0.1.0");
    let pkgs: Vec<Value> = ws
        .iter()
        .chain(external)
        .map(|n| json!({ "id": id(n), "name": n, "manifest_path": format!("/x/{n}/Cargo.toml") }))
        .collect();
    let nodes: Vec<Value> = ws
        .iter()
        .chain(external)
        .map(|n| {
            let deps: Vec<Value> = edges
                .iter()
                .filter(|(f, _)| f == n)
                .map(|(_, t)| json!({ "name": t, "pkg": id(t), "dep_kinds": [{ "kind": null }] }))
                .collect();
            json!({ "id": id(n), "deps": deps })
        })
        .collect();
    json!({ "packages": pkgs, "workspace_members": ws.iter().map(|n| id(n)).collect::<Vec<_>>(), "resolve": { "nodes": nodes } })
}

fn rules(v: &[arch_lint::Violation]) -> Vec<&'static str> {
    v.iter().map(|x| x.rule).collect()
}

#[test]
fn domain_depending_on_rusqlite_is_rejected() {
    let m = synthetic(
        &["pcs-domain"],
        &["rusqlite", "libsqlite3-sys"],
        &[("pcs-domain", "rusqlite"), ("rusqlite", "libsqlite3-sys")],
    );
    let v = arch_lint::check(&m, false).unwrap();
    assert!(rules(&v).contains(&"R1-external"), "{v:#?}");
    assert!(rules(&v).contains(&"R2-database"), "{v:#?}");
}

#[test]
fn application_reaching_infrastructure_transitively_is_rejected() {
    let m = synthetic(
        &[
            "pcs-domain",
            "pcs-ports",
            "pcs-application",
            "pcs-infra-sqlite",
        ],
        &[],
        &[
            ("pcs-application", "pcs-ports"),
            ("pcs-ports", "pcs-infra-sqlite"),
        ],
    );
    let v = arch_lint::check(&m, false).unwrap();
    assert!(rules(&v).contains(&"R3-protected"), "{v:#?}");
    assert!(
        rules(&v).contains(&"R1-layering"),
        "ports -> infra is a layering error: {v:#?}"
    );
}

#[test]
fn rusqlite_outside_the_sqlite_crate_is_rejected() {
    let m = synthetic(
        &["pcs-domain", "pcs-ports", "pcs-infra-localdisk"],
        &["rusqlite"],
        &[("pcs-infra-localdisk", "rusqlite")],
    );
    let v = arch_lint::check(&m, false).unwrap();
    assert!(rules(&v).contains(&"R2-database"), "{v:#?}");
}

#[test]
fn rusqlite_through_the_sqlite_crate_is_allowed() {
    let m = synthetic(
        &[
            "pcs-domain",
            "pcs-ports",
            "pcs-infra-sqlite",
            "pcs-core-api",
        ],
        &["rusqlite"],
        &[
            ("pcs-infra-sqlite", "rusqlite"),
            ("pcs-infra-sqlite", "pcs-ports"),
            ("pcs-core-api", "pcs-infra-sqlite"),
        ],
    );
    let v = arch_lint::check(&m, false).unwrap();
    assert!(v.is_empty(), "{v:#?}");
}

#[test]
fn any_telegram_or_tdlib_crate_is_rejected_while_the_gate_is_closed() {
    let m = synthetic(
        &["pcs-core-api"],
        &["tdlib-rs"],
        &[("pcs-core-api", "tdlib-rs")],
    );
    let v = arch_lint::check(&m, false).unwrap();
    assert!(rules(&v).contains(&"R4-telegram-gate"), "{v:#?}");
}

#[test]
fn async_runtime_in_ports_or_infrastructure_is_rejected() {
    for (krate, runtime) in [
        ("pcs-ports", "tokio"),
        ("pcs-infra-localdisk", "async-trait"),
        ("pcs-application", "futures"),
    ] {
        let m = synthetic(
            &["pcs-domain", "pcs-ports", krate],
            &[runtime],
            &[(krate, runtime)],
        );
        let v = arch_lint::check(&m, false).unwrap();
        assert!(
            rules(&v).contains(&"R7-runtime"),
            "{krate} -> {runtime}: {v:#?}"
        );
    }
}

#[test]
fn async_runtime_reached_transitively_is_rejected_but_allowed_in_the_composition_root() {
    let m = synthetic(
        &[
            "pcs-domain",
            "pcs-ports",
            "pcs-infra-localdisk",
            "pcs-core-api",
        ],
        &["helper", "tokio"],
        &[
            ("pcs-infra-localdisk", "helper"),
            ("helper", "tokio"),
            ("pcs-core-api", "tokio"),
        ],
    );
    let v = arch_lint::check(&m, false).unwrap();
    let r7: Vec<_> = v.iter().filter(|x| x.rule == "R7-runtime").collect();
    assert_eq!(r7.len(), 1, "only the infra crate is a violation: {v:#?}");
    assert!(r7[0].detail.contains("pcs-infra-localdisk"));
}

fn dev_edge(m: &mut Value, node: usize, to: &str) {
    let deps = m["resolve"]["nodes"][node]["deps"].as_array_mut().unwrap();
    deps.push(
        json!({ "name": to, "pkg": format!("{to} 0.1.0"), "dep_kinds": [{ "kind": "dev" }] }),
    );
}

fn unpublish(m: &mut Value, pkg: usize) {
    m["packages"][pkg]["publish"] = json!([]);
}

#[test]
fn protected_crates_may_not_dev_depend_on_infrastructure() {
    // D-2: infrastructure stays out of pcs-application, including dev-dependencies.
    let mut m = synthetic(
        &[
            "pcs-domain",
            "pcs-ports",
            "pcs-application",
            "pcs-infra-sqlite",
        ],
        &[],
        &[],
    );
    dev_edge(&mut m, 2, "pcs-infra-sqlite");
    let v = arch_lint::check(&m, false).unwrap();
    assert_eq!(rules(&v), vec!["R8-test-composition"], "{v:#?}");
}

#[test]
fn the_test_composition_crate_may_dev_depend_on_application_and_infrastructure() {
    let ws = [
        "pcs-domain",
        "pcs-ports",
        "pcs-application",
        "pcs-infra-sqlite",
        "pcs-infra-localdisk",
        "pcs-testkit",
        "pcs-integration-tests",
    ];
    let mut m = synthetic(&ws, &[], &[]);
    for t in &ws[..6] {
        dev_edge(&mut m, 6, t);
    }
    unpublish(&mut m, 6);
    let v = arch_lint::check(&m, false).unwrap();
    assert!(v.is_empty(), "{v:#?}");

    // Not unpublished, a normal edge, an unapproved dev edge, and a crate depending on it: all rejected.
    let mut m = synthetic(
        &[
            "pcs-domain",
            "pcs-ports",
            "pcs-core-api",
            "pcs-integration-tests",
        ],
        &[],
        &[
            ("pcs-integration-tests", "pcs-domain"),
            ("pcs-core-api", "pcs-integration-tests"),
        ],
    );
    dev_edge(&mut m, 3, "pcs-core-api");
    let v = arch_lint::check(&m, false).unwrap();
    let details: Vec<String> = v.iter().map(|x| x.detail.clone()).collect();
    assert!(
        details
            .iter()
            .any(|d| d.contains("must set publish = false")),
        "{v:#?}"
    );
    assert!(
        details
            .iter()
            .any(|d| d == "pcs-integration-tests must not depend on pcs-domain"),
        "{v:#?}"
    );
    assert!(
        details
            .iter()
            .any(|d| d == "pcs-integration-tests must not depend on pcs-core-api"),
        "{v:#?}"
    );
    assert!(
        details
            .iter()
            .any(|d| d == "pcs-core-api must not depend on pcs-integration-tests"),
        "{v:#?}"
    );
}
