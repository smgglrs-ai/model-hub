# model-hub status

The session narrative register (org practice 13/14: any session resumes
from AGENTS.md + this file alone). Reconstructed 2026-12-29 from the
commit record — the repo landed its first two rounds before this
register existed (the org#10 class-1 docs-drift finding).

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
