//! Automated repository-level architecture and regression gates.
//!
//! Runs with zero OS dependencies under `cargo test --workspace` (Windows & Linux) to lock down:
//! - Non-injection invariant (no removed decorator crate, pipe, profile, or window class symbols).
//! - No raw Win32 `MessageBoxW` dialogs (use Mako's themed Glass dialogs).
//! - Centralized `GetKeyState` reads (only inside the canonical modifier helpers).
//! - Every workspace crate classified in CI's `#![forbid(unsafe_code)]` boundary and every
//!   executable crate built in CI's Windows binary step.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Crates allowed to contain Win32 FFI (`unsafe`). Everything else must enforce
/// `#![forbid(unsafe_code)]` and be listed in `.github/workflows/ci.yml` (`SAFE_CRATE_ROOTS`).
const FFI_CRATES: [&str; 2] = ["shell/platform-windows", "tools/shell-recovery"];

/// Only these three modifier helpers may query `GetKeyState(` directly so UI logic and unit
/// tests never read live global keyboard state unexpectedly.
const GET_KEY_STATE_ALLOWLIST: [&str; 3] = [
    "shell/platform-windows/src/app_window.rs",
    "shell/platform-windows/src/desktop/window.rs",
    "shell/platform-windows/src/glass_panels/spotlight.rs",
];

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn rel_posix(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap()
        .to_string_lossy()
        .replace('\\', "/")
}

fn collect_files(dir: &Path, exts: &[&str], out: &mut Vec<PathBuf>) {
    if !dir.exists() {
        return;
    }
    if dir.is_file() {
        if dir
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| exts.contains(&e))
        {
            out.push(dir.to_path_buf());
        }
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files(&path, exts, out);
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| exts.contains(&e))
        {
            out.push(path);
        }
    }
}

fn strip_inline_comment(line: &str) -> &str {
    let trimmed = line.trim_start();
    if trimmed.starts_with("//") {
        return "";
    }
    line.split("//").next().unwrap_or(line)
}

fn workspace_members(root: &Path) -> Vec<String> {
    let cargo = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    let mut in_members = false;
    let mut members = Vec::new();
    for line in cargo.lines() {
        let t = line.trim();
        if t.starts_with("members = [") {
            in_members = true;
            continue;
        }
        if in_members {
            if t.starts_with(']') {
                break;
            }
            if let Some(rest) = t.strip_prefix('"')
                && let Some(end) = rest.find('"')
            {
                members.push(rest[..end].to_string());
            }
        }
    }
    members
}

fn ci_safe_crate_roots(root: &Path) -> BTreeSet<String> {
    let ci = std::fs::read_to_string(root.join(".github/workflows/ci.yml")).unwrap();
    let mut in_roots = false;
    let mut roots = BTreeSet::new();
    for line in ci.lines() {
        let t = line.trim();
        if t.starts_with("SAFE_CRATE_ROOTS=(") {
            in_roots = true;
            continue;
        }
        if in_roots {
            if t.starts_with(')') {
                break;
            }
            if let Some(rest) = t.strip_prefix('"')
                && let Some(end) = rest.find('"')
            {
                roots.insert(rest[..end].to_string());
            }
        }
    }
    roots
}

#[test]
fn no_removed_decorator_or_injection_symbols() {
    let root = repo_root();
    let forbidden = [
        "mako-decorator",
        "mako_decorator",
        "DecoratorCommand",
        "DecoratorReply",
        "release-dll",
        "MakoDecoratorHostWindow",
    ];
    let mut files = Vec::new();
    collect_files(&root.join("Cargo.toml"), &["toml"], &mut files);
    collect_files(&root.join(".github/workflows"), &["yml", "yaml"], &mut files);
    for dir in ["crates", "shell", "tools"] {
        collect_files(&root.join(dir), &["rs", "toml"], &mut files);
    }
    files.sort();

    let mut hits = Vec::new();
    for file in files {
        let rel = rel_posix(&root, &file);
        if rel == "shell/shell-core/tests/architecture_gates.rs" {
            continue;
        }
        let text = std::fs::read_to_string(&file).unwrap();
        for (idx, line) in text.lines().enumerate() {
            for sym in forbidden {
                if line.contains(sym) {
                    hits.push(format!("{rel}:{}: contains forbidden symbol `{sym}`", idx + 1));
                }
            }
        }
    }
    assert!(
        hits.is_empty(),
        "removed decorator/injection symbols found:\n{}",
        hits.join("\n")
    );
}

#[test]
fn no_raw_messageboxw_dialogs() {
    let root = repo_root();
    let mut files = Vec::new();
    for dir in ["crates", "shell", "tools"] {
        collect_files(&root.join(dir), &["rs"], &mut files);
    }
    files.sort();

    let mut hits = Vec::new();
    for file in files {
        let rel = rel_posix(&root, &file);
        if rel == "shell/shell-core/tests/architecture_gates.rs" {
            continue;
        }
        let text = std::fs::read_to_string(&file).unwrap();
        for (idx, line) in text.lines().enumerate() {
            if strip_inline_comment(line).contains("MessageBoxW(") {
                hits.push(format!("{rel}:{}: uses raw MessageBoxW(", idx + 1));
            }
        }
    }
    assert!(
        hits.is_empty(),
        "use Mako's themed Glass dialogs instead of raw MessageBoxW:\n{}",
        hits.join("\n")
    );
}

#[test]
fn global_get_key_state_is_centralized() {
    let root = repo_root();
    let mut files = Vec::new();
    for dir in ["crates", "shell", "tools"] {
        collect_files(&root.join(dir), &["rs"], &mut files);
    }
    files.sort();

    let mut hits = Vec::new();
    for file in files {
        let rel = rel_posix(&root, &file);
        if rel == "shell/shell-core/tests/architecture_gates.rs"
            || GET_KEY_STATE_ALLOWLIST.contains(&rel.as_str())
        {
            continue;
        }
        let text = std::fs::read_to_string(&file).unwrap();
        for (idx, line) in text.lines().enumerate() {
            if strip_inline_comment(line).contains("GetKeyState(") {
                hits.push(format!("{rel}:{}: calls GetKeyState( directly", idx + 1));
            }
        }
    }
    assert!(
        hits.is_empty(),
        "use the centralized modifier helper instead of calling GetKeyState directly:\n{}",
        hits.join("\n")
    );
}

#[test]
fn every_workspace_crate_is_classified_in_ci_unsafe_boundary() {
    let root = repo_root();
    let members = workspace_members(&root);
    assert!(!members.is_empty(), "failed to parse workspace members");
    let safe_roots = ci_safe_crate_roots(&root);
    assert!(!safe_roots.is_empty(), "failed to parse CI SAFE_CRATE_ROOTS");

    let mut expected_safe_roots = BTreeSet::new();
    for member in &members {
        if FFI_CRATES.contains(&member.as_str()) {
            continue;
        }
        let lib_rs = format!("{member}/src/lib.rs");
        let main_rs = format!("{member}/src/main.rs");
        let crate_root = if root.join(&lib_rs).exists() {
            lib_rs
        } else {
            assert!(
                root.join(&main_rs).exists(),
                "workspace member `{member}` has neither src/lib.rs nor src/main.rs"
            );
            main_rs
        };
        let src = std::fs::read_to_string(root.join(&crate_root)).unwrap();
        assert!(
            src.lines()
                .any(|l| l.trim() == "#![forbid(unsafe_code)]"),
            "safe crate `{crate_root}` is missing #![forbid(unsafe_code)]"
        );
        expected_safe_roots.insert(crate_root);
    }

    assert_eq!(
        safe_roots, expected_safe_roots,
        "CI SAFE_CRATE_ROOTS in .github/workflows/ci.yml is out of sync with Cargo.toml"
    );
}

#[test]
fn every_binary_crate_is_built_in_ci() {
    let root = repo_root();
    let members = workspace_members(&root);
    let ci = std::fs::read_to_string(root.join(".github/workflows/ci.yml")).unwrap();
    let build_line = ci
        .lines()
        .find(|line| line.trim().starts_with("run: cargo build -p "))
        .expect("missing `Build Windows binaries` cargo build line in ci.yml");

    let mut missing = Vec::new();
    for member in &members {
        let pkg = member.rsplit('/').next().unwrap();
        let is_bin_pkg = pkg.ends_with("-bin") || member == "tools/shell-recovery";
        if is_bin_pkg && !build_line.split_whitespace().any(|tok| tok == pkg) {
            missing.push(pkg.to_string());
        }
    }
    assert!(
        missing.is_empty(),
        "binary crates missing from CI `Build Windows binaries`: {}",
        missing.join(", ")
    );
}
