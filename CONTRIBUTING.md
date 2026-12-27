# Contribute

Bug reports are the most useful thing. Give the version, what you did, and what happened. If a run went wrong, `cabasa show run.jsonl` tells its story, but look for private data before you post it.

For a larger change, open an issue first, so that nobody works for nothing.

## Set up

You need Rust 1.89 or later and OpenSSL 3 with its headers. Then:

```sh
./test.sh
```

It checks the format, runs clippy and all tests, and says which checks it skipped:

- For the proofs of the code, have Rattle in a folder `rattle` beside this one, and Bazel. See [docs/rattle.md](docs/rattle.md).
- For the proofs of the model, set `ANTT` and `ANTT_HOME`.
- For MCP against the official SDK, set `CABASA_MCP_PYTHON` to a Python that has the package `mcp`.

`cargo run --example live` tries a real model, for a few cents.

## Rules of the code

- **The core stays small.** Whatever decides if a step may happen is in `kernel/src/lib.rt`, with a contract. Run `kernel/to_rust.sh` after a change there.
- **Every step goes through `State::apply`.** Nothing takes effect that the journal doesn't have.
- **Both compilers take the code.** Rattle's Rust dialect lacks some things, so write `Point { x: x }` and spell out matches. No dependencies.
- **A fix comes with a test** that fails without it.
- **Doubt means stricter.** If a policy, a schema or a journal is unclear, refuse it.

What you contribute is under the Apache License 2.0, like the rest.
