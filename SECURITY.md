# Security policy

Vibe runs coding agents, terminals and a browser on your machine, and it can pair with
your phone. We take security reports seriously.

## Reporting a vulnerability

**Don't open a public issue.** Report the vulnerability privately through
[GitHub's private vulnerability reporting](https://github.com/govijr/agent-phone-v2/security/advisories/new).

Please include:

- what the issue is and what an attacker could do with it
- the Vibe version and OS
- steps to reproduce, or a proof of concept

We aim to acknowledge reports within 3 working days and to keep you updated until a fix
ships. We'll credit you in the release notes unless you'd rather we didn't.

## Supported versions

Only the latest release receives security fixes. Installed copies update themselves, so
please stay current.

## Scope

These are especially in scope:

- Vibe Host and phone pairing (`~/.gx/host`, the bearer listener, tailnet access)
- the automation socket, CLI and MCP servers
- the update mechanism
- cookie import and the built-in browser
