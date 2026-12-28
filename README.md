# model-hub

Pull and cache AI models from OCI, HuggingFace, and Ollama registries.

> Extracted from noren (`navra-model-hub`) per org
> [#6](https://github.com/smgglrs-ai/org/issues/6)'s amended home
> ruling (2026-12-28): the org model-fetch crate gets its own repo,
> the `navra-` prefix shed per the graduation convention. The code is
> byte-faithful to the extraction revs (cited in the initial commit);
> two `navra` names are deliberately KEPT for compatibility — the
> cache root below and the OCI model-card media type.

## Overview

`ModelHub` downloads models addressed by `ModelUri` and caches them
locally in `$XDG_DATA_HOME/navra/models/`. Each cached model gets
an associated `ModelCard` with vendor metadata, operator-defined
agentic capabilities, and runtime statistics.

(The cache root keeps its historical `navra` path segment so caches
written by noren's `navra-server` stay valid; changing it is a
deliberate, migration-requiring follow-up — not part of the
graduation.)

## Supported registries

| URI scheme | Example |
|---|---|
| `ollama://` | `ollama://granite-code:3b` |
| `hf://` | `hf://ibm-granite/granite-3.3-8b-instruct-GGUF` |
| `oci://` | `oci://quay.io/myorg/mymodel:latest` |
| `file://` | `file:///path/to/model.gguf` |

## Key types

- `ModelHub` -- pull, cache, list, remove models
- `ModelUri` / `Registry` -- parsed model address
- `ModelCard` -- `VendorMeta` + `AgenticMeta` + `RuntimeMeta`
- `ModelCache` -- content-addressed local storage
- `ModelTransport` / `PullProgress` -- registry transport trait
- `HuggingFaceTransport` -- the HF backend (re-exported at the root;
  the seam tempura's store-layout adapter drives)

## Model Cards

Each cached model has a `ModelCard` with three layers:

1. **VendorMeta** — auto-populated from registry metadata (architecture,
   parameter count, license, quantization)
2. **AgenticMeta** — operator-defined capabilities, configured in
   `[models.<name>.agentic]` (strengths, weaknesses, cost/speed tier)
3. **RuntimeMeta** — auto-populated at inference time (latency p50/p95,
   tokens/sec, memory usage)

This three-layer schema enables runtime model selection based on
task requirements, cost, and measured performance.

## Dependency layer

```
model-hub  (no org deps -- leaf crate)
```

## Reference

See noren's [DESIGN.md](https://github.com/smgglrs-ai/noren/blob/main/DESIGN.md)
for the full model management architecture and
[MODELS.md](https://github.com/smgglrs-ai/noren/blob/main/MODELS.md)
for model card details (both documents stayed with noren — the
broader model-management design is a noren-surface; this crate is the
fetch/transport/cache layer).
