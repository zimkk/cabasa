# Cabasa and Rattle

[Rattle](https://github.com/anthropics/rattle) is Anthropic's language in which a function's contract is proved when it compiles. It came out in December 2026 as a research preview. Its README says that it isn't for deployment, that it isn't maintained, and that it takes no contributions. Building its compiler takes hours on a large machine.

An enterprise can't build on that yet. So Cabasa takes the part that gains most from proof, the core that guards money and side effects, to Rattle now, and keeps everything usable with a Rust compiler.

| | Today |
|---|---|
| The core's rules | Proved in AnTT, for every sequence of steps |
| The core, `kernel/src/lib.rt` | Written in Rattle, compiled by its bootstrap compiler, run |
| The core's contracts | Written, not yet checked |
| The framework, `src/*.rs` | Written for the common part of Rust and Rattle's Rust dialect. **Not yet compiled with Rattle** |

`kernel/rust/lib.rs` is made from `lib.rt` by `kernel/to_rust.sh`, which removes the contracts. `kernel/to_rust.sh --check` shows that it is up to date.

## Compile the core with the bootstrap compiler

Follow Rattle's `reference/stage0` to build AnTT. Then list the crates and run it, which takes about 15 minutes on four cores:

```sh
cat > crates <<END
core $RATTLE/library/core/src/lib.rt
cabasa_kernel $CABASA/kernel/src/lib.rt
app $CABASA/kernel/tests/main.rt cabasa_kernel
END
$RATTLE/reference/stage0/stage0.sh --unproved crates app.out
./app.out; echo $?     # 42
```

## Next steps in Rattle

1. Compile `src/` with the full compiler, and fix what the dialect doesn't take.
2. Check the core's contracts, and write the proofs in `kernel/proofs`.
3. Move `State::apply` into the core, so that the proof covers how a run uses it.

## Related projects

We found no general agent framework for Rattle in December 2026, but neighbours:

- [rattle-agent-runtime](https://github.com/asdat/rattle-agent-runtime) puts verified admission rules in front of agents.
- [ri-harness](https://github.com/dpraj007/ri-harness), [rattle-agent](https://github.com/joeVenner/rattle-agent) and [ratchet](https://github.com/h1km4t1ll0/ratchet) are agents or harnesses for one use.
- [prism-mcp-rattle](https://github.com/prismworks-ai/prism-mcp-rattle) is an MCP SDK, [kurokeep-rattle](https://github.com/greglum/kurokeep-rattle) a gateway to models, and [sandcastle-verified-router](https://github.com/gizmax/sandcastle-verified-router) a router with bounded cost.

We read their public pages and didn't run them.
