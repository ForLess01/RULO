# Command history performance — 2026-12-22

On macOS arm64, median `Ctrl+R` search time fell from 1.88–3.49 ms to
0.35–0.98 ms across four synthetic queries. These measurements cover the
history lookup alone. Rendering, input dispatch and release performance were
outside the test.

## Results

Times in microseconds, measured locally with Rust 1.96.0 in the default test
profile. The baseline was the working tree at `80eed1d` with existing local
changes. Each row compares the lookup before and after its optimization.

| Lookup | Median before | Median after | p95 before | p95 after |
| --- | ---: | ---: | ---: | ---: |
| Prefix `cargo` | 1,877 | 478 | 1,998 | 504 |
| Substring `workspace` | 2,456 | 675 | 2,571 | 709 |
| Subsequence `ctw` | 3,053 | 982 | 3,166 | 1,044 |
| No match `zzz` | 3,488 | 354 | 3,601 | 378 |
| Inline suggestion, missing prefix `git` | 22 | 10 | 25 | 11 |

The [timing test](../crates/rulo-app/src/warp_prompt.rs) creates 2,000 unique
commands of the form `cargo test --workspace --test integration_0000`. It
warms each query and records 101 lookups with history loading excluded.
The first three queries match all entries and return 64. This stresses broad
matches; a mixed real-world history may give different results. Run timings
separately from the rest of the suite to reduce interference.

## Changes and checks

- `CommandHistory::fuzzy_search` now normalizes the query once, reuses scratch
  space and keeps the best 64 matches when the palette requests 64. Previously
  it cloned every matching command and sorted the full list before truncation.
  It still scans the history so an older, stronger match can win.
- `suggest_suffix` checks the prefix before scanning a matching suffix for
  line breaks. Exact matches and multiline commands remain ineligible.
- Four regression tests cover limits, ties, late winners, Unicode character
  offsets, partial matches, and multiline suggestions.
- Workspace: 499 tests passed before, 503 after, zero failures. Both opt-in
  tests passed separately: history timing and the 32-scene Metal gallery.
  Formatting passed. Clippy completed with existing warnings; the `rulo`
  binary went from 165 to 164 warnings.

## Reproduce

```sh
cargo test --workspace --locked --no-fail-fast
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked
cargo test -p rulo-app --locked measure_history_search -- --ignored --nocapture --test-threads=1
```

The timing test prints the current measurements. To compare a different
revision, keep the same fixture, toolchain, profile and machine. Measure
interactive latency separately with short and long commands in a live window
before drawing conclusions about typing responsiveness.
