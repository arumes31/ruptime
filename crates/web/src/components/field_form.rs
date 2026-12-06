//! Generic form for plugin-declared fields (`ruptime_core::Field`), bound to a JSON object.
//!
//! Values are written typed: Number -> JSON number, Bool -> bool, Json -> parsed value, others -> string.
//! Empty optional inputs remove the key. Call `apply_defaults` before showing a new object and
//! `validate` before saving.
use leptos::prelude::*;
use ruptime_core::{Field, FieldKind, JsonMap};
use serde_json::Value;

use crate::i18n::t;

/// Insert `Field.default` for keys that are missing (Bool fields without default become `false`).
/// Several fields may share one key (one per condition case, `show_when` and/or `and_when`): unconditional
/// fields go first so the conditions can be judged, then the shown variant's default wins over the hidden ones'.
pub fn apply_defaults(fields: &[Field], map: &mut JsonMap) {
    let (conditional, unconditional): (Vec<&Field>, Vec<&Field>) =
        fields.iter().partition(|f| is_conditional(f));
    for f in unconditional {
        default_one(f, map);
    }
    for shown in [true, false] {
        for f in &conditional {
            if visible(f, map) == shown {
                default_one(f, map);
            }
        }
    }
}

fn default_one(f: &Field, map: &mut JsonMap) {
    if map.contains_key(&f.key) {
        return;
    }
    match (&f.default, &f.kind) {
        (Some(d), _) => {
            map.insert(f.key.clone(), d.clone());
        }
        (None, FieldKind::Bool) => {
            map.insert(f.key.clone(), Value::Bool(false));
        }
        _ => {}
    }
}

fn is_conditional(f: &Field) -> bool {
    f.show_when.is_some() || !f.and_when.is_empty()
}

/// Whether `f` is shown for the current values (`Field.show_when` and every `Field.and_when`).
pub fn visible(f: &Field, map: &JsonMap) -> bool {
    let holds = |c: &ruptime_core::FieldCond| {
        let v = display(&FieldKind::Text, map.get(&c.key));
        c.values.contains(&v)
    };
    f.show_when.as_ref().is_none_or(holds) && f.and_when.iter().all(holds)
}

/// Check required fields that are shown. Returns the translated label of the first missing one.
pub fn validate(fields: &[Field], map: &JsonMap) -> Result<(), String> {
    for f in fields
        .iter()
        .filter(|f| f.required && !matches!(f.kind, FieldKind::Bool) && visible(f, map))
    {
        let missing = match map.get(&f.key) {
            None | Some(Value::Null) => true,
            Some(Value::String(s)) => s.trim().is_empty(),
            _ => false,
        };
        if missing {
            return Err(format!("{}: {}", t(&f.label), t("This field is required")));
        }
    }
    Ok(())
}

/// Text shown in the input for a stored value.
fn display(kind: &FieldKind, v: Option<&Value>) -> String {
    match (kind, v) {
        (_, None | Some(Value::Null)) => String::new(),
        (FieldKind::Json, Some(v)) => serde_json::to_string_pretty(v).unwrap_or_default(),
        (_, Some(Value::String(s))) => s.clone(),
        (_, Some(v)) => v.to_string(),
    }
}

/// Parse input text into the stored value. `Ok(None)` = remove the key, `Err` = invalid input.
pub fn parse_input(kind: &FieldKind, text: &str) -> Result<Option<Value>, String> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    match kind {
        FieldKind::Number => {
            let n: f64 = text.trim().parse().map_err(|_| t("Invalid number"))?;
            Ok(Some(if n.fract() == 0.0 && n.abs() < 9e15 {
                Value::from(n as i64)
            } else {
                Value::from(n)
            }))
        }
        FieldKind::Json => serde_json::from_str(text)
            .map(Some)
            .map_err(|e| e.to_string()),
        _ => Ok(Some(Value::String(text.to_string()))),
    }
}

#[component]
pub fn FieldForm(
    #[prop(into)] fields: Signal<Vec<Field>>,
    value: RwSignal<JsonMap>,
) -> impl IntoView {
    move || {
        fields
            .get()
            .into_iter()
            .enumerate()
            .map(|(i, f)| {
                if !is_conditional(&f) {
                    return field_row(i, f, value);
                }
                // Hidden fields are not rendered at all: they are neither `required` nor written, so several
                // fields may share one key as long as only one of them is shown.
                let shown = Memo::new({
                    let f = f.clone();
                    move |_| value.with(|m| visible(&f, m))
                });
                (move || shown.get().then(|| field_row(i, f.clone(), value))).into_any()
            })
            .collect::<Vec<_>>()
    }
}

/// `index`: position in the field list, part of the DOM id because keys may repeat.
fn field_row(index: usize, f: Field, value: RwSignal<JsonMap>) -> AnyView {
    let id = format!("ff-{}-{index}", f.key);
    let key = f.key.clone();
    let label = f.label.clone();
    let help = f.help.clone();
    let placeholder = f.placeholder.clone().unwrap_or_default();
    let required = f.required;
    let label_view = {
        let id = id.clone();
        let label = label.clone();
        move || view! { <label class="form-label" for=id.clone()>{t(&label)}{required.then_some(" *")}</label> }
    };
    let help_view = help.map(|h| view! { <div class="form-text">{t(&h)}</div> });

    let input: AnyView = match f.kind.clone() {
        FieldKind::Bool => {
            let k = key.clone();
            return view! {
                <div class="mb-3 form-check">
                    <input type="checkbox" class="form-check-input" id=id.clone()
                        prop:checked=move || value.with(|m| m.get(&k).and_then(Value::as_bool).unwrap_or(false))
                        on:change=move |e| { let c = event_target_checked(&e); value.update(|m| { m.insert(key.clone(), Value::Bool(c)); }); }/>
                    <label class="form-check-label" for=id>{t(&label)}</label>
                    {help_view}
                </div>
            }
            .into_any();
        }
        FieldKind::Select { options } => {
            let k = key.clone();
            let k2 = key.clone();
            // A value left by another variant of this key (other `show_when` case) is not offered here:
            // fall back to this field's default, or to "unset".
            let stored = value.with_untracked(|m| display(&FieldKind::Text, m.get(&key)));
            if !stored.is_empty() && !options.iter().any(|o| o.value == stored) {
                let default = f.default.clone();
                let key = key.clone();
                value.update(|m| match default {
                    Some(d) => {
                        m.insert(key, d);
                    }
                    None => {
                        m.remove(&key);
                    }
                });
            }
            view! {
                <select class="form-select" id=id.clone() required=required
                    prop:value=move || value.with(|m| display(&FieldKind::Text, m.get(&k)))
                    on:change=move |e| {
                        let v = event_target_value(&e);
                        value.update(|m| { if v.is_empty() { m.remove(&key); } else { m.insert(key.clone(), Value::String(v)); } });
                    }>
                    {(!required && !options.iter().any(|o| o.value.is_empty())).then(|| view! { <option value=""></option> })}
                    {options.into_iter().map(|o| {
                        let (k, v) = (k2.clone(), o.value.clone());
                        view! { <option value=o.value.clone() prop:selected=move || value.with(|m| display(&FieldKind::Text, m.get(&k)) == v)>{t(&o.label)}</option> }
                    }).collect::<Vec<_>>()}
                </select>
            }
            .into_any()
        }
        kind @ (FieldKind::Number | FieldKind::Json) => {
            // Local text so partial input ("1.", "{") is not overwritten; synced when the stored value changes.
            let k = key.clone();
            let text = RwSignal::new(value.with_untracked(|m| display(&kind, m.get(&k))));
            let error = RwSignal::new(None::<String>);
            {
                let kind = kind.clone();
                let k = k.clone();
                Effect::new(move |_| {
                    let stored = value.with(|m| m.get(&k).cloned());
                    let current = parse_input(&kind, &text.get_untracked()).ok().flatten();
                    if current != stored {
                        text.set(display(&kind, stored.as_ref()));
                        error.set(None);
                    }
                });
            }
            let on_input = {
                let kind = kind.clone();
                move |s: String| {
                    text.set(s.clone());
                    match parse_input(&kind, &s) {
                        Ok(v) => {
                            error.set(None);
                            value.update(|m| match v {
                                Some(v) => {
                                    m.insert(k.clone(), v);
                                }
                                None => {
                                    m.remove(&k);
                                }
                            });
                        }
                        Err(e) => error.set(Some(e)),
                    }
                }
            };
            let control = if kind == FieldKind::Json {
                view! {
                    <textarea class="form-control font-monospace" id=id.clone() rows="4" placeholder=placeholder.clone()
                        class:is-invalid=move || error.with(Option::is_some)
                        prop:value=move || text.get() on:input=move |e| on_input(event_target_value(&e))></textarea>
                }
                .into_any()
            } else {
                view! {
                    <input type="number" step="any" class="form-control" id=id.clone() placeholder=placeholder.clone()
                        required=required class:is-invalid=move || error.with(Option::is_some)
                        prop:value=move || text.get() on:input=move |e| on_input(event_target_value(&e))/>
                }
                .into_any()
            };
            view! { {control}{move || error.get().map(|e| view! { <div class="invalid-feedback">{e}</div> })} }.into_any()
        }
        kind => {
            let k = key.clone();
            let get = move || value.with(|m| display(&FieldKind::Text, m.get(&k)));
            let set = move |s: String| {
                value.update(|m| {
                    if s.is_empty() && !required {
                        m.remove(&key);
                    } else {
                        m.insert(key.clone(), Value::String(s));
                    }
                })
            };
            if kind == FieldKind::Textarea {
                view! {
                    <textarea class="form-control" id=id.clone() rows="3" placeholder=placeholder required=required
                        prop:value=get on:input=move |e| set(event_target_value(&e))></textarea>
                }
                .into_any()
            } else {
                let ty = match kind {
                    FieldKind::Password => "password",
                    FieldKind::Url => "url",
                    FieldKind::Email => "email",
                    _ => "text",
                };
                view! {
                    <input type=ty class="form-control" id=id.clone() placeholder=placeholder required=required
                        autocomplete=if ty == "password" { "new-password" } else { "off" }
                        prop:value=get on:input=move |e| set(event_target_value(&e))/>
                }
                .into_any()
            }
        }
    };
    view! { <div class="mb-3">{label_view}{input}{help_view}</div> }.into_any()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_typed_values() {
        assert_eq!(
            parse_input(&FieldKind::Number, "5"),
            Ok(Some(Value::from(5)))
        );
        assert_eq!(
            parse_input(&FieldKind::Number, "1.5"),
            Ok(Some(Value::from(1.5)))
        );
        assert!(parse_input(&FieldKind::Number, "x").is_err());
        assert_eq!(parse_input(&FieldKind::Text, ""), Ok(None));
        assert_eq!(
            parse_input(&FieldKind::Json, "{\"a\":1}"),
            Ok(Some(serde_json::json!({"a":1})))
        );
        assert!(parse_input(&FieldKind::Json, "{").is_err());
    }

    #[test]
    fn defaults_and_required() {
        let fields = vec![
            Field::text("a", "A").required(),
            Field::bool("b", "B"),
            Field::number("n", "N").default_value(3),
        ];
        let mut m = JsonMap::new();
        apply_defaults(&fields, &mut m);
        assert_eq!(m.get("b"), Some(&Value::Bool(false)));
        assert_eq!(m.get("n"), Some(&Value::from(3)));
        assert!(validate(&fields, &m).is_err());
        m.insert("a".into(), Value::from("x"));
        assert!(validate(&fields, &m).is_ok());
    }

    #[test]
    fn fields_sharing_a_key_and_bool_conditions() {
        let fields = vec![
            Field::select("protocol", "P", &[("ICMP", "ICMP")])
                .default_value("ICMP")
                .show_when("subtype", &["ping"]),
            Field::select("protocol", "P", &[("UDP", "UDP")])
                .default_value("UDP")
                .show_when("subtype", &["dns"]),
            Field::select("subtype", "S", &[("ping", "Ping"), ("dns", "DNS")]).default_value("dns"),
            Field::number("max", "Max")
                .show_when("save", &["true"])
                .required(),
            Field::bool("save", "Save"),
        ];
        let mut m = JsonMap::new();
        apply_defaults(&fields, &mut m);
        // The default of the variant that is shown for the default subtype, not of the first one listed.
        assert_eq!(m.get("protocol"), Some(&Value::from("UDP")));
        // Bool conditions compare as "true" / "false".
        assert!(!visible(&fields[3], &m) && validate(&fields, &m).is_ok());
        m.insert("save".into(), Value::Bool(true));
        assert!(visible(&fields[3], &m) && validate(&fields, &m).is_err());
    }

    #[test]
    fn show_when_hides_and_skips_validation() {
        let f = Field::text("user", "User")
            .required()
            .show_when("authMethod", &["basic"]);
        let none = Field::text("x", "X").show_when("authMethod", &[""]);
        let mut m = JsonMap::new();
        assert!(!visible(&f, &m) && visible(&none, &m));
        assert!(validate(std::slice::from_ref(&f), &m).is_ok());
        m.insert("authMethod".into(), Value::from("basic"));
        assert!(visible(&f, &m) && !visible(&none, &m));
        assert!(validate(std::slice::from_ref(&f), &m).is_err());
    }

    #[test]
    fn and_when_needs_every_condition() {
        let f = Field::text("body", "Body")
            .show_when("method", &["POST", "PUT"])
            .and_when("custom", &["true"]);
        let mut m = JsonMap::new();
        m.insert("method".into(), Value::from("POST"));
        assert!(!visible(&f, &m));
        m.insert("custom".into(), Value::Bool(true));
        assert!(visible(&f, &m));
        m.insert("method".into(), Value::from("GET"));
        assert!(!visible(&f, &m));
    }

    #[test]
    fn variants_differing_only_in_and_when() {
        let fields = vec![
            Field::select("v", "V", &[("a", "A")])
                .default_value("a")
                .and_when("x", &["true"]),
            Field::select("v", "V", &[("b", "B")])
                .default_value("b")
                .and_when("x", &["false"]),
            Field::bool("x", "X"),
        ];
        let mut m = JsonMap::new();
        apply_defaults(&fields, &mut m);
        // `x` defaults to false first, so the second variant's default is taken.
        assert_eq!(m.get("v"), Some(&Value::from("b")));
        assert!(!visible(&fields[0], &m) && visible(&fields[1], &m));
    }
}
