//! Monitor conditions editor (upstream EditMonitorConditions.vue). Edits the upstream JSON tree:
//! `[{type:"expression", andOr, variable, operator, value} | {type:"group", andOr, children:[...]}]`.
use leptos::prelude::*;
use ruptime_core::ConditionVariable;
use serde_json::{Value, json};

use super::icons::Icon;
use crate::i18n::t;

/// Operator id -> upstream caption (translation key), server/monitor-conditions/operators.js.
pub fn operator_caption(id: &str) -> &str {
    match id {
        "equals" | "num_equals" => "equals",
        "not_equals" | "num_not_equals" => "not equals",
        "contains" => "contains",
        "not_contains" => "not contains",
        "starts_with" => "starts with",
        "not_starts_with" => "not starts with",
        "ends_with" => "ends with",
        "not_ends_with" => "not ends with",
        "lt" => "less than",
        "gt" => "greater than",
        "lte" => "less than or equal to",
        "gte" => "greater than or equal to",
        other => other,
    }
}

fn new_condition(vars: &[ConditionVariable]) -> Value {
    let v = vars.first();
    json!({
        "type": "expression",
        "variable": v.map(|v| v.id.clone()),
        "operator": v.and_then(|v| v.operators.first().cloned()),
        "value": "",
        "andOr": "and",
    })
}

/// Structure without values: the tree re-renders only when nodes are added/removed, so typing keeps focus.
fn shape(v: &Value) -> String {
    match v {
        Value::Array(a) => format!("[{}]", a.iter().map(shape).collect::<Vec<_>>().join(",")),
        Value::Object(o) if o.get("type").and_then(Value::as_str) == Some("group") => {
            format!("g{}", o.get("children").map(shape).unwrap_or_default())
        }
        _ => "e".into(),
    }
}

/// Mutable node list at `path` (indices of groups from the root).
fn list_at<'a>(root: &'a mut Value, path: &[usize]) -> Option<&'a mut Vec<Value>> {
    let mut cur = root;
    for i in path {
        cur = cur.as_array_mut()?.get_mut(*i)?.get_mut("children")?;
    }
    cur.as_array_mut()
}

fn node_at<'a>(root: &'a Value, path: &[usize], i: usize) -> Option<&'a Value> {
    let mut cur = root;
    for p in path {
        cur = cur.get(*p)?.get("children")?;
    }
    cur.get(i)
}

#[derive(Clone, Copy)]
struct Ctx {
    value: RwSignal<Value>,
    vars: StoredValue<Vec<ConditionVariable>>,
}

impl Ctx {
    fn get(&self, path: &[usize], i: usize, field: &str) -> String {
        self.value.with_untracked(|v| {
            node_at(v, path, i)
                .and_then(|n| n.get(field))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        })
    }

    fn set(&self, path: Vec<usize>, i: usize, field: &'static str, val: String) {
        self.value.update(|v| {
            if let Some(n) = list_at(v, &path)
                .and_then(|l| l.get_mut(i))
                .and_then(Value::as_object_mut)
            {
                n.insert(field.into(), Value::String(val));
            }
        });
    }

    fn push(&self, path: &[usize], node: Value) {
        self.value.update(|v| {
            if !v.is_array() {
                *v = Value::Array(vec![]);
            }
            if let Some(l) = list_at(v, path) {
                l.push(node);
            }
        });
    }

    fn remove(&self, path: &[usize], i: usize) {
        self.value.update(|v| {
            if let Some(l) = list_at(v, path).filter(|l| i < l.len()) {
                l.remove(i);
            }
        });
    }
}

fn render_list(ctx: Ctx, path: Vec<usize>) -> AnyView {
    let nodes: Vec<bool> = ctx.value.with_untracked(|v| {
        let mut cur = v;
        for p in &path {
            match cur.get(*p).and_then(|n| n.get("children")) {
                Some(c) => cur = c,
                None => return vec![],
            }
        }
        cur.as_array()
            .map(|a| {
                a.iter()
                    .map(|n| n.get("type").and_then(Value::as_str) == Some("group"))
                    .collect()
            })
            .unwrap_or_default()
    });
    let len = nodes.len();
    let in_group = !path.is_empty();
    nodes
        .into_iter()
        .enumerate()
        .map(|(i, is_group)| {
            let path = path.clone();
            let and_or = (i > 0).then(|| {
                let p = path.clone();
                let init_and_or = ctx.get(&path, i, "andOr");
                view! {
                    <select class="form-select and-or-select" prop:value=ctx.get(&path, i, "andOr")
                        on:change=move |e| ctx.set(p.clone(), i, "andOr", event_target_value(&e))>
                        <option value="and" prop:selected=init_and_or == "and">{t("and")}</option>
                        <option value="or" prop:selected=init_and_or == "or">{t("or")}</option>
                    </select>
                }
            });
            if is_group {
                let mut child = path.clone();
                child.push(i);
                let (pr, pa) = (path.clone(), child.clone());
                view! {
                    <div class="condition-group">
                        <div class="condition-row">
                            {and_or}
                            <span class="flex-grow"></span>
                            <button type="button" class="btn btn-outline-danger btn-sm" title=t("conditionDeleteGroup")
                                on:click=move |_| ctx.remove(&pr, i)><Icon name="trash"/></button>
                        </div>
                        {render_list(ctx, child)}
                        <button type="button" class="btn btn-outline btn-sm"
                            on:click=move |_| ctx.push(&pa, new_condition(&ctx.vars.get_value()))>{t("conditionAdd")}</button>
                    </div>
                }
                .into_any()
            } else {
                let (p1, p2, p3, pr, path_op) = (path.clone(), path.clone(), path.clone(), path.clone(), path.clone());
                let variable = RwSignal::new(ctx.get(&path, i, "variable"));
                let ops = move || {
                    ctx.vars.with_value(|vs| vs.iter().find(|v| v.id == variable.get()).map(|v| v.operators.clone()))
                        .unwrap_or_default()
                };
                let removable = !in_group || i > 0 || len > 1;
                view! {
                    <div class="condition-row">
                        {and_or}
                        <select class="form-select" prop:value=variable.get_untracked()
                            on:change=move |e| { let v = event_target_value(&e); variable.set(v.clone()); ctx.set(p1.clone(), i, "variable", v); }>
                            {ctx.vars.get_value().into_iter().map(|v| {
                                let sel = v.id == variable.get_untracked();
                                view! { <option value=v.id.clone() prop:selected=sel>{t(&v.id)}</option> }
                            }).collect::<Vec<_>>()}
                        </select>
                        <select class="form-select" prop:value=ctx.get(&path, i, "operator")
                            on:change=move |e| ctx.set(p2.clone(), i, "operator", event_target_value(&e))>
                            {move || {
                                let cur = ctx.get(&path_op, i, "operator");
                                ops().into_iter().map(|o| view! { <option value=o.clone() prop:selected=o == cur>{t(operator_caption(&o))}</option> }).collect::<Vec<_>>()
                            }}
                        </select>
                        <input class="form-control" required aria-label=t("conditionValuePlaceholder")
                            prop:value=ctx.get(&path, i, "value")
                            on:input=move |e| ctx.set(p3.clone(), i, "value", event_target_value(&e))/>
                        {removable.then(|| view! {
                            <button type="button" class="btn btn-outline-danger btn-sm" title=t("conditionDelete")
                                on:click=move |_| ctx.remove(&pr, i)><Icon name="trash"/></button>
                        })}
                    </div>
                }
                .into_any()
            }
        })
        .collect::<Vec<_>>()
        .into_any()
}

#[component]
pub fn ConditionsEditor(
    value: RwSignal<Value>,
    #[prop(into)] variables: Signal<Vec<ConditionVariable>>,
) -> impl IntoView {
    let vars = StoredValue::new(variables.get_untracked());
    Effect::new(move |_| vars.set_value(variables.get()));
    let ctx = Ctx { value, vars };
    let structure = Memo::new(move |_| value.with(shape));
    view! {
        <div class="monitor-conditions">
            {move || {
                structure.track();
                variables.track();
                render_list(ctx, vec![])
            }}
            <div class="btn-row">
                <button type="button" class="btn btn-outline btn-sm"
                    on:click=move |_| ctx.push(&[], new_condition(&vars.get_value()))>{move || t("conditionAdd")}</button>
                <button type="button" class="btn btn-outline btn-sm"
                    on:click=move |_| ctx.push(&[], json!({"type": "group", "andOr": "and", "children": [new_condition(&vars.get_value())]}))>
                    {move || t("conditionAddGroup")}
                </button>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shape_and_paths() {
        let mut v =
            json!([{"type":"expression"}, {"type":"group","children":[{"type":"expression"}]}]);
        assert_eq!(shape(&v), "[e,g[e]]");
        if let Some(l) = list_at(&mut v, &[1]) {
            l.push(json!({"type":"expression","value":"x"}));
        }
        assert_eq!(shape(&v), "[e,g[e,e]]");
        assert_eq!(
            node_at(&v, &[1], 1).and_then(|n| n.get("value")),
            Some(&json!("x"))
        );
        assert_eq!(operator_caption("num_equals"), "equals");
    }
}
