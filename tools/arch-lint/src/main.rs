//! `cargo run -p arch-lint` checks the workspace. Exit code 1 means a rule is violated.
#![forbid(unsafe_code)]

use std::process::{Command, ExitCode};

fn main() -> ExitCode {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let out = match Command::new(cargo)
        .args(["metadata", "--format-version", "1"])
        .output()
    {
        Ok(o) if o.status.success() => o.stdout,
        Ok(o) => {
            eprintln!(
                "cargo metadata failed: {}",
                String::from_utf8_lossy(&o.stderr)
            );
            return ExitCode::from(2);
        }
        Err(e) => {
            eprintln!("cannot run cargo: {e}");
            return ExitCode::from(2);
        }
    };
    let meta: serde_json::Value = match serde_json::from_slice(&out) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("cannot parse cargo metadata: {e}");
            return ExitCode::from(2);
        }
    };
    match arch_lint::check(&meta, true) {
        Ok(v) if v.is_empty() => {
            println!("arch-lint: OK (all dependency-boundary and source rules pass)");
            ExitCode::SUCCESS
        }
        Ok(v) => {
            for x in &v {
                eprintln!("[{}] {}", x.rule, x.detail);
            }
            eprintln!("arch-lint: {} violation(s)", v.len());
            ExitCode::from(1)
        }
        Err(e) => {
            eprintln!("arch-lint: {e}");
            ExitCode::from(2)
        }
    }
}
