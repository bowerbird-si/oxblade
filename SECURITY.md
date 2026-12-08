# Security policy

Report vulnerabilities privately: on this repository's **Security** tab, choose **Report a
vulnerability**. Don't open a public issue.

We acknowledge reports within 3 working days and share a plan within 10 working days. The full policy is
the organisation's [SECURITY.md](https://github.com/bowerbird-si/package-kit/blob/49661a9fb6e2b4bcbe31a5624e9ac24ecae08333/SECURITY.md).

## Supported versions

| Version | Supported until |
| --- | --- |
| 0.3.x | Current supported line (0.3.1 or later; 0.3.0 is yanked) |
| 0.2.x | Unsupported from 2026-12-05; upgrade to 0.3 |
| 0.1.x | Unsupported from 2026-12-05; upgrade to 0.3 |

## Published advisories

- [GHSA-mpcc-qhww-gm9r](https://github.com/bowerbird-si/oxblade/security/advisories/GHSA-mpcc-qhww-gm9r):
  output of a plain-text render could be treated as trusted HTML. Affects 0.1.0 to 0.3.0; fixed in 0.3.1.

See the [threat model](design/threat-model.md) for trust boundaries, rendering guarantees and limits.
