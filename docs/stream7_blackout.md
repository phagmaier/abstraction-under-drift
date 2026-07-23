# The stream-7 mining blackout — diagnosis (§5.3)

`docs/full_run_report.md` §4 recorded a hypothesis and flagged that it had not
been tested: on stream 7, FROZEN-C, APPEND-C, and HISTORY-C ran all 20
checkpoints with an empty library and scored identically to FLAT (regret 0, zero
censored tasks, zero recorded failures), while WINDOW-C and REPLAY-C — which
mine a smaller, recent corpus — each found a single arity-3 concept. A larger
corpus producing *fewer* admissible abstractions is backwards on its face.

**The hypothesis is confirmed, and the mechanism is sharper than stated.**
Reproduce it with:

```bash
cargo run --release --example blackout_probe        # stream 7 (default)
cargo run --release --example blackout_probe -- 3   # any stream id
```

## What the probe shows

The probe runs the real stream through the real runner (reproducing the blackout
exactly), then reconstructs HISTORY-C's solved-task provenance — its library is
empty all stream, so every representative is base DSL — and mines the corpus at
increasing depth, at the checkpoint where WINDOW-C first caught on (checkpoint
12).

```
At checkpoint 12 (WINDOW-C's first success): greedy rank of the first
admissible (>= 4 node) concept
  history corpus, tasks 0..300 (176 solved programs):
     iterations 3 (= N x overmine 1, what the runner does): accepted 0
     iterations   6: accepted 0
     iterations   9: accepted 2   (first admissible at greedy rank 7)
     iterations  12: accepted 2   (first admissible at greedy rank 7)
     iterations  18: accepted 5   (first admissible at greedy rank 7)
  window corpus, tasks 200..300 (57 solved programs):
     iterations   3: accepted 1   (admissible at greedy rank 3 — inside the cut)
```

## The mechanism

The greedy MDL miner (`mine.rs`) commits, per iteration, the single candidate
with the highest net compression utility — occurrences × per-use saving. Small,
highly general patterns (an operator or two, expanding to 2–3 base nodes) occur
across many programs and so rank *first*. `min_expanded_operator_nodes = 4`
(`policies::CandidateFilter`, applied *after* mining) rejects exactly those.

With `overmine_factor = 1` the miner commits only `N × 1 = 3` candidates per
checkpoint. The admissible motif (≥ 4 base nodes) sits *below* the trivial
patterns in greedy rank. Whether it makes the top-3 cut depends on how many
trivial patterns outrank it — and that grows with corpus size and diversity:

- **History corpus (176 solved programs):** ranks 1–3 are all sub-threshold
  patterns; the first admissible concept is at **greedy rank 7**. The miner never
  reaches it. Every committed candidate is rejected → empty library, every
  checkpoint, silently.
- **Window corpus (57 solved programs):** the same trivial patterns' occurrence
  advantage shrinks, one admissible 5-node arity-3 concept rises to **greedy rank
  3**, inside the cut → WINDOW-C activates it. This is the exact concept the real
  run showed (`c3_891ac6…`).

So **corpus size is the mechanism**, precisely as §4 suspected. The cruel part:
stream 7 solves 289/500 — the *most* of any stream — so its corpus is the most
diverse, which crowds the greedy top with trivial patterns and pushes admissible
motifs deepest. The stream offering the most material to learn from is the one
most vulnerable to learning nothing. This is the same phenomenon the pilot noted
(`docs/pilot_report.md`: majority-of-three at greedy rank 4 behind three 2-node
concepts) and that `PolicyContext::overmine_factor`'s doc predicted.

## Decision: an empty-all-stream library is now a recorded *condition*

Yes — it must not be left as an ordinary result. A learner that blacks out scores
identically to FLAT on every metric and would be silently averaged into every
paired contrast as an exact zero; at n = 12 one lost replicate is 8% of the
evidence.

`metrics::LibraryParticipation` records, per condition, the checkpoints run, the
non-empty checkpoints, the first non-empty checkpoint, the max active library,
recorded library failures, and solved/attempted task counts.
`LibraryParticipation::is_silent_blackout()` names the pathology precisely: a
*learner* (per `Policy::is_learner`) that ran the whole stream with an empty
library **and no recorded §11/§17 failure** — distinguishing it both from FLAT
(no library by design) and from a failure that is already visible in
`MetaCost::library_failures`. `metrics::mining_blackouts` returns just those
conditions, to be reported before any contrast. The participation counts also
tell a *pathological* blackout (many tasks solved, nothing learned) apart from a
*benign* one (nothing solved to learn from).

## The fix is a real tradeoff, deferred to the freeze (§6.1)

Raising `overmine_factor` (mine deeper than 3, keep the best 3 that survive the
filter) *would* recover stream 7: the admissible concept at rank 7 would be
found. But it is an open question, not a free win — the pilot measured that
mining deeper collapsed four policies onto identical libraries and cost 57 solved
tasks, erasing the very contrast the experiment exists to measure
(`docs/pilot_report.md` §6; `DEFAULT_OVERMINE_FACTOR` doc). Lowering
`min_expanded_operator_nodes` would admit the trivial patterns the filter exists
to reject.

Per §5.3/§6.1: re-tuning either knob on the strength of this run is still
permitted at pilot stage, but each round spends the calibration licence and must
be frozen in `docs/preregistration.md` **before** Stage 3, not after. This
diagnosis does not itself change any parameter; it makes the failure visible and
records the tradeoff so the freeze decision is made deliberately.
