# Native batch benchmark

Build with `cargo build --locked --release` from the repository root, then run one of these commands with Python 3.

```sh
python benchmarks/native_batch.py target/release/a0c
```

```powershell
python benchmarks/native_batch.py target/release/a0c.exe
```

The benchmark runs the same three inputs in separate fresh invocations and in a single batch. It verifies the returned values and reports median wall-clock time in milliseconds across repeated samples. It alternates which mode runs first. Timings include process startup, checking, native compilation, and output handling. Cargo compilation is outside the measurement.

The example measures one benefit of compiling once for multiple inputs. It does not assess model performance or predict the speedup for other programs. For comparisons, report the OS, compiler version, machine, and sample count.
