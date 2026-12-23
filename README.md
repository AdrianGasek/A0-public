<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/dusk-dark.png">
    <img src="assets/dusk.png" alt="Dusk, the A0 logo" width="112" height="112">
  </picture>
</p>

<h1 align="center">A0</h1>

A0 is an experimental programming language for AI coding agents. Its compiler exposes structured diagnostics and function inspection. An agent can read the current instruction for a binding, submit a patch against that instruction, and run the checked candidate. A stale patch is rejected before an output file is created.

The compiler checks types and value ownership, accounts for execution steps, and generates Rust for native builds. Generated programs do not require an AI model or a tracing garbage collector. Three desktop examples use A0 for application logic and a shared Rust host for the interface.

## Mission

A coding agent should be able to see what it is changing, check whether the change is valid, and explain the result. A0 explores how much of that work the language and compiler can make explicit. The compiler provides a small, structured view of the relevant code and checks the proposed edit against the program the agent actually read.

We want to make three parts of that workflow easier to verify.

- **Read.** Inspect the relevant function and its dependencies before editing. Measure how much context an agent needs to predict behavior and identify the right place to make a change.
- **Repair.** Use structured diagnostics and checked patches to make focused changes. Compare first-pass repair success, unintended changes, and cost per successful repair under controlled conditions.
- **Run.** Turn checked programs into native executables. Use command-line and desktop examples to exercise the language against real program behavior.

The experiments will tell us where this design helps, what extra context costs, and which errors agents still miss.

## Why A0?

The **A** is for **agent**, the intended author of an A0 program. The **0** is a starting point. We begin with a small language and add features as examples and experiments show a need for them. The language is called **A0**, with a zero, and its source files use the `.a0` extension.

## Quick start

Install [rustup](https://rustup.rs/). On Windows, install the Visual Studio C++ Build Tools and Windows SDK for the MSVC toolchain. On macOS, install the Xcode command-line tools. On Linux, install a C toolchain and pkg-config. The desktop examples also need OpenGL and a graphical session. The first Cargo build downloads the pinned Rust toolchain and dependencies.

Run these commands from the repository root.

```sh
cargo build --locked --release
cargo run --locked --release -- run examples/ratio.a0 main
cargo run --locked --release -- inspect examples/ratio.a0 main
cargo run --locked --release -- patch examples/ratio.a0 examples/change.json -o candidate.a0
cargo run --locked --release -- run candidate.a0 main
```

The two `run` commands return `42` and `0`. The patch leaves the original source intact and requires a fresh output filename on a filesystem that supports hard links. Reapplying the same patch to the candidate with a fresh output name returns `E_STALE`.

[Watch the compiler demo](evidence/a0-demo.gif) · [Read the language and CLI reference](docs/LANGUAGE.md)

## Desktop examples

```sh
cargo run --locked --release -p a0-desktop
```

The default example simulates a texture budget. Set the environment variable `A0_APP` to `editor` for the number editor or `converter` for the temperature converter before running the same command.

## Tests and benchmarks

```sh
cargo test --locked --workspace --release
cargo run --locked --release -- test examples/converter.a0
```

Rust regression tests live in [tests/](tests/). The [benchmarks](benchmarks/) document how to measure native batch execution locally. The [evidence](evidence/) directory records how to replay the demo and the checks verified for this snapshot.

A0 is at version 0.2.0.

## License

[Apache License 2.0](LICENSE).
