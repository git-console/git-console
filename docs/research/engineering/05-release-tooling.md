# Release and distribution tooling

Date: 2026-09-20. For NEX-6.

> Verified and corrected on 2026-09-24 in `09-release-ci-and-repo-hygiene.md`. Where they differ, 09 wins.

## 1. dist (formerly cargo-dist)

- Renamed to `dist` in October 2024; repo is still `axodotdev/cargo-dist`. https://blog.axo.dev/2024/10/new-name
- Upstream went quiet in early 2025. Astral forked it for uv and ruff. Upstream v0.29.0 (2025-08-01) merged Astral's features; Astral archived the fork on 2025-12-19 ("the upstream project is active again"). Recent releases by Misty De Méo. Whether axo the company still funds it: UNVERIFIED.
  https://github.com/astral-sh/cargo-dist , https://github.com/axodotdev/cargo-dist/releases
- Latest: v0.33.0 (2026-09-11). v0.32.0 2026-05, v0.31.0 2026-02. Actively maintained.
- `dist generate` writes `release.yml`, validated in CI as a managed file. Default runners `ubuntu-22.04`, `macos-15-intel`, `macos-14`, `windows-2022`. Linux cross via cargo-zigbuild.
  https://axodotdev.github.io/cargo-dist/book/ci/customizing.html
- Installers: shell, powershell, npm, homebrew, msi. musl targets supported. `checksum = "sha256"` by default. `github-attestations` (experimental) runs `actions/attest-build-provenance`.
  https://axodotdev.github.io/cargo-dist/book/reference/config.html
- Known gaps: aarch64 musl cross issues (#1581), no crates.io publish job (#405), no winget (#87).

## 2. Alternatives and what TUIs use

- release-plz: release PRs from conventional commits, changelog, `cargo publish`, crates.io Trusted Publishing. Does not build binaries. https://release-plz.dev/docs
- taiki-e/upload-rust-binary-action plus install-action: builds and uploads with sha256. https://github.com/taiki-e/upload-rust-binary-action
- goreleaser Rust builder is alpha. cross-rs is Docker based.
- Workflows: atuin uses dist 0.31 with attestations, shell and powershell installers, musl and gnu targets. television, yazi, zellij, gitui, bottom, helix all hand-roll a matrix (cross or native runners), some with attestations, some without checksums. rootle uses a `rust:alpine` container, `.sha256` sidecars verified with `sha256sum -c`, attestations, a tap with formula and cask.
  https://github.com/atuinsh/atuin/blob/main/.github/workflows/release.yml , https://github.com/rootledev/rootle/blob/main/.github/workflows/release.yml
- Nobody in this set uses release-plz. Only atuin uses dist.

## 3. Homebrew

- homebrew-core needs 30 forks, 30 watchers or 75 stars (tripled for self-submission) and a repo at least 30 days old. Otherwise a third-party tap. https://docs.brew.sh/Package-Acceptance-Policy
- Tap repo must be named `homebrew-<name>`. dist publishes to it with `HOMEBREW_TAP_TOKEN`.
  https://axodotdev.github.io/cargo-dist/book/installers/homebrew.html

## 4. cargo-binstall

- Probes `{repo}/releases/download/v{version}/` for names like `{name}-{target}{archive-suffix}`; default `pkg-fmt` is `tgz`. "If your package already uses any of these URLs, you shouldn't need to set anything."
  https://github.com/cargo-bins/cargo-binstall/blob/main/SUPPORT.md
- dist's Unix default is `.tar.xz`; set `unix-archive = ".tar.gz"` (atuin does) or add `pkg-fmt = "txz"`.

## 5. Supply chain

- `actions/attest-build-provenance@v4`: Sigstore, SLSA Build L2, verify with `gh attestation verify`. Free for public repos; private repos need Enterprise. Enable at open-sourcing.
  https://docs.github.com/en/actions/concepts/security/artifact-attestations
- crates.io Trusted Publishing (OIDC) needs one manual first publish. https://blog.rust-lang.org/2025/07/11/crates-io-development-update-2025-07/

## 6. Self-update

- `self_update` 1.x: GitHub backend, `checksums` and `signatures` features. https://github.com/jaemk/self_update
- `axoupdater` 0.10.2: reads dist install receipts and re-runs the installer. Checksum verification on that path: UNVERIFIED.
- rootle: every networked install is checksum-verified against a mandatory `.sha256` sidecar. atuin builds dist with `install-updater = false` and its own `self-update`.

## 7. Actions budget, Sponsors

- Free plan private repos: 2,000 minutes/month; Linux 1x, Windows 2x, macOS 10x. arm64 standard runners are free in public repos only.
  https://docs.github.com/en/billing/concepts/product-billing/github-actions
- Sponsors: 2FA, Stripe Connect or fiscal host, tax form. No fee on personal sponsorships.

## 8. Branch protection and rulesets

- Both are public-only on the Free plan. Private needs Pro or Team.
  https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/managing-rulesets
- Rulesets: linear history, required checks, block force pushes, bypass list. Without a bypass entry the admin cannot push directly.

## Conclusions

Choose dist 0.33, following atuin: one generated `release.yml`, sha256 sidecars, shell and powershell installers, Homebrew tap job, musl targets, attestations flag when public.

Configure now, while private:
- `dist init` with targets `aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl`, `x86_64-pc-windows-msvc`; `unix-archive = ".tar.gz"`; `pr-run-mode = "plan"` so PRs never spend macOS minutes; release on tags only.
- CI on PRs: Linux only. macOS and Windows only on tags.
- Budget per tag: about 150–200 Linux-equivalent minutes (two macOS jobs at 10x), so about 10 releases per month inside the free tier. UNVERIFIED build times.
- Branch protection is not available on Free private. Accept none until public, or rely on the CI check plus discipline.

Defer until the name is chosen: crates.io reservation, `homebrew-<name>` tap and token, winget (needs public assets and one manual manifest), attestations, rulesets, Sponsors, Nix flake, self-update.
