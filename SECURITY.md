# Security

## Report a problem

Please report a security problem in private, with **Report a vulnerability** under this repository's [Security tab](https://github.com/zimkk/cabasa/security/advisories/new), and not in a public issue.

Say which version you use, what an attacker could do, and the steps that show it. A journal can hold private data, so send only the part that matters.

These count, among others:

- a tool that starts against the policy, or without the approval that it needs
- a run that commits more than its limits
- a changed journal that `cabasa verify` accepts, beyond the two limits in [docs/safety.md](docs/safety.md)
- a way out of the folder of `files::tools`, or a certificate check that passes when it shouldn't
- a secret that ends up in a journal, an error or a program's environment

That a model can be talked into asking for a bad tool call isn't a flaw in Cabasa. The policy is there to stop such a call.

## Versions

Only the latest release gets fixes.
