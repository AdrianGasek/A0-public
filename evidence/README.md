# Reproducible evidence

[a0-demo.gif](a0-demo.gif) walks through the compiler quick start. The original program returns `42`. The candidate created by the patch returns `0`. Applying the same patch to that candidate returns `E_STALE` and creates no retry file. The original file remains unchanged.

To replay the final step after following the [quick start](../README.md#quick-start), use a fresh output name.

```sh
cargo run --locked --release -- patch candidate.a0 examples/change.json -o retry.a0
```

See the [regression tests](../tests/) for compiler and host behavior and the [benchmark procedure](../benchmarks/) for timing native execution.

## Initial verification

Verified on Windows x64 with Rust 1.100.1.

| Command | Result |
| --- | --- |
| `cargo fmt --all --check` | Passed |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | Passed |
| `cargo test --locked --workspace --release` | 101 passed |
| `cargo build --locked --workspace --release` | Passed |
| `cargo audit --deny warnings` with cargo-audit 0.23.0 | Passed |
| `a0c test examples/converter.a0` | 4 passed |

## Example benchmark run

On Windows x64 with an Intel Core i5-11400F and Rust 1.100.1, five samples per mode produced the results below. Both modes returned `[42, 0, -28]`.

| Mode | Median elapsed time |
| --- | ---: |
| Three separate invocations | 1502.715 ms |
| One batch of three inputs | 618.243 ms |
