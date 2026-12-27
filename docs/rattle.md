# Cabasa and Rattle

[Rattle](https://github.com/anthropics/rattle) is Anthropic's language in which a function's contract is proved when it compiles. It came out in December 2026 as a research preview. Its README says that it isn't for deployment, that it isn't maintained, and that it takes no contributions. Building its compiler takes hours on a large machine.

An enterprise can't build on that yet. So the same source builds with both compilers: with Rattle, which proves the core that guards money and side effects, and with Rust, which anyone has.

| | Today |
|---|---|
| The core's rules, `model/` | Proved in AnTT, for every sequence of steps |
| The core's code, `kernel/src/lib.rt` | Written in Rattle, and its contracts proved by Rattle's compiler |
| The framework, `src/*.rs` | Compiles in Rattle's Rust dialect, unchanged, and passes its tests there. Only `process.rs` is left out, since Rattle can't start programs. It has no proofs |
| HTTPS | Works through OpenSSL, which no theorem covers |

`kernel/rust/lib.rs` is made from `lib.rt` by `kernel/to_rust.sh`, which removes the contracts. `kernel/to_rust.sh --check` shows that it is up to date.

## Build it with Rattle

Build Rattle's compiler as its README says, in a folder `rattle` beside this one. This needs Bazel. Then:

```sh
bazel run //kernel:cabasa_kernel.dev    # prove the core: minutes at first, then seconds
bazel build //kernel/demo:demo           # a small program with the core, proved down to its machine code
bazel build //:cli //:chat              # the command line and the chat example, unproved
bazel-bin/chat some-folder
```

Your own agent is a `rattle_binary` like `chat` in [BUILD.bazel](../BUILD.bazel).

If Bazel's registry isn't reachable, put this into Rattle's `user.bazelrc`: `common --registry=https://raw.githubusercontent.com/bazelbuild/bazel-central-registry/main/` and `common --lockfile_mode=off`.

## Next steps in Rattle

1. Move `State::apply` into the core, so that the proof covers how a run uses it.
2. Prove that the journal's reader accepts only what its writer wrote.
3. Prove the policy matcher: the strictest rule wins, for any policy.

## Related projects

We found no general agent framework for Rattle in December 2026, but neighbours:

- [rattle-agent-runtime](https://github.com/asdat/rattle-agent-runtime) puts verified admission rules in front of agents.
- [ri-harness](https://github.com/dpraj007/ri-harness), [rattle-agent](https://github.com/joeVenner/rattle-agent) and [ratchet](https://github.com/h1km4t1ll0/ratchet) are agents or harnesses for one use.
- [prism-mcp-rattle](https://github.com/prismworks-ai/prism-mcp-rattle) is an MCP SDK, [kurokeep-rattle](https://github.com/greglum/kurokeep-rattle) a gateway to models, and [sandcastle-verified-router](https://github.com/gizmax/sandcastle-verified-router) a router with bounded cost.

We read their public pages and didn't run them.
