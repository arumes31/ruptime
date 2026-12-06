# Glossary

| Upstream term | Meaning | Rust name |
|---|---|---|
| monitor | One thing being checked on an interval | `ruptime_core::Monitor`, table `monitors` |
| monitor type | Check implementation (`http`, `dns`, ...) | `ruptime_plugin::MonitorType`, crates `monitors-net`, `monitors-svc` |
| heartbeat / beat | Result of one check | `ruptime_core::Heartbeat`, table `heartbeats` |
| important beat | Beat whose status differs from the previous one; triggers notifications | `Heartbeat.important` |
| retries / maxretries | Failed checks tolerated as PENDING before DOWN | `Monitor.max_retries`, `Heartbeat.retries` |
| resendInterval | Re-send DOWN notification every N beats | `Monitor.resend_interval` |
| upside down | Invert UP/DOWN | `Monitor.upside_down` |
| notification provider | Delivery channel (discord, smtp, ...) | `ruptime_plugin::Notifier`, crates `notify-a`, `notify-b` |
| notification | A configured provider instance | `ruptime_core::Notification` |
| conditions | Expression tree evaluated against check variables | `ruptime_engine::conditions` |
| uptime calculator | Minutely/hourly/daily aggregate stats | `ruptime_engine::uptime`, tables `stat_*` |
| maintenance | Window during which monitors report MAINTENANCE | `ruptime_core::Maintenance`, `ruptime_engine::maintenance` |
| status page | Public page of grouped monitors | `ruptime_core::StatusPage`, crate `public` |
| incident | Pinned message on a status page | `ruptime_core::Incident` |
| push monitor | Passive monitor fed by `/api/push/:token` | type `push` |
| group monitor | Monitor whose status derives from its children | type `group` |
