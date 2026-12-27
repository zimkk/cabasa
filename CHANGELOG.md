# Changes

Versions follow [Semantic Versioning](https://semver.org). Before 1.0, a new minor version can break code, and this file says how. A journal of an older version stays readable.

## 0.1.0, not released yet

The first version:

- Agents with tools, policies, approvals, limits, sub-agents and structured output, for Claude and any server with the OpenAI chat format.
- A journal of each run, from which it goes on after a pause or a crash.
- A safety core whose code is proved by Rattle's compiler.
- Notes that replace a conversation once it is too long.
- A way to stop a run from another thread.
- MCP servers over HTTP and as programs on the same machine.
- The command line `cabasa`, to start projects and to show, check and answer runs.
- Builds with Rust 1.89 or later on Linux and macOS, and with Rattle on Linux.
