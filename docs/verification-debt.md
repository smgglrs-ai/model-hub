# model-hub verification debt

Deferred proofs under the org's risk-tiered policy (2026-12-23).
Transport/wire behavior is Tier-0 class: the empirical battery (the
49 wiremock-pinned, network-free tests) is the mandatory standing gate
per round — an unrun harness is a vacuous pass.

## Open entries

(none — created 2026-12-29, org #10 class-1 round)

The extraction (v0.1.0, 2026-12-28) inherited no tracked debt entries
from noren: the module carried no Kani/Verus harnesses there, and no
deferral was ever recorded for it. What holds today is the empirical
battery: the wiremock-pinned transport/cache/card tests plus
`cargo test` in CI on every push.

The register exists so future deferrals have a home: any proof the
crate skips lands here with a WHAT/WHY/HOLDING GATE/TRIGGER/ADDED
entry (the org format), never as a silent skip. Candidate Tier-0
targets, should a fishtank proof round take them up (recorded as
candidates, NOT as debt — nothing is deferred that was ever owed):
the ModelUri parser's boundary arithmetic and the cache's
content-addressed key derivation.
