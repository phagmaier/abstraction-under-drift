# Stage 3 core run — frozen 12-stream result

**Run id:** `stage3-core-12s`

**Date:** 2026-07-23

**Code:** `da5ccdb322922d6eaf2c5b1ba30d1d6bbc534ce0`

**Preregistration source:** `7637b1a6534a73e95cf89cd0fb9bfe639d9a3365`

**Config hash:** `1d6b15c09528050329c3b2ed70ba2db613c16c5c873b42e719592c0878bcc69f`

**Manifest content hash:** `34231d04541ada7b1a804ba50ccf72fce497c3234f6730991b7730eea4c34934`

This is the first Stage 3 result. Unlike `docs/pilot_report.md` and
`docs/full_run_report.md`, it was produced only after
`docs/preregistration.md` froze the design. The run used `B=372542`, `N=8`,
`K=25`, `W=100`, `R=50`, `M=1`, `lambda=0`, the shared minimum expanded size
of 4, and `overmine_factor=1`. No parameter or manifest row changed during the
run.

Command:

```bash
target/release/aud run \
  --config configs/core.json \
  --manifest benchmarks/manifest/benchmark_manifest.json \
  --streams 12 --tasks 500 --run-id stage3-core-12s
```

## 1. Completion and integrity

The invocation completed without restart in **290.1 s**. Independent monitoring
observed **2,928,584 KiB** maximum process RSS; final artifacts occupy **37
MiB**.

Validation passed:

- 42,000 task rows = 12 streams × 7 conditions × 500 tasks;
- 1,680 library events and 1,680 checkpoint-cost rows = 12 × 7 × 20;
- all conditions saw identical manifest order and checkpoint indices;
- every charged cost, solved flag, discovery rank, and representative-presence
  invariant holds;
- every solved representative evaluates to its recorded truth table;
- every active library is dependency-closed;
- every row has the frozen run/config/code/manifest provenance;
- all task/event library hashes occur in the 278-library pricing index and all
  discovery-table hashes are present;
- all 537 purpose-keyed seeds are persisted, including all 12 reservoir seeds;
- zero policy-update, pricing, or resource-ceiling failures;
- zero whole-stream silent mining blackouts; and
- core stream 0 exactly matches the final dry run in every non-timing field and
  all 29 library/discovery hashes.

Artifact SHA-256 values:

| Artifact | SHA-256 |
|---|---|
| `config.json` | `fd4fea74553cd0ce9ad6b9c08b208c76b3c6e1b363bd4d6e33cd5bbfa53bd696` |
| `manifest.json` | `98655d543b41fdf9c6d48e2f644a5cda05af6e031a57bed8e195804dd551653b` |
| `task_metrics.jsonl` | `ca6283cf47a36901103965ad02a112c5e84b58c5e5c194afab6cfeed2d38cf67` |
| `library_events.jsonl` | `048441ce17f10ae574ca48bf30c3cd435449a535b77b1aeee3e13bc8e8ba137b` |
| `abstractions.jsonl` | `0cb2ae91b636e92c9732b5c2f2ccb779d2aa6d17e6af4349e1727475ad11cf40` |
| `checkpoint_costs.jsonl` | `d44441ad885749c988105d502c5e854fd726f1b8c2fad2197fb61884196df15a` |
| `pricing_index.json` | `28bf0bdd9a31dc80e0beb47fd86b011ea602befb72765b10542a162494b07421` |

The local validation log is
`runs/stage3-core-12s/logs/validation.md`.

### Recorded memory-instrumentation anomaly

No pricing call exceeded the preregistered 1.0 s operational threshold; the
maximum was **0.805 s**. `peak_memory_bytes`, however, reached **2,990,555,136**,
above the Stage 1 128 MiB per-library threshold. The dry run already showed why:
this field is process-wide high-water RSS and rises as the shared pricing cache
accumulates, so it is not an incremental per-library measure. The anomaly was
recorded before the core invocation, the design was not changed, the process
completed, and no row was removed or replaced.

## 2. Policy outcomes

`ORACLE` is a regime-aware diagnostic, not a learned policy.

| Condition | Solved / 6,000 | Solve rate | Total charged cost | Mean cost / stream |
|---|---:|---:|---:|---:|
| `FLAT` | 3,420 | 57.00% | 1,524,475,857 | 127,039,655 |
| `ORACLE` *(diagnostic)* | 4,908 | 81.80% | 910,373,437 | 75,864,453 |
| `FROZEN-C` | 3,690 | 61.50% | 1,343,336,868 | 111,944,739 |
| `APPEND-C` | 2,991 | 49.85% | 1,516,437,167 | 126,369,764 |
| `HISTORY-C` | 3,500 | 58.33% | 1,382,117,520 | 115,176,460 |
| `WINDOW-C` | 3,632 | 60.53% | **1,336,669,401** | **111,389,117** |
| `REPLAY-C` | 3,555 | 59.25% | 1,363,224,567 | 113,602,047 |

Solved tasks by regime (1,200 tasks per cell):

| Condition | P | S | T | P′ | MIX |
|---|---:|---:|---:|---:|---:|
| `FLAT` | 708 | 673 | 703 | 652 | 684 |
| `ORACLE` *(diagnostic)* | 1,151 | 872 | 897 | 1,112 | 876 |
| `FROZEN-C` | 940 | 709 | 432 | 987 | 622 |
| `APPEND-C` | 948 | 593 | 338 | 729 | 383 |
| `HISTORY-C` | 940 | 686 | 390 | 908 | 576 |
| `WINDOW-C` | 940 | 694 | 410 | 944 | 644 |
| `REPLAY-C` | 940 | 683 | 440 | 910 | 582 |

The qualitative pilot warning remains visible: every learned policy loses solve
rate to `FLAT` in T even though diagnostic `ORACLE` gains strongly there.

## 3. Preregistered task-metric contrasts

Each cost value below is the mean of 12 signed per-stream differences `A − B`.
Intervals are the frozen two-sided 95% percentile bootstrap intervals over
streams, using 10,000 draws and seed `f5feb6954e912df0`. Negative cost favors A.
No formal p-values were computed.

| Primary endpoint | Estimate | 95% interval | Directional prediction |
|---|---:|---:|---|
| 1. `HISTORY-C − APPEND-C`, full cost | **−11,193,304** | [−15,115,807, −6,831,104] | Supported |
| 2. `REPLAY-C − WINDOW-C`, P′ cost | **+1,313,639** | [+329,143, +2,490,121] | Reversed |
| 3-S. `APPEND-C − FLAT`, first 10 S tasks | −102,852 | [−403,705, +239,638] | Not supported; interval includes zero |
| 3-T. `APPEND-C − FLAT`, first 10 T tasks | **+669,013** | [+386,248, +932,071] | Supported |

### Best learned versus FLAT

The frozen selection rule chooses the learned policy with the lowest mean
full-stream cumulative charged cost. It selected **`WINDOW-C`**.

| Primary endpoint | Estimate (`WINDOW-C − FLAT`) | 95% interval |
|---|---:|---:|
| Full-stream cumulative charged cost | **−15,650,538** | [−20,565,217, −10,049,269] |
| Per-stream solve-rate difference | **+3.53 percentage points** | [+0.47, +6.67] pp |

Thus the prespecified best learned policy beats `FLAT` on both registered task
outcomes in this sample. This remains a same-sample selected-best comparison,
not an independently selected policy estimate, exactly as stated in the
preregistration.

## 4. Compression-versus-leverage endpoint

Primary contrast 5 — the Spearman correlation between promotion net utility and
next-block individually priced leverage — **is now estimated.** It was produced
by the separately planned individual concept-pricing pass, run through
`aud analyze` after this report's task-metric contrasts were already written.
Nothing in §1–§3 changed.

Each of the 41 distinct promoted concepts was priced once as `base` versus
`base + concept` at this run's own `B = 372542` and cost model, and every one of
the 493 promotions was summarized by the frozen definition: median charged log
gain over the next 25 chronological tasks, correlated with `Utility::net`,
stream-grouped percentile bootstrap, 10,000 draws, seed `f5feb6954e912df0`.

| Primary endpoint | Estimate | 95% interval | Directional prediction |
|---|---:|---:|---|
| 5. Spearman ρ, promotion utility vs next-block leverage | **−0.300** | [−0.377, −0.228] | **Reversed** |

`H5` predicted a positive correlation. The estimate is negative and its interval
excludes zero: in this run, how well a concept compressed the corpus it was
mined from is a mildly negative predictor of the search effort it later saves.
A secondary same-regime holdout measure, drawn from streams the lineage never
saw, agrees in sign and magnitude (ρ = −0.254, [−0.323, −0.182]), so this is not
an artifact of the next-block window.

The mechanism is visible once §12.7's in-sample group is measured beside the
held-out ones. Median charged log gain by regime at creation:

| Regime at creation | Promotions | Mining corpus (in-sample) | Next block (held out) |
|---|---:|---:|---:|
| P | 192 | 2.711 | 2.168 |
| S | 123 | 2.023 | **0.000** |
| T | 71 | 1.149 | **0.000** |
| P′ | 71 | 0.960 | 0.942 |
| MIX | 36 | 0.792 | **0.000** |

The miner is not failing to compress. It compresses S, T and MIX corpora
successfully and buys nothing forward — the entire in-sample gain vanishes, and
164 of the 493 promotions show that shape outright (corpus leverage above 0.5
with next-block leverage at or below zero). The concepts that do transfer are
the low-utility parity ones.

Corpus leverage is excluded from §12.8's held-out condition by construction: a
concept mined from those tasks gaining on them is compression, not transfer.

This makes contrast 2's reversal and the T collapse in §2 read as one finding
rather than three: the miner's compression objective and the search's forward
cost come apart outside the parity regimes.

Full detail, including the §12.8 validated-event tally, is in
`docs/required_outputs.md`. Two parts of §12.7 remain unmeasured and are named
there: mining-corpus leverage, and leave-one-out marginal leverage for a sample
that has not been declared.

## 5. Required outputs

Every §18 output regenerates from this run's saved rows alone, via
`aud analyze --run runs/stage3-core-12s`. See `docs/required_outputs.md`.
