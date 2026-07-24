# Five-Input WINDOW-C versus FLAT Extension Result

**Extension only, run 2026-07-23.** This result is not a Stage 3 rerun or a
Stage 4 robustness arm. Its `u32` sparse-ledger artifacts and the paired
`WINDOW-C` versus `FLAT` comparison must not be pooled with any four-input
statistics, intervals, or hypothesis tests.

## Pilot And Bin Decision

The separate pilot used seed `30060601`, 24 samples, and ledger budget `100000`.
It reached 9,078 logical candidates and produced the exact observed language-cost
histogram below.

| Cost | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Targets | 3 | 3 | 1 | 3 | 2 | 2 | 1 | 2 |

The selected bins are `3-4`, `5-6`, and `7-8`. They partition the pilot's
nontrivial observed range into increasing difficulty bands; costs 1-2 were
excluded because they are the sparse projection/negation range. The pilot hash
is `d177c935c1fb2181a2797a963eddc75c82818b10bdf49acae90c4e27a3bc2320`.

## Manifest Inspection

`benchmarks/five-input/manifest/five_input_manifest.json` has hash
`608359f6c8bb6708716c758466878371b279793b2dd7b0c020c3cd302c047711` and
uses the selected bins, pilot hash, seed `30060602`, and budget `100000`.

- 12 streams x 100 tasks: 1,200 tasks total.
- Every stream has 100 distinct targets and task indices.
- Bin allocation is 408 targets in `3-4` and 396 each in `5-6` and `7-8`.
- `five_input_audit.json` records the inspection note and the hidden generator
  programs. The documented human inspection gate is satisfied: the recorded
  inspector is the human reviewer, signed off on 2026-07-23, and the note states
  that this human review follows and supersedes the earlier automated OpenCode
  pass made during construction.

## Paired Result

The run used checkpoint `K=25`, window `W=100`, and library bound `N=8`.
`runs/five-input-window-v-flat.json` has hash
`6ec556c8263551c3a3425172dff3dca2ee765a3452ad688977c719b9712c8b0e` and
contains 2,400 aligned rows, 1,200 per policy.

| Policy | Solved | Charged cost | Mean charged cost per task |
| --- | ---: | ---: | ---: |
| FLAT | 1,200 / 1,200 | 2,383,799 | 1,986.50 |
| WINDOW-C | 1,200 / 1,200 | 4,389,780 | 3,658.15 |

`WINDOW-C - FLAT` is **+2,005,981** charged candidates (+84.15%) with no
solve-rate difference. The stream is the replication unit: the mean paired
cost difference is +167,165.08 candidates, the median is +156,464.5, and all
12 streams favor FLAT (range +99,162 to +250,906 for `WINDOW-C - FLAT`).

| Base-cost bin | FLAT cost | WINDOW-C cost | WINDOW-C - FLAT |
| --- | ---: | ---: | ---: |
| 3-4 | 24,832 | 25,690 | +858 (+3.46%) |
| 5-6 | 255,524 | 366,037 | +110,513 (+43.25%) |
| 7-8 | 2,103,443 | 3,998,053 | +1,894,610 (+90.07%) |

## Interpretation

This isolated five-input extension finds that the current `WINDOW-C` setup
increases search effort relative to `FLAT`, despite equal 100% solve rates.
The difference is concentrated in the highest selected base-cost bin. This is
an extension-specific descriptive result only: it does not revise the frozen
Stage 3 core result, Stage 4 robustness conclusions, or their statistics.
