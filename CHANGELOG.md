# Changelog

All notable changes are recorded here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Changed
- The interface, status page default accent and notification emails use the logo green (`#0b7a2a`, with a lighter `#4cc06a` for green text in dark mode).

### Added
- Alerting: per-link delay and escalation, recoveries only to channels that got the DOWN alert, channel tag and active-hour rules, template preview, SMTP certificate expiry.

### Security
- SFTP host key pinning, no push tokens over MCP, password re-check and audit for backups, redacted monitor URLs, security headers, 2FA-safe `/metrics`.
