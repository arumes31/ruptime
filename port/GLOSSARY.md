# Glossary

| Upstream term | Meaning | Rust name |
|---|---|---|
| monitor | One thing being checked on an interval | `kuma_core::Monitor`, table `monitors` |
| monitor type | Check implementation (`http`, `dns`, ...) | `kuma_plugin::MonitorType`, crates `monitors-net`, `monitors-svc` |
| heartbeat / beat | Result of one check | `kuma_core::Heartbeat`, table `heartbeats` |
| important beat | Beat whose status differs from the previous one; triggers notifications | `Heartbeat.important` |
| retries / maxretries | Failed checks tolerated as PENDING before DOWN | `Monitor.max_retries`, `Heartbeat.retries` |
| resendInterval | Re-send DOWN notification every N beats | `Monitor.resend_interval` |
| upside down | Invert UP/DOWN | `Monitor.upside_down` |
| notification provider | Delivery channel (discord, smtp, ...) | `kuma_plugin::Notifier`, crates `notify-a`, `notify-b` |
| notification | A configured provider instance | `kuma_core::Notification` |
| conditions | Expression tree evaluated against check variables | `kuma_engine::conditions` |
| uptime calculator | Minutely/hourly/daily aggregate stats | `kuma_engine::uptime`, tables `stat_*` |
| maintenance | Window during which monitors report MAINTENANCE | `kuma_core::Maintenance`, `kuma_engine::maintenance` |
| status page | Public page of grouped monitors | `kuma_core::StatusPage`, crate `public` |
| incident | Pinned message on a status page | `kuma_core::Incident` |
| push monitor | Passive monitor fed by `/api/push/:token` | type `push` |
| group monitor | Monitor whose status derives from its children | type `group` |
