//! Architecture lint (ADR-0002, INV-01, INV-30, LD-08).
//!
//! Checks the resolved Cargo dependency graph and the source of the protected crates.
//! Input is the JSON from `cargo metadata --format-version 1` so the rules can be tested on synthetic graphs.
#![forbid(unsafe_code)]

use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;

/// Crates that must stay free of infrastructure, database, provider and platform code.
pub const PROTECTED: [&str; 3] = ["pcs-domain", "pcs-ports", "pcs-application"];

/// External crates each protected crate may depend on directly (normal and build dependencies).
pub fn allowed_external(krate: &str) -> &'static [&'static str] {
    match krate {
        // unicode-normalization: approved C-3, pure Unicode algorithm, no I/O (C-4).
        "pcs-domain" => &[
            "uuid",
            "serde",
            "thiserror",
            "zeroize",
            "unicode-normalization",
        ],
        "pcs-ports" => &["serde", "thiserror"],
        // Grows in M3 (for example sha2, serde_json, tracing). Each addition is a reviewed change to this list.
        "pcs-application" => &[],
        _ => &[],
    }
}

/// Workspace crates each workspace crate may depend on (normal and build dependencies).
pub fn allowed_internal(krate: &str) -> &'static [&'static str] {
    match krate {
        "pcs-domain" => &[],
        "pcs-ports" => &["pcs-domain"],
        "pcs-application" => &["pcs-domain", "pcs-ports"],
        "pcs-infra-sqlite" | "pcs-infra-localdisk" | "pcs-infra-crypto" | "pcs-testkit" => {
            &["pcs-domain", "pcs-ports"]
        }
        "pcs-core-api" => &[
            "pcs-domain",
            "pcs-ports",
            "pcs-application",
            "pcs-infra-sqlite",
            "pcs-infra-localdisk",
            "pcs-infra-crypto",
        ],
        "arch-lint" => &[],
        // Test-only composition crate (D-2): no normal dependencies at all. Its dev-dependencies are
        // checked by R8.
        TEST_COMPOSITION => &[],
        _ => &[],
    }
}

/// Database crates may appear only below this crate (ADR-0005).
pub const DB_OWNER: &str = "pcs-infra-sqlite";
pub const DB_CRATES: [&str; 2] = ["rusqlite", "libsqlite3-sys"];

/// No crate in the workspace graph may have a name containing one of these (LD-07, INV-29: no Telegram code yet).
pub const FORBIDDEN_NAME_PARTS: [&str; 4] = ["tdlib", "tdjson", "telegram", "grammers"];

/// Async runtimes and runtime-coupled helpers (C-1). Only the composition root may choose an executor.
pub const RUNTIME_CRATES: [&str; 8] = [
    "tokio",
    "async-std",
    "smol",
    "async-executor",
    "futures",
    "futures-executor",
    "async-trait",
    "async-global-executor",
];

/// Workspace crates allowed to reach a runtime crate (the composition root, later).
pub const RUNTIME_ALLOWED_IN: [&str; 1] = ["pcs-core-api"];

/// Source text that must not appear in protected crates (INV-01, ADR-0005, LD-08).
pub const FORBIDDEN_SOURCE: [&str; 8] = [
    "rusqlite",
    "libsqlite3",
    "tdlib",
    "tdjson",
    "cfg(windows",
    "cfg(unix",
    "target_os",
    "std::os::",
];

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Violation {
    pub rule: &'static str,
    pub detail: String,
}

/// The test-only composition crate (D-2). It has no library code and no normal dependencies.
pub const TEST_COMPOSITION: &str = "pcs-integration-tests";
/// The only workspace crates it may reach, and only as dev-dependencies.
pub const TEST_COMPOSITION_DEV_DEPS: [&str; 6] = [
    "pcs-domain",
    "pcs-ports",
    "pcs-application",
    "pcs-infra-sqlite",
    "pcs-infra-localdisk",
    "pcs-testkit",
];

struct Graph {
    names: BTreeMap<String, String>, // package id -> name
    workspace: BTreeSet<String>,     // workspace package ids
    manifest: BTreeMap<String, String>,
    deps: BTreeMap<String, Vec<String>>, // id -> normal/build dependency ids
    dev_deps: BTreeMap<String, Vec<String>>, // id -> dev-only dependency ids
    unpublished: BTreeSet<String>,       // ids with `publish = false`
}

fn parse(meta: &Value) -> Result<Graph, String> {
    let mut names = BTreeMap::new();
    let mut manifest = BTreeMap::new();
    let mut unpublished = BTreeSet::new();
    for p in meta["packages"]
        .as_array()
        .ok_or("metadata has no packages")?
    {
        let id = p["id"].as_str().ok_or("package without id")?.to_string();
        // `publish = false` appears as an empty registry list.
        if p["publish"].as_array().is_some_and(|a| a.is_empty()) {
            unpublished.insert(id.clone());
        }
        names.insert(
            id.clone(),
            p["name"]
                .as_str()
                .ok_or("package without name")?
                .to_string(),
        );
        manifest.insert(
            id,
            p["manifest_path"].as_str().unwrap_or_default().to_string(),
        );
    }
    let workspace: BTreeSet<String> = meta["workspace_members"]
        .as_array()
        .ok_or("metadata has no workspace_members")?
        .iter()
        .filter_map(|v| v.as_str().map(String::from))
        .collect();
    let mut deps = BTreeMap::new();
    let mut dev_deps = BTreeMap::new();
    for n in meta["resolve"]["nodes"]
        .as_array()
        .ok_or("metadata has no resolve graph (do not use --no-deps)")?
    {
        let id = n["id"].as_str().ok_or("node without id")?.to_string();
        let mut out = vec![];
        let mut dev_out = vec![];
        for d in n["deps"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
            let non_dev = d["dep_kinds"]
                .as_array()
                .map(|ks| ks.iter().any(|k| k["kind"].as_str() != Some("dev")))
                .unwrap_or(true);
            if let Some(pkg) = d["pkg"].as_str() {
                if non_dev {
                    out.push(pkg.to_string());
                } else {
                    dev_out.push(pkg.to_string());
                }
            }
        }
        deps.insert(id.clone(), out);
        dev_deps.insert(id, dev_out);
    }
    Ok(Graph {
        names,
        workspace,
        manifest,
        deps,
        dev_deps,
        unpublished,
    })
}

impl Graph {
    fn name<'a>(&'a self, id: &'a str) -> &'a str {
        self.names.get(id).map(String::as_str).unwrap_or(id)
    }
    fn id_of(&self, name: &str) -> Option<&String> {
        self.workspace.iter().find(|id| self.name(id) == name)
    }
    /// Transitive normal/build closure, with the path that reached each crate.
    fn closure(&self, root: &str) -> BTreeMap<String, Vec<String>> {
        let mut seen: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut q = VecDeque::from([(root.to_string(), vec![self.name(root).to_string()])]);
        while let Some((id, path)) = q.pop_front() {
            for d in self.deps.get(&id).map(Vec::as_slice).unwrap_or(&[]) {
                if !seen.contains_key(d) {
                    let mut p = path.clone();
                    p.push(self.name(d).to_string());
                    seen.insert(d.clone(), p.clone());
                    q.push_back((d.clone(), p));
                }
            }
        }
        seen
    }
}

/// Runs every graph rule. `check_source` additionally scans protected crate sources on disk.
pub fn check(meta: &Value, check_source: bool) -> Result<Vec<Violation>, String> {
    let g = parse(meta)?;
    let mut v = BTreeSet::new();
    let ws_names: BTreeSet<String> = g
        .workspace
        .iter()
        .map(|id| g.name(id).to_string())
        .collect();

    for id in &g.workspace {
        let me = g.name(id).to_string();
        // R1: direct dependencies follow the layering and external allowlists.
        for d in g.deps.get(id).map(Vec::as_slice).unwrap_or(&[]) {
            let dn = g.name(d);
            if g.workspace.contains(d) {
                if !allowed_internal(&me).contains(&dn) {
                    v.insert(Violation {
                        rule: "R1-layering",
                        detail: format!("{me} must not depend on {dn}"),
                    });
                }
            } else if PROTECTED.contains(&me.as_str()) && !allowed_external(&me).contains(&dn) {
                v.insert(Violation {
                    rule: "R1-external",
                    detail: format!(
                        "{me} must not depend on external crate {dn} (not in its allowlist)"
                    ),
                });
            }
        }
        // R2: database crates only below pcs-infra-sqlite.
        for (dep, path) in g.closure(id) {
            let dn = g.name(&dep);
            if DB_CRATES.contains(&dn) {
                let via_owner = path.iter().any(|p| p == DB_OWNER);
                if me != DB_OWNER && !via_owner {
                    v.insert(Violation {
                        rule: "R2-database",
                        detail: format!(
                            "{dn} reached from {me} without going through {DB_OWNER}: {}",
                            path.join(" -> ")
                        ),
                    });
                }
                if PROTECTED.contains(&me.as_str()) {
                    v.insert(Violation {
                        rule: "R2-database",
                        detail: format!("protected crate {me} reaches {dn}: {}", path.join(" -> ")),
                    });
                }
            }
        }
    }
    // R3: protected crates never reach infrastructure crates, even transitively.
    for p in PROTECTED {
        if let Some(id) = g.id_of(p) {
            for (dep, path) in g.closure(id) {
                let dn = g.name(&dep);
                if ws_names.contains(dn) && (dn.starts_with("pcs-infra-") || dn == "pcs-core-api") {
                    v.insert(Violation {
                        rule: "R3-protected",
                        detail: format!("{p} reaches {dn}: {}", path.join(" -> ")),
                    });
                }
            }
        }
    }
    // R4: no Telegram or TDLib crate anywhere in the graph (gate closed).
    for name in g.names.values() {
        let lower = name.to_lowercase();
        if FORBIDDEN_NAME_PARTS.iter().any(|f| lower.contains(f)) {
            v.insert(Violation {
                rule: "R4-telegram-gate",
                detail: format!("crate {name} is in the dependency graph"),
            });
        }
    }
    // R7: no async runtime below the composition root (C-1).
    for id in &g.workspace {
        let me = g.name(id).to_string();
        if RUNTIME_ALLOWED_IN.contains(&me.as_str()) || me == "arch-lint" {
            continue;
        }
        for (dep, path) in g.closure(id) {
            let dn = g.name(&dep);
            if RUNTIME_CRATES.contains(&dn) {
                v.insert(Violation {
                    rule: "R7-runtime",
                    detail: format!("{me} reaches runtime crate {dn}: {}", path.join(" -> ")),
                });
            }
        }
    }
    // R8: test-only composition (D-2). Dev-dependencies do not count for R1, so they get their own rule.
    for id in &g.workspace {
        let me = g.name(id).to_string();
        let dev = g.dev_deps.get(id).map(Vec::as_slice).unwrap_or(&[]);
        let normal = g.deps.get(id).map(Vec::as_slice).unwrap_or(&[]);
        // (a) Protected crates stay free of infrastructure even in tests.
        if PROTECTED.contains(&me.as_str()) {
            for d in dev {
                let dn = g.name(d);
                if dn.starts_with("pcs-infra-") || dn == "pcs-core-api" || dn == TEST_COMPOSITION {
                    v.insert(Violation {
                        rule: "R8-test-composition",
                        detail: format!("protected crate {me} has a dev-dependency on {dn}"),
                    });
                }
            }
        }
        // (b) Nothing depends on the test composition crate, in any way.
        for d in normal.iter().chain(dev) {
            if g.name(d) == TEST_COMPOSITION {
                v.insert(Violation {
                    rule: "R8-test-composition",
                    detail: format!("{me} must not depend on {TEST_COMPOSITION}"),
                });
            }
        }
        // (c) The test composition crate reaches only its approved crates, only as dev-dependencies,
        // and is never published.
        if me == TEST_COMPOSITION {
            for d in dev {
                let dn = g.name(d);
                if g.workspace.contains(d) && !TEST_COMPOSITION_DEV_DEPS.contains(&dn) {
                    v.insert(Violation {
                        rule: "R8-test-composition",
                        detail: format!("{me} must not depend on {dn}"),
                    });
                }
            }
            if !g.unpublished.contains(id) {
                v.insert(Violation {
                    rule: "R8-test-composition",
                    detail: format!("{me} must set publish = false"),
                });
            }
        }
    }
    // R5, R6: source rules for protected crates.
    if check_source {
        for p in PROTECTED {
            let Some(id) = g.id_of(p) else { continue };
            let Some(m) = g.manifest.get(id) else {
                continue;
            };
            let dir = Path::new(m)
                .parent()
                .map(|d| d.join("src"))
                .unwrap_or_default();
            scan_sources(p, &dir, &mut v)?;
        }
    }
    Ok(v.into_iter().collect())
}

fn scan_sources(krate: &str, dir: &Path, v: &mut BTreeSet<Violation>) -> Result<(), String> {
    let lib = dir.join("lib.rs");
    let lib_text = std::fs::read_to_string(&lib).map_err(|e| format!("{}: {e}", lib.display()))?;
    if !lib_text.contains("#![forbid(unsafe_code)]") {
        v.insert(Violation {
            rule: "R5-unsafe",
            detail: format!("{krate}/src/lib.rs lacks #![forbid(unsafe_code)]"),
        });
    }
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).map_err(|e| format!("{}: {e}", d.display()))? {
            let p = e.map_err(|e| e.to_string())?.path();
            if p.is_dir() {
                stack.push(p);
                continue;
            }
            if p.extension().and_then(|x| x.to_str()) != Some("rs") {
                continue;
            }
            let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
            for (n, line) in text.lines().enumerate() {
                let code = line.split("//").next().unwrap_or("").to_lowercase();
                for f in FORBIDDEN_SOURCE {
                    if code.contains(f) {
                        v.insert(Violation {
                            rule: "R6-source",
                            detail: format!(
                                "{}:{}: `{f}` is not allowed in {krate}",
                                p.display(),
                                n + 1
                            ),
                        });
                    }
                }
            }
        }
    }
    Ok(())
}
