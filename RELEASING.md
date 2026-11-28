# Releasing

Releases are tag-driven, the same way as `epdsi`. Pushing a `vX.Y.Z` tag runs
`.github/workflows/release.yml`, which runs the whole `ci.yml` matrix against the tagged commit,
then (only if that passes) checks that the tag matches the `Cargo.toml` version, publishes to
crates.io with Trusted Publishing (OIDC, no token secret) and creates a GitHub Release from the
matching `CHANGELOG.md` section. If the repository secret `MASTODON_ACCESS_TOKEN` is set, it
also posts an announcement; without it that step is skipped.

## One-time setup on crates.io

Trusted Publishing needs the crate to be configured once: crates.io, crate settings, Trusted
Publishing, add GitHub repository `melastmohican/st25r3916-rs`, workflow `release.yml`. For the
very first release, a crate that does not exist yet can be registered with a pending trusted
publisher, or published once by hand with `cargo publish` and a personal token.

## Steps

1. Set `version` in `Cargo.toml`.
2. In `CHANGELOG.md`, leave `## [Unreleased]` empty and add `## [X.Y.Z] - YYYY-MM-DD` with
   what was under it. Add the compare links at the bottom:
   `[Unreleased]: https://github.com/melastmohican/st25r3916-rs/compare/vX.Y.Z...HEAD` and
   `[X.Y.Z]: https://github.com/melastmohican/st25r3916-rs/compare/v<prev>...vX.Y.Z`
   (for the first release: `.../releases/tag/v0.1.0`).
3. Check locally, all of it, not just `cargo test`:
   - MSRV with a fresh lockfile: `rm Cargo.lock && rustup run 1.88.0 cargo check --all-features`
     (CI deletes the lockfile, so a dependency raising its own MSRV only shows up this way).
     Restore the lockfile afterwards (`git checkout Cargo.lock`).
   - `cargo check --target thumbv6m-none-eabi`, `thumbv8m.main-none-eabihf`,
     `riscv32imac-unknown-none-elf`.
   - `cargo fmt --all -- --check`, `cargo clippy --all-targets --all-features -- -D warnings`,
     `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features`, `cargo test --all --locked`.
   - `cargo publish --dry-run`.
4. Commit (`chore(release): prepare vX.Y.Z`) and push to `main`.
5. Wait for `ci.yml` to go green on that push (`gh run watch <id> --exit-status`).
6. Tag and push: `git tag vX.Y.Z && git push origin vX.Y.Z`.
7. Watch `release.yml`; confirm the publish step ran and `gh release view vX.Y.Z` shows the
   release.

If a step fails after the tag is pushed and nothing was published yet, fix on `main`, repeat
steps 4-5 and move the tag (`git tag -f vX.Y.Z <commit> && git push origin vX.Y.Z --force`).
