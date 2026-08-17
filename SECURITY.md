# Security Policy

## Supported Versions

| Version | Supported |
| ------- | --------- |
| 0.1.x   | Yes (pre-release — API may change) |

## Reporting a Vulnerability

If you discover a security vulnerability in `alterion-mpp-parser`, **please do not open a public issue or merge request.**

Report it privately by emailing:

**security@alterion.dpdns.org**

Please include:
- A description of the vulnerability
- Steps to reproduce or a proof-of-concept
- The version(s) affected
- Any suggested mitigation

You will get an acknowledgement within 72 hours and an assessment within 7 days.

## Scope

This crate parses **untrusted binary input**: a `.mpp` is a file that arrives from
somewhere else, and every offset, length and count in it is attacker-controlled.
The following are in scope and are treated as security bugs, not merely defects:

- A panic, unwrap or index-out-of-bounds reachable from a malformed file
- An integer overflow that turns into an out-of-range read
- Unbounded allocation driven by a length field in the file
- Non-termination: a loop that a crafted file can keep going indefinitely

The parser is written to bound every read against the real length of the stream
and to return `None` rather than trust a field. If you find input that gets past
that, it is worth reporting.

## Out of scope

- Incorrect values read from a well-formed file. That is a bug; open an issue.
- Password-protected files. These are detected and refused, not decrypted.
