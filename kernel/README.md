# cabasa-kernel

The safety core of [Cabasa](https://github.com/zimkk/cabasa), an agent framework. It decides whether a budget has room, and which step a tool call may take next. You get it with `cabasa`, and need it on its own only for your own agent loop.

`src/lib.rt` is the source, in [Rattle](https://github.com/anthropics/rattle), and Rattle's compiler proves its contracts. `rust/lib.rs` is the same code without the contracts, for the Rust compiler. It uses nothing but `core`.
