# AGENTS.md

`st25r3916` is a platform-agnostic `no_std` driver for the ST25R3916 NFC reader (M5Stack NFC
Universal Unit over I2C). Hardware examples live in `rust-rpico2-discovery` and
`rust-rpico2-embassy-examples`.

## Local skills

Release skills live in `.claude/skills/` and load by their own descriptions. That folder is excluded
locally and is not part of a clone.

- Before bumping `Cargo.toml`'s version, pushing a `vX.Y.Z` tag or running `cargo publish`, use the
  `st25r3916-release` skill. Plain `cargo test` and `cargo clippy` are not enough: CI's MSRV job
  deletes the lockfile and re-resolves, and the driver needs a hardware smoke test.
