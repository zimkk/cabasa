# Not there yet

- Programs in a Rattle build, as MCP servers or commands, since Rattle can't start one.
- Tools that give pictures back to the model. They give text.
- A way to give a run more than its first limits. Start a new run with what the old one found.
- Windows is tested on each change, but only with Rust, and without the tests that need Unix programs.
- Use in earnest. If you try it, [tell us](https://github.com/zimkk/cabasa/issues) what got in your way.

# Left out on purpose

- **A graph of steps.** [Plain Rust](guide.md#fixed-workflows) does it, and the compiler checks it.
- **A store for memory or documents.** Everyone has another database, and a tool is a few lines.
- **A server.** Call an agent from the web framework that you use.
- **Hundreds of integrations.** MCP servers are those, and they work with every framework.
- **Starting tools while the answer still comes in.** A turn ends with its slowest tool, so it saves next to nothing, and a tool would run before the whole answer was in the journal.
- **Guessing that an agent goes in circles.** Limits and `max_calls` stop it for certain, and a guess would sometimes stop good work.
- **A service for evaluations.** `Script` and a loop over your cases do the work, in the tests that you have anyway.
