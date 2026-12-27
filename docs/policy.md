# Policies

A policy decides on each tool call: `allow`, `ask` a person, or `deny`. Write it in code for small agents:

```rust
Policy::new().allow("crm_*").deny("*_delete").max_calls("send_email", 5)
```

`Policy::new()` allows what only reads and asks for the rest. `Policy::closed()` denies whatever no rule allows.

For more, use a file. [policies/support.json](../policies/support.json) is this one:

```json
{
  "defaults": { "read": "allow", "write": "ask", "destructive": "deny" },
  "rules": [
    { "tools": "refund", "when": { "dollars": { "at_least": 0, "at_most": 50 } }, "then": "allow" },
    {
      "tools": "refund",
      "when": { "dollars": { "not": { "at_most": 500 } } },
      "then": "deny",
      "because": "Refunds over $500 go through finance."
    },
    { "tools": "write_file", "when": { "path": { "under": "drafts" } }, "then": "allow" }
  ],
  "max_calls": { "refund": 3 }
}
```

Refunds up to $50 are paid at once, up to $500 a person decides, and above that nobody can. One run pays three at most.

## How it decides

1. Every rule whose `tools` and `when` fit has a say, and the **strictest wins**. The order of the rules doesn't matter, and no rule can loosen another.
2. If none fits, `defaults` decides by the tool's effect.
3. A cap in `max_calls` that is reached denies, whatever else fits.

A call to an unknown tool, or with input that doesn't fit the tool's schema, is denied before any rule is read.

## Fields of a rule

| Field | |
|---|---|
| `tools` | A name, in which `*` stands for any text |
| `then` | `allow`, `ask` or `deny` |
| `when` | Tests by field of the input. All have to hold. A path such as `address.country` goes into objects, and `args.0` is the first of a list |
| `because` | Shown to the approver, and told to the model |

[Rules in code](guide.md#rules-in-code) can hold more calls back, but never let one through that the policy doesn't.

## Tests

| Test | Holds if the value |
|---|---|
| `equals`, `one_of` | is this, or one of these |
| `at_least`, `at_most` | is a number in this range |
| `starts_with`, `ends_with`, `contains` | is text with this part |
| `matches` | is text that fits a pattern with `*` |
| `under` | is a path inside this folder. A path with `..` never is, and links aren't followed |
| `not` | fails this test |

Several tests in one object have to hold together, as in `{ "at_least": 0, "at_most": 50 }`.

## When in doubt, it is strict

- If a field is missing or has another type, a rule that allows doesn't fit, and one that asks or denies does.
- An unknown field, test or verdict in the file is an error. So a typo can't open a hole.

Tests of text are as weak as the text. `starts_with: "https://example.com"` also holds for `https://example.com.evil.net`. Prefer `equals` and `one_of`, and tools whose inputs are narrow.
