# model-hub status

The session narrative register (org practice 13/14: any session resumes
from AGENTS.md + this file alone). Reconstructed 2026-12-29 from the
commit record — the repo landed its first two rounds before this
register existed (the org#10 class-1 docs-drift finding).

## 2027-01-01 — org #10 fail-open audit: the actionlint trigger's .yaml seal (`9d8ccc0`)

The wave-wide fail-open audit of the landed commit hooks (follow-up to
noren's vacuous-green finding, org
[#10](https://github.com/smgglrs-ai/org/issues/10)). One finding here:
the actionlint arm's staging trigger grepped `.yml` only, so a workflow
file named `.yaml` (an extension GitHub Actions accepts natively)
silently skipped the arm — and with no actionlint step in ci.yml, that
arm is this repo's ONLY workflow lint. Demonstrated in a scratch clone:
a broken-CRON `probe.yaml` passed the landed hook rc=0. `9d8ccc0` widens
the trigger to `.ya?ml` (the shape all nine sibling hooks already use):
the same staging now fails with actionlint's finding, a valid `.yaml`
passes, and the `.yml` path is byte-identical (gate-neutral on today's
all-`.yml` tree). Everything else audited clean — fmt/clippy arms
direct-propagate (`|| fail`, no wrapper), missing-tool messages
verified live by PATH-shadowing (on org's hook, the audit's spot-check).

## 2027-01-01 — org #10 / practice 22: the commit-gate wiring round (.githooks/pre-commit + the debt pass, clean)

The owner's 2027-01-01 tool-gating ruling executed for this repo (org
practice 22, landed at org@e8b7581 on smgglrs-ai/org main; board
record: the org
[#10](https://github.com/smgglrs-ai/org/issues/10) round comment).
Every commit now passes the repo's lint set through a tracked
`.githooks/pre-commit` — `git config core.hooksPath .githooks` is
one-time clone setup; `--no-verify` is forbidden for agent commits.

- **The gate set mirrors ci.yml exactly, never invented, never
  weakened**: `cargo fmt --check` (always) and `cargo clippy
  --all-targets -- -D warnings` (when staged files touch
  `.rs`/`Cargo.toml`/`Cargo.lock`) — ci.yml's own two lint steps —
  plus the ruling's actionlint arm (when `.github/workflows/*.yml`
  are staged). cargo resolves through the rustup proxy so
  rust-toolchain.toml's 1.101.0 pin — the same pin ci.yml's dtolnay
  step carries — governs; plain PATH cargo on this machine is Fedora
  1.100.0 and ignores toolchain files. ci.yml's `test` step (the
  wiremock Tier-0 battery) stays ROUND-level per the Tier-0 rule
  above — the commit gate is the lint class. Missing tools block
  fail-closed with install one-liners (rustup; actionlint 1.7.7).
- **Debt pass on the tree at `55c8bea` under the pinned 1.101.0:
  clean bill.** fmt 0 sites; clippy `-D warnings` clean on all
  targets; actionlint clean on ci.yml + deny.yml; battery 56/56
  green; CI green at tip (runs 52743589339 + 52743590758). Zero
  gate-set drift — no fix commits, matching the round's expectation.
- **Negative controls (fail-closed evidence; throwaways torn down
  via `git rm --cached` + `rm`, tree clean after each):** (a)
  unformatted throwaway `.rs` staged -> commit blocked with fmt's
  diff; (b) fmt-clean throwaway `.rs` with an unused variable ->
  commit blocked with the clippy `-D warnings` diagnostic — the arm
  demonstrably compiles + lints the staged target, not a cached
  green; (c) this round's own commits landed through the hook
  (fmt gate + staged-file scoping: the docs-only commits correctly
  exercise fmt-only).
- **One drift finding, fixed in its own per-class commit
  (`d7db4af`)**: `55c8bea` (deny pin @v5 -> @v6) had landed without
  its register entry — the retroactive entry directly below closes
  the gap.

Commits: `8ce7f5a` (hook + AGENTS.md setup rule), `d7db4af` (drift
fix), this entry.

## 2026-12-30 — the deny-workflow pin bump @v5 -> @v6 (the container toolchain floor; retroactive entry)

`55c8bea` landed this round without a register entry — found by the
2027-01-01 commit-gate round's debt pass and reconstructed here from
the commit record (this register's own founding method). v6 of the
org's reusable cargo-deny workflow forwards the toolchain floor
(1.101.0) to the action's rust-version input: every EmbarkStudios
action release builds its container FROM rust:1.85.0-alpine3.20, so an
unpinned caller's cargo metadata resolved under rustc 1.85.0 — below
this repo's rust-version = 1.98 MSRV, the blocker class tempura's
in-tree gate recorded (org #10, issuecomment-8219684112). This repo's
rust-toolchain.toml already pins 1.101.0 and takes precedence in the
container, so the observable gate behavior was unchanged; the bump
adopts the current shared revision deliberately and exercises v6 on
the MSRV-defining graph. Green CI on the push: run 52743589339 (ci) +
52743590758 (deny).

## 2026-12-30 — org #9: the toolchain-alignment round (the 2026-12-30 rulings — the floor pinned at 1.101.0, zero version churn)

The org-wide toolchain ruling, executed for this repo (board record:
[org #9 comment](https://github.com/smgglrs-ai/org/issues/9#issuecomment-8213770778)).
Two rulings, two registers kept straight:

- **The floor (ruling 1, "align on most recent stable across the
  org"): rustc 1.101.0 (4fe83d837, 2026-12-22) is now pinned both
  locally and in CI.** `rust-toolchain.toml` (new, `c05c994`): channel
  1.101.0 + clippy/rustfmt — the rustup shim resolves it from the repo
  root (plain PATH cargo is Fedora 1.100.0 and ignores toolchain files;
  the battery runs via `~/.cargo/bin/cargo`). ci.yml's
  dtolnay/rust-toolchain@stable step gains `toolchain: 1.101.0`
  (`d122337`) — zero CI behavior change, hardening only: @stable has
  resolved 1.101.0 on runners since 2026-12-22. The deny gate delegates
  to the org's reusable cargo-deny.yml@v5 — no in-tree toolchain step to
  pin.
- **The MSRV stays 1.98: `rust-version` in Cargo.toml is the
  consumer-facing MSRV and is deliberately untouched** — the ruling
  pins the build/test toolchain, NOT the MSRV; consumers on ≥ 1.98 keep
  building against the tag.
- **Zero version churn (ruling 2, "adopt v0.1.3 across the org"): no
  re-tag, no version/dependency changes.** Verified `v0.1.3^{commit}`
  == a1a5d26 == the round's base, so the consumers' pin target carries
  the full v0.1.3 surface; this round's two commits are
  toolchain-pin-only with no consumer-visible change (and
  rust-toolchain.toml is inert in a git-dependency checkout anyway —
  rustup reads it only for invocations inside this dir).

Battery under 1.101.0: fmt clean; clippy --all-targets -D warnings
clean; tests 56/0 green (the wiremock Tier-0 battery — 56, not the
round mandate's expected 49: that was the v0.1.2-era count, superseded
by v0.1.3's +7). Green CI on the push: run 52703763760 (ci — the log
confirms the runner installed 1.101.0 from the pin) + 52703764639
(deny).

## 2026-12-29 — the NemoChonk-Flash staging round: resumable pulls, the published-manifest verify, and the `hubpull` CLI (v0.1.3)

The crate's first big-real-model exercise (the Mistral Flash 422B
staging for
[tempura #53](https://github.com/smgglrs-ai/tempura/issues/53)) — and
the exercise rewrote the pull story for hours-class downloads, because
the cache path cannot take them:

- `ModelHub::pull` streams through a `tempfile::NamedTempFile` (tmpfs
  by default) and then COPIES into the content-addressed cache — for a
  20 GB shard that is one tmpfs write plus one disk copy of the same
  20 GB. Recorded as the standing friction: big-model pulls need a
  direct-to-destination path, which the crate lacked.
- The HF transport's `pull_to_file` removed partials on failure and
  had no Range support — one transient error in a 40-minute shard
  download restarted it from zero.
- Digest pinning (`@sha256:` on `ModelUri`) verified only inside the
  cache path; nothing verified a direct-pulled file against the
  registry.

The round lands, all additive (v0.1.2's `pull_to_file` contract —
pinned by tempura's golden suite — is untouched):

- `HuggingFaceTransport::pull_to_file_resumable` — resumes from a
  partial via `Range: bytes=N-`, appends on 206 (offset-checked
  against `Content-Range`), truncates+restarts on a range-ignoring
  200, treats a short body as an error while KEEPING the partial.
- `HuggingFaceTransport::list_files` + `RepoFile` — the registry's
  published manifest (sizes + LFS SHA-256) via the tree API,
  paginated. The verify ground truth is the registry's own manifest,
  never a locally computed reference.
- `hubpull` (src/bin) — `manifest` / `pull` / `verify`. Pull is
  idempotent (verified files skip), resumes partials (a
  smaller-than-manifest file is an interrupted download's partial —
  resumed, never discarded; only a failing complete file or an
  oversized file is removed), enforces a `--min-free-gb` disk floor
  (default 50), retries with backoff, and fail-closes every file on
  size then SHA-256. Non-LFS files get an honest "no published digest"
  warning (size-checked only).
- `fs4` dep (free-space checks) — the only dependency addition.

Battery: 56/56 (7 new wiremock tests: resume-append,
range-ignored-restart, from-scratch, keep-partial-on-short-body,
wrong-offset-refusal, tree parsing, pagination), fmt clean, clippy
`-D warnings` clean. Real-wire proof (not wiremock): a seeded 10 MB
partial of the Flash repo's `tekken.json` resumed to complete and
matched the published LFS digest `27aeaa4a…`.

The staging itself (what the CLI was built for): the Flash official
checkpoint + MXFP4_MOE GGUF onto fishtank `/data/models/nemochonk-flash/`
— recorded on tempura #53.

## 2026-12-29 — org #9 wave 3: the dependency versions sweep (clean bill + the deny gate)

The Epic B-deferred sweep round (org
[#9](https://github.com/smgglrs-ai/org/issues/9), round 2/7's freshness
skip discharged; baseline v0.1.2 `cfd9102`). Census first (cargo-deny
0.21.0, org shared default policy @ v5, --all-features,
freshly-resolved tree): **clean on all four sections** — advisories ok
(zero RUSTSEC, zero yanked pins), bans ok (zero wildcards — every dep
spec already carried a version), licenses ok (exactly covered by the
shared allowlist), sources ok (crates.io only; the known syn/windows
duplicates are warn-class, locked in by the reqwest/tokio stacks per
the shared default's own note). **Zero upgrade commits exist to make**
— the fix-not-ignore rule has nothing to fix and nothing to ignore.

The round's deliverable is therefore the gate itself:
`.github/workflows/deny.yml` adopts the org's reusable workflow
(`smgglrs-ai/.github/.github/workflows/cargo-deny.yml@v5`) with the
SHARED DEFAULT policy unmodified — no in-tree deny.toml, because a
tracked-exception file with zero exceptions is dead config. This
closes the org #10 class-1 round's recorded standing item ("the
cargo-deny gate is not yet adopted here"). First green run: the push's
own CI (run number in the org #9 round comment).

Battery (fresh this round): 49/0 tests green, fmt clean, clippy
`-D warnings` clean on all targets.

## 2026-12-29 — the org #10 class-1 quality round (clean bill + docs)

The code-quality debt round (org [#10](https://github.com/smgglrs-ai/org/issues/10),
class 1: fmt/clippy/style, dead code, unused deps, docs drift). Verdict:
**clean bill on the code classes** — fmt 0 sites (gated in CI); clippy
`-D warnings` clean on all targets (gated; no features axis exists to
split); zero `#[allow]`/`#[expect]` sites in the tree (nothing to
audit); no dead code (the gate would fail it); every dependency is
used in production code (tempfile's regular-dep slot is load-bearing:
`lib.rs` writes the cache atomically via `NamedTempFile`); battery
49/0 green (fresh run this round).

The one real finding was **docs drift**: the repo had no docs/ at all —
the AGENTS.md's "tracked debt backlog" reference dangled, and the two
landed rounds below had no status entries. This round creates the
register (this file) and `docs/verification-debt.md`. Recorded for
Epic B (org #9, the versions sweep): the cargo-deny gate is not yet
adopted here (ci.yml has no deny arm) — the sweep's vehicle per org #5.

Battery: fmt clean; clippy clean; 49/0 tests green. No code commits —
a clean bill produces no fix commits.

## 2026-12-29 — OCI registry-2 template fix (konro #1 Phase 2, S1)

`bc2d881` (v0.1.1): the manifest URL template substituted the full OCI
name where the registry host belongs — every registry-2 pull and
metadata call 404'd. Every registry-2 URL now builds from the same
`split_name()` helper; `VendorMeta.source` is filled on the referrer
card path (unreachable while the template was broken). 6 new
wiremock-pinned tests (49/0 total). Consumers re-pin at `v0.1.1` in
the konro shrink's S2 window. Full hunt narrative in the commit body.

## 2026-12-28 — v0.1.0 extraction (org #6, the amended home ruling)

`67f3be6`: byte-faithful extraction from noren's `navra-model-hub`
(noren main @ 399272f7 + the b3571ff4 seam, folded). The only deltas:
additive `impl Default for HuggingFaceTransport` (clippy's suggested
fix, surfaced by the root re-export) + the crate-name doc header +
the standalone manifest. Two `navra` names deliberately kept (cache
root, OCI media type) — recorded in AGENTS.md as load-bearing.
Battery at extraction: fmt clean, clippy clean, 43/0 tests.
