# Reproducibility bundle (§18.5)

This is the manifest for the optional reproducibility bundle. It inventories the
frozen inputs from which every reported result regenerates bit-for-bit, records
the anchoring hashes, and gives the exact commands to rebuild the large
regenerable artifacts that the bundle deliberately does **not** ship.

Assemble with:

```bash
sh scripts/make_repro_bundle.sh
# -> dist/aud-repro-bundle-<shortcommit>.tar.gz  (+ SHA256SUMS inside)
```

The script bundles exactly the git-tracked working tree (`git ls-files`), so it
inherits `.gitignore`: `target/`, `runs/` (604 MB), and the 3.7 MB core
`benchmarks/manifest/` are excluded because they are deterministic outputs, not
inputs. Everything needed to *recreate* them is included.

## What is in the bundle

| Category (§18.5) | Paths |
|---|---|
| **Source** | `src/`, `examples/`, `tests/`, `Cargo.toml` |
| **Pinned deps** | `Cargo.lock` — the full transitive pin; direct deps are only `sha2` and `thiserror` |
| **Frozen configs** | `configs/core.json`, `configs/robustness.json`, `configs/robustness/*.json`, `configs/pilot.json` |
| **Frozen manifests (tracked)** | `benchmarks/base_complexity/*`, `benchmarks/manifest-tswap/*`, `benchmarks/five-input/manifest/*`, `benchmarks/five-input/pilot.json` |
| **Enumeration contract** | `docs/experiment_contract.md` (+ executable `tests/experiment_contract.rs`) |
| **Seeds** | `configs/*` (master seeds) and each run's 537-entry purpose-keyed seed map inside `runs/<id>/config.json` (regenerated, see below) |
| **Hashes** | this file, plus `run.*_hash` stamped on every regenerated run row |
| **Result tables** | `docs/core_result.md`, `docs/core_run_report.md`, `docs/robustness_report.md`, `docs/required_outputs.md`, `docs/five_input_extension_result.md` |
| **Figure scripts** | `src/figures.rs` + the `aud analyze` path (no plotting crate) |
| **Preregistration** | `docs/preregistration.md` (source commit `7637b1a`) |

## Anchoring hashes (four-input core)

These are recorded in `runs/stage3-core-12s/config.json` and reproduced here so a
rebuilt artifact can be checked without the original run present.

| Artifact | Value |
|---|---|
| Core run code commit | `da5ccdb322922d6eaf2c5b1ba30d1d6bbc534ce0` |
| Base-complexity hash | `a9eb16cce8ffd26918d235bfbc221ed2e1d64c0c3fa1c536c54e016c69210e51` |
| Pool content hash | `06bf79313d667c34822f5947f6e1ec98823d4872be6a124d54d6d1ec7158cba2` |
| Core benchmark manifest hash | `34231d04541ada7b1a804ba50ccf72fce497c3234f6730991b7730eea4c34934` |
| Core experiment configuration hash | `1d6b15c09528050329c3b2ed70ba2db613c16c5c873b42e719592c0878bcc69f` |
| Manifest master seed | `0000000001352770` (= `--seed 20260720`) |
| DSL version | `0.1.0` |
| Enumeration order version | `1.0.0` |
| Run schema version | `1.1.0` |

## Anchoring hashes (five-input extension)

| Artifact | Value |
|---|---|
| Pilot hash | `d177c935c1fb2181a2797a963eddc75c82818b10bdf49acae90c4e27a3bc2320` |
| Manifest hash | `608359f6c8bb6708716c758466878371b279793b2dd7b0c020c3cd302c047711` |
| Run hash (`runs/five-input-window-v-flat.json`) | `6ec556c8263551c3a3425172dff3dca2ee765a3452ad688977c719b9712c8b0e` |
| Inspection gate | human sign-off recorded in `benchmarks/five-input/manifest/five_input_audit.json`, 2026-07-23 |

## Regenerating the excluded outputs

Everything below is deterministic from the bundled inputs; hashes above are the
acceptance test.

1. **Build** (Rust 2024, deps pinned by `Cargo.lock`):
   ```bash
   cargo build --release
   cargo test --release        # unit + conformance (incl. python_parity, experiment_contract)
   ```

2. **Base-complexity tables** (all 65,536 four-input functions):
   ```bash
   cargo run --release -- mincost   # must match base_complexity_hash above
   ```

3. **Core benchmark manifest** (gitignored, 3.7 MB, deterministic):
   ```bash
   cargo run --release -- manifest --seed 20260720 --streams 12 \
       --inspected-by "<reviewer>" --note "<inspection note>"
   # -> benchmarks/manifest/  ;  must match the core manifest hash above
   ```

4. **Core run** (`stage3-core-12s`) and every Stage 4 arm, from `configs/`:
   ```bash
   cargo run --release -- run --config configs/core.json
   cargo run --release -- run --config configs/robustness/n16.json    # etc.
   ```
   The λ = 0 case must reproduce `stage3-core-12s` byte-for-byte across all
   42,000 rows (only `run_id`/`code_commit` stamps differ) — the regression that
   certifies the λ wiring.

5. **Figures and tables** (no rerun of synthesis):
   ```bash
   cargo run --release -- analyze --run runs/stage3-core-12s
   ```
   Two successive redraws are byte-identical.

6. **Five-input extension** (separate `u32` sparse-ledger domain):
   ```bash
   cargo run --release -- five-input ...   # pilot -> manifest (inspection gate) -> WINDOW-C vs FLAT
   ```
   Match the five-input hashes above.

## Verifying a received bundle

```bash
tar -xzf aud-repro-bundle-<commit>.tar.gz
cd aud-repro-bundle-<commit>
sha256sum -c SHA256SUMS
```
