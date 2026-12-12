//! Shared components. OWNER: web-core agent. web-admin puts its own components in components/admin/.
//!
//! Stable API for other pages (do not change signatures):
//! - `layout::Layout { children }` — header nav + auth guard; wrap every page behind login in it.
//! - `field_form::FieldForm { fields: Signal<Vec<Field>>, value: RwSignal<JsonMap> }`,
//!   `field_form::apply_defaults(&[Field], &mut JsonMap)`, `field_form::validate(&[Field], &JsonMap) -> Result<(), String>`.
//! - `toast::{toast_success, toast_error}(impl Into<String>)`, `toast::toast_result(Result<T,String>, ok_msg)`.
//! - `confirm::confirm(msg).await -> bool`, `confirm::confirm_with(ConfirmOpts).await -> bool`.
//! - `modal::Modal { show: RwSignal<bool>, title: Signal<String>, children, footer?, class? }`.
//! - `heartbeat_bar::HeartbeatBar { beats: Signal<Vec<Heartbeat>> (oldest first), small? }`.
//! - `status_badge::StatusBadge { status: Signal<Option<Status>> }`, `status_class`, `status_text`.
//! - `uptime::Uptime { value: Signal<Option<f64>>, status: Signal<Option<Status>>, title? }`, `format_uptime`.
//! - `tags::TagBadge { name, color, value? }`, `tags::TagPicker { value: RwSignal<Vec<MonitorTag>> }`, `TAG_COLORS`.
//! - `icons::Icon { name: &'static str, size? }`.
//! - `format::{fmt_datetime, fmt_ping}`, `events_table::{EventsTable { beats, show_name? }, Pager { page, total, per_page? }}`.
//! - `monitor_list::MonitorList`, `ping_chart::PingChart { monitor_id }`, `conditions::ConditionsEditor { value, variables }`.
//! - `crate::pages::dashboard::DashboardShell { children }`: Layout + monitor list column.
//! - `badge_dialog::BadgeDialog { show, monitor_id, name }`, `notification_dialog::NotificationDialog { show, editing, on_saved }`.
//! - `confirm::confirm_checkbox(ConfirmOpts { checkbox, .. }).await -> Option<bool>`, `toast::toast_info`,
//!   `state::{base_url, copy_text, delete_monitor}`.
//! - Global state: `crate::state::app()` (signals), `state::{set_theme, theme, me, logout}`;
//!   i18n: `crate::i18n::{t, tf, tn, set_locale, locale, LANGUAGES}`.
pub mod admin;
pub mod badge_dialog;
pub mod conditions;
pub mod confirm;
pub mod engine_health;
pub mod events_table;
pub mod favicon;
pub mod field_form;
pub mod format;
pub mod heartbeat_bar;
pub mod icons;
pub mod layout;
pub mod modal;
pub mod monitor_list;
pub mod notification_dialog;
pub mod ping_chart;
pub mod status_badge;
pub mod tags;
pub mod toast;
pub mod uptime;
