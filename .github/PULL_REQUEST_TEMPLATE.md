## Summary

<!-- Briefly describe what this PR changes and why. -->

## Related Issue

<!-- Link related issue(s), e.g. Closes #123 -->

## Type of Change

- [ ] Bug fix
- [ ] New feature
- [ ] Refactor / architecture improvement
- [ ] Performance optimization
- [ ] Documentation / CI / tooling

## Verification

<!-- Describe how you tested these changes (commands run, Windows version, DPI/multi-monitor tests, screenshots/recordings for visual changes). -->

## Checklist

- [ ] `cargo clippy --workspace --all-targets -- -D warnings` passes locally
- [ ] `cargo test --workspace` passes locally
- [ ] Changed Rust files are formatted (`rustfmt --edition 2024 --check <files>` / `cargo fmt`)
- [ ] Safe crate boundary preserved (`#![forbid(unsafe_code)]` intact; any new Win32 FFI lives in `platform-windows` or `shell-recovery` with `// SAFETY:` comments)
- [ ] Manual UI/Win32 verification performed if behavior or rendering changed (see `docs/manual-tests.md`)
- [ ] Documentation updated where applicable (`README.md`, `docs/`, `CHANGELOG.md`)
