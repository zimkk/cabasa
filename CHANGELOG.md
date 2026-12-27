# Changes

Versions follow [Semantic Versioning](https://semver.org). Before 1.0, a new minor version can break code, and this file says how. A journal of an older version stays readable.

## 0.1.0

The first version:

- Agents with tools, policies, approvals, limits, sub-agents and structured output, for Claude and any server with the OpenAI chat format.
- A journal of each run, from which it goes on after a pause or a crash.
- A safety core whose code is proved by Rattle's compiler.
- Notes that replace a conversation once it is too long.
- A way to stop a run from another thread.
- MCP servers over HTTP and as programs on the same machine, with sign-in for people and for programs.
- Answers that fail a check or a schema go back to the model with the reason.
- Rules in code beside the policy, time limits for tools, and a budget that many runs share, also across processes.
- Backup models, pictures and PDF documents as input, and web search for Claude.
- Tools to search and edit files, and to run commands.
- Traces for OpenTelemetry, made from the journal.
- Tests from recorded runs.
- Caching for Claude that runs share, and prices by the length of a request.
- The command line `cabasa`, to start projects, to sign in, and to list, show, check, answer and trace runs.
- Builds with Rust 1.89 or later on Linux, macOS and Windows, and with Rattle on Linux.
