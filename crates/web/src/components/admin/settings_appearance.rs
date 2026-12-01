//! Settings > Appearance (upstream components/settings/Appearance.vue). Client-side preferences kept in
//! localStorage under upstream's keys. OWNER: web-admin agent.
use super::common::options;
use crate::i18n::{locale, set_locale, t, LANGUAGES};
use crate::state::{local_get, local_set, set_theme, theme};
use leptos::prelude::*;

/// Radio group for one preference.
#[component]
fn PrefRadios(
    name: &'static str,
    value: RwSignal<String>,
    options: &'static [(&'static str, &'static str)],
    on_set: fn(&str),
) -> impl IntoView {
    options
        .iter()
        .map(|(v, label)| {
            let id = format!("{name}-{v}");
            view! {
                <div class="form-check form-check-inline">
                    <input id=id.clone() class="form-check-input" type="radio" name=name
                        prop:checked=move || value.get() == *v
                        on:change=move |_| {
                            on_set(v);
                            value.set((*v).into());
                        }/>
                    <label class="form-check-label" for=id>{move || t(label)}</label>
                </div>
            }
        })
        .collect_view()
}

#[component]
pub fn AppearanceSettings() -> impl IntoView {
    let theme_v = RwSignal::new(theme());
    let bar = RwSignal::new(local_get("heartbeatBarTheme").unwrap_or_else(|| "normal".into()));
    let elapsed = RwSignal::new(local_get("styleElapsedTime").unwrap_or_else(|| "no-line".into()));
    view! {
        <div class="my-4">
            <div class="mb-4">
                <label for="language" class="form-label">{move || t("Language")}</label>
                <select id="language" class="form-select" prop:value=locale on:change=move |ev| set_locale(&event_target_value(&ev))>
                    {options(LANGUAGES.iter().map(|(c, n)| ((*c).to_string(), (*n).to_string())).collect(), Signal::derive(locale))}
                </select>
            </div>
            <div class="mb-4">
                <label class="form-label">{move || t("Theme")}</label>
                <div><PrefRadios name="theme" value=theme_v options=&[("light", "Light"), ("dark", "Dark"), ("auto", "Auto")] on_set=set_theme/></div>
            </div>
            <div class="mb-4">
                <label class="form-label">{move || t("Theme - Heartbeat Bar")}</label>
                <div><PrefRadios name="heartbeatBarTheme" value=bar options=&[("normal", "Normal"), ("bottom", "Bottom"), ("none", "None")]
                    on_set=|v| local_set("heartbeatBarTheme", v)/></div>
            </div>
            <div class="mb-4">
                <label class="form-label">{move || t("styleElapsedTime")}</label>
                <div><PrefRadios name="styleElapsedTime" value=elapsed
                    options=&[("no-line", "styleElapsedTimeShowNoLine"), ("with-line", "styleElapsedTimeShowWithLine"), ("none", "None")]
                    on_set=|v| local_set("styleElapsedTime", v)/></div>
            </div>
        </div>
    }
}
