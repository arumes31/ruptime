# Changelog

All notable changes are recorded here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Changed
- Dashboard list: pending pills are blue like maintenance; drop a monitor on a group to move it in, on another row to move it into that row's group (or the top level), or on empty list space to move it to the top level.
- README: new demo GIF of the compact list, filters, an outage and the dark theme (`bench/record-demo.js` records it).
- Dashboard list: compact one-line rows with status-icon uptime pills, tags beside the name, filter chips coloured by status (down red, pending and maintenance blue) and quick filter tokens; dark mode uses the Night Signal palette. The "Remove from group" drop zone is gone: set the group in the monitor settings.
- The interface, status page default accent and notification emails use the logo green (`#0b7a2a`, with a lighter `#4cc06a` for green text in dark mode).

### Added
- `bench/`: resource and dashboard-load comparison with Uptime Kuma; results in the README.
- Multi-arch container image: `ghcr.io/arumes31/ruptime` is published for `linux/amd64` and `linux/arm64`.
- Alerting: per-link delay and escalation, recoveries only to channels that got the DOWN alert, channel tag and active-hour rules, template preview, SMTP certificate expiry.

### Security
- SFTP host key pinning, no push tokens over MCP, password re-check and audit for backups, redacted monitor URLs, security headers, 2FA-safe `/metrics`.
