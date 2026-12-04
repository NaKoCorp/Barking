---
title: Report a vulnerability
description: How to report a security flaw in Barking privately, what is in scope, and what happens after your report.
---

Found a flaw in Barking? Report it privately, so that it can be fixed before it is public. The policy itself lives in [SECURITY.md](../../../SECURITY.md) at the root of the repository; this page sums it up.

> [!WARNING]
> Barking is a prototype. It has not been externally audited, and relays can see the IP addresses of the clients that connect to them. Reports are welcome: they shape the audit that must come before any wider use.

## How to report

Do not open a public issue. Report through GitHub's private vulnerability reporting:

1. **Open the Security tab.** Go to the [Security tab](https://github.com/NaKoCorp/Barking/security) of the repository.
2. **Click Report a vulnerability.** Describe the issue, how to reproduce it, and its impact.

You should get an answer within a week. Once a fix is ready, the report is published as a GitHub security advisory, crediting you unless you prefer otherwise.

## In scope

Everything in the repository, in particular:

- **the protocol and its cryptography** (`barking-core`, `barking-packet`, `barking-proto`): confidentiality, authentication, metadata leaks;
- **the nodes and the push relay** (`barking-node`, `barking-dht`, `barking-push`): remote crashes, resource exhaustion, ways to link a mailbox to a user;
- **the clients** (`barking-cli`, `barking-net`, `barking-ffi`, the iOS app in `apple/`): local storage, key handling;
- **the release process**: reproducible builds and GitHub provenance attestations (`scripts/`, `.github/workflows/`).

## Out of scope

- Findings that need a compromised device.
- Denial of service by sheer volume against a single node.

## Supported versions

Only the `main` branch and the latest release are supported.

## See also

- [Security](index.md): the threat model, and what is known not to be protected yet.
- [Verify a release](verify.md): check where a binary comes from.
