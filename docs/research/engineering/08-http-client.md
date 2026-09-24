# Our own GitHub HTTP client

Date: 2026-09-24. For NEX-11. Follows `04-github-sync.md`. "Measured" means
run on the founder's Mac (M3 Pro) on this date.

## 1. reqwest 0.13

- 0.13.5 is current. Defaults: `charset`, `default-tls` (rustls), `http2`, `system-proxy`. `gzip`, `json` and others are opt-in. https://docs.rs/crate/reqwest/latest/features
- `rustls` feature = aws-lc-rs plus `rustls-platform-verifier`; `rustls-no-provider` lets us pick the crypto provider. https://raw.githubusercontent.com/seanmonstar/reqwest/master/Cargo.toml
- `Client` holds a pool and an internal `Arc`. Build once, clone. No timeouts by default. Idle pool timeout 90 s. https://docs.rs/reqwest/0.13.5/reqwest/struct.ClientBuilder.html
- api.github.com negotiates HTTP/2 (measured with curl and reqwest).
- GitHub compresses with gzip; asked for brotli it sent the body uncompressed (measured). A 100-PR search is 761 KB raw, 105 KB gzipped (measured). Enable `gzip` only.
- Platform verifier: OS verifier on macOS and Windows; system CA bundle on Linux. A container with no CA bundle fails. https://docs.rs/rustls-platform-verifier/latest/rustls_platform_verifier/
- aws-lc-rs needs a C compiler; Windows also NASM unless `prebuilt-nasm`. It has a history of cargo-zigbuild and musl cross-build failures, and dist uses zigbuild. https://github.com/aws/aws-lc-rs/issues/931 , https://github.com/aws/aws-lc-rs/issues/1024

Measured, clean release build, thin LTO, stripped:

| Stack | Build | Binary |
|---|---|---|
| reqwest + aws-lc-rs | 25 s | 5.34 MB |
| reqwest + ring | 15 s | 3.90 MB |
| ureq 3 (blocking, no h2) | 11 s | 2.30 MB |

- Codex CLI: reqwest 0.12 + rustls/aws-lc-rs. atuin: reqwest 0.13 + native-tls + `secrecy`. rootle: blocking reqwest 0.13 + rustls, 15 s total and 5 s connect timeouts.

## 2. Typed GraphQL

- graphql_client 0.16 (maintained again since late 2025); cynic 3.14 (active, moved to Codeberg; large schemas need a separate crate and `rkyv`). https://cynic-rs.dev/large-apis
- GitHub's schema: 1.55 MB, 1,812 types (measured).
- We need one to three queries. Hand-written `const` query strings with serde structs, plus a test that validates each query against a vendored schema file, give most of the safety without codegen or compile cost.

## 3. Serde

Measured on the 761 KB, 100-item search response with `from_slice`: owned structs with only needed fields 0.33 ms; borrowed `Cow` 0.49 ms; `serde_json::Value` 1.37 ms. `from_reader` is usually slower. simd-json and sonic-rs are not worth a dependency at under 1 ms on a worker thread.

No max-body setting found on `ClientBuilder` (UNVERIFIED). Stream chunks into a `Vec` and abort past a cap; reject early on `Content-Length`. rootle does the same.

## 4. GitHub API practices

- `User-Agent` required; `Accept: application/vnd.github+json`; `Authorization: Bearer`. https://docs.github.com/en/rest/using-the-rest-api/getting-started-with-the-rest-api
- API versions: `2026-03-10` is the first with breaking changes (PRs lose `merge_commit_sha` and `assignee`; `/rate_limit` loses `rate`). `2022-11-28` is supported until 2028-03-10. GHES 3.20 supports only `2022-11-28`. A future date silently selects `2026-03-10` (measured); read `x-github-api-version-selected`. https://docs.github.com/en/rest/about-the-rest-api/api-versions
- `X-Github-Next-Global-ID: 1` on GraphQL.
- Follow `Link` URLs; never build page URLs. `per_page` over 100 is cut to 100.
- `mergeable: null` means a background job started; ask again later.
- Primary limit: 403/429 with `x-ratelimit-remaining: 0`. Secondary: 403/429 with a "secondary rate limit" message. GraphQL primary limit errors come back as 200. GraphQL stops a request after 10 s. https://docs.github.com/en/graphql/overview/rate-limits-and-query-limits-for-the-graphql-api
- A GraphQL response can hold `data` and `errors` together, each error with a `path`. Never write partial data over good cached rows.

## 5. Token security

- `secrecy` 0.10: `SecretString` redacts `Debug`, zeroizes on drop, no `Serialize`. https://docs.rs/secrecy/latest/secrecy/
- reqwest strips `Authorization` on redirects to another host, port or scheme; default policy follows 10 hops. https://docs.rs/reqwest/0.13.5/reqwest/redirect/index.html
- GHES GraphQL may be plain http; set `https_only(true)`.
- Advisories: RUSTSEC-2026-0285 (rustls < 0.23.45), RUSTSEC-2026-0258 (h2 < 0.4.16), RUSTSEC-2026-0048 (aws-lc-sys). Today reqwest 0.13.5 resolves to fixed versions (measured). Run `cargo deny` in CI.

## 6. Testing

- wiremock 0.6.5 (used by Codex and atuin), httpmock 0.8, mockito 1.7. No maintained VCR crate; use trimmed real responses as fixtures.
- Deterministic: wiremock matcher on `If-None-Match` returning 304; `Retry-After` and `x-ratelimit-*` headers with `tokio::time::pause`; `.expect(n)` on request counts.

## 7. Provider abstraction

- rootle: synchronous trait with about 20 methods, many defaulted; open error enum (`Auth`, `RateLimited`, `NotFound`, `Network`, `Timeout`, `Provider`, `Other`) with optional `retry_after`. Stdio protocol: NDJSON-RPC 2.0 with `initialize` and capabilities; ignore unknown fields. https://raw.githubusercontent.com/rootledev/rootle/main/crates/provider/src/lib.rs
- For us: a small async `Provider` trait in `core` with only what M1 and M2 need. Host-neutral types from `proto`. Rate limiting and ETags inside the provider. The stdio adapter later is one more implementation.

## Conclusions

See ADR 0008 for the decision. Key points:
1. reqwest 0.13.5 with `rustls-no-provider`, `http2`, `gzip`, `json`, `system-proxy`; rustls with `ring`. Plus `serde`, `serde_json`, `secrecy`. Tests: `wiremock`.
2. New crate `crates/github`. `Provider` trait in `core`.
3. Pipeline: origin allowlist, headers, ETag lookup, token bucket and `next_allowed_at`, timeouts (5 s connect, 15 s read, 30 s total), capped body, typed parse, result classification.
4. Hand-written GraphQL with a schema-validation test.
5. Security: `SecretString` only; never log headers, bodies, query strings or raw reqwest errors; `https_only`; body caps; `cargo deny`.
