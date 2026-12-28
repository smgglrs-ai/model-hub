# model-hub

The org's model-fetch crate: `ModelUri` addressing, the
`ModelTransport` trait (HuggingFace/OCI/Ollama backends), streaming
`pull_to_file`, and the content-addressed `ModelCache` with digest
pinning. Extracted byte-faithfully from noren's `navra-model-hub`
(org issue
[#6](https://github.com/smgglrs-ai/org/issues/6), the 2026-12-28
amended home ruling: its own repo, the `navra-` prefix shed; the
initial commit cites the source revs — noren main + the seam line).

Rules a future session must follow:

- **This crate is the org's fetch layer.** tempura's store layout
  (`~/.cache/tempura/models`) stays tempura's — pinned byte-for-byte
  by the golden suite in tempura's `model/src/hub.rs` (the adapter
  drives per-file pulls straight into that layout, NOT through this
  crate's cache). This crate's own surface is the content-addressed
  cache + the transports.
- **Two `navra` names are LOAD-BEARING and stay**: the cache root
  (`$XDG_DATA_HOME/navra/models/`) — existing caches must stay valid —
  and the OCI model-card media type
  (`application/vnd.navra.model-card.v1+json`) — a wire string;
  renaming it orphans stored side artifacts. Changing either is a
  deliberate, migration-requiring follow-up, never a drive-by.
- **Consumers pin a TAG, never a branch**: tempura's git dep @
  `v0.1.0` (the org #6 flip), noren's navra-server + navra-model-server
  @ `v0.1.0`. Bump the tag for every consumer-visible change; the
  consumers' `Cargo.lock` files freeze the resolved revs.
- **Transport/wire behavior is Tier-0 class** (org verification
  policy): the test battery (wiremock-pinned, network-free) runs per
  round — an unrun harness is a vacuous pass. Deferred formal proofs
  go to the tracked debt backlog with named triggers, never silent
  skips.
- `cargo kani`/cbmc NEVER runs on the laptop (org-wide ban); Kani
  debt burns down on fishtank under a memory cap.
- Commits are signed (`git commit -s`); push per step.
