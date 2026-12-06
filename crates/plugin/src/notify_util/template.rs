//! Liquid rendering with LiquidJS' defaults, as upstream's `renderTemplate` uses them
//! (`strictVariables: false`, `strictFilters: false`): a missing variable, key or index renders as
//! `undefined` (empty), an unknown filter is skipped, and `json` is `JSON.stringify`.
//!
//! liquid copies every looked-up value into its own hash-map based values and fails on a missing
//! key, so the whole template runs inside a root block on a runtime that borrows the template's
//! ordered values instead ([`LaxRuntime`]), and `for` / `tablerow` loops (adapted from liquid-lib
//! 0.26.11 `stdlib/blocks/for_block.rs`, Copyright (c) 2014 cobalt-org, MIT License) do the same for
//! their items. Values print as LiquidJS prints them (arrays joined, objects `[object Object]`), and
//! `size` counts UTF-16 code units like JavaScript's `length`.
#![expect(
    deprecated,
    reason = "liquid's ObjectView/ValueView traits are defined over its deprecated kstring aliases"
)]

use std::collections::HashMap;
use std::io::Write;

use liquid::ObjectView;
use liquid::model::{
    ArrayView, DisplayCow, KString, KStringCow, KStringRef, ScalarCow, State, Value as LValue,
    ValueCow, ValueView,
};
use liquid_core::error::{ResultLiquidExt, ResultLiquidReplaceExt};
use liquid_core::parser::{BlockElement, FilterArguments, ParameterReflection, TryMatchToken};
use liquid_core::runtime::{Interrupt, InterruptRegister, PartialStore, Registers, StackFrame};
use liquid_core::{
    BlockReflection, Expression, Filter, FilterReflection, Language, ParseBlock, ParseFilter,
    Renderable, Runtime, TagBlock, TagTokenIter, Template,
};
use liquid_lib::stdlib::{Range, RangeExpression};
use serde_json::{Value, json};

/// Block wrapped around every template so that top-level lookups go through [`LaxRuntime`] too.
const ROOT: &str = "ruptime_lax";

/// Render `template` with `globals` (a JSON object).
pub(super) fn render(template: &str, globals: Value) -> anyhow::Result<String> {
    let tpl = parse(&format!("{{% {ROOT} %}}{template}{{% end{ROOT} %}}"))?;
    Ok(tpl.render(&Lax::from_json(globals)?)?)
}

/// Parser with the stdlib, the lenient root and `for` blocks, `json`, and (like `strictFilters:
/// false`) pass-through filters for the unknown filter names the template uses.
fn parse(template: &str) -> anyhow::Result<liquid::Template> {
    let build = |unknown: &[String]| {
        let mut b = liquid::ParserBuilder::with_stdlib()
            .block(LaxRoot)
            .block(LaxFor)
            .block(LaxTableRow)
            .filter(SizeFilter)
            .filter(JsonFilter("json"))
            .filter(JsonFilter("jsonify"));
        for name in unknown {
            b = b.filter(Passthrough(name.clone()));
        }
        b.build()
    };
    let is_unknown_filter = |e: &liquid::Error| e.to_string().contains("Unknown filter");
    let parser = build(&[])?;
    match parser.parse(template) {
        Ok(t) => Ok(t),
        Err(e) if is_unknown_filter(&e) => {
            let unknown: Vec<String> = filter_names(template)
                .filter(|n| {
                    parser
                        .parse(&format!("{{{{ x | {n} }}}}"))
                        .is_err_and(|e| is_unknown_filter(&e))
                })
                .collect();
            Ok(build(&unknown)?.parse(template)?)
        }
        Err(e) => Err(e.into()),
    }
}

/// Identifiers after a `|`: candidate filter names (text outside tags only adds unused ones).
fn filter_names(template: &str) -> impl Iterator<Item = String> + '_ {
    template.split('|').skip(1).filter_map(|rest| {
        let name: String = rest
            .trim_start()
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '-')
            .collect();
        Some(name).filter(|n| !n.is_empty())
    })
}

// ---------- lenient lookups ----------

/// Runtime whose lookups borrow (`try_get`) instead of copying, and give `undefined` when nothing
/// is found anywhere along the path.
struct LaxRuntime<'a>(&'a dyn Runtime);

impl Runtime for LaxRuntime<'_> {
    fn partials(&self) -> &dyn PartialStore {
        self.0.partials()
    }
    fn name(&self) -> Option<KStringRef<'_>> {
        self.0.name()
    }
    fn roots(&self) -> std::collections::BTreeSet<KStringCow<'_>> {
        self.0.roots()
    }
    fn try_get(&self, path: &[ScalarCow<'_>]) -> Option<ValueCow<'_>> {
        self.0.try_get(path)
    }
    fn get(&self, path: &[ScalarCow<'_>]) -> liquid_core::Result<ValueCow<'_>> {
        // `.size` of a scalar: JavaScript `length` of a string, `undefined` otherwise (liquid would
        // count UTF-8 bytes of any scalar)
        if let [prefix @ .., last] = path
            && !prefix.is_empty()
            && last.to_kstr().as_str() == "size"
            && let Some(v) = self.0.try_get(prefix)
            && let Some(s) = v.as_scalar()
        {
            return Ok(if v.type_name() == "string" {
                ValueCow::Owned(LValue::scalar(js_len(&s.into_cow_str())))
            } else {
                ValueCow::Borrowed(&UNDEF)
            });
        }
        Ok(self.0.try_get(path).unwrap_or(ValueCow::Borrowed(&UNDEF)))
    }
    fn set_global(&self, name: KString, val: LValue) -> Option<LValue> {
        self.0.set_global(name, val)
    }
    fn set_index(&self, name: KString, val: LValue) -> Option<LValue> {
        self.0.set_index(name, val)
    }
    fn get_index<'a>(&'a self, name: &str) -> Option<ValueCow<'a>> {
        self.0.get_index(name)
    }
    fn registers(&self) -> &Registers {
        self.0.registers()
    }
}

/// The root block: renders the whole template on a [`LaxRuntime`].
#[derive(Clone, Debug)]
struct LaxRoot;

impl BlockReflection for LaxRoot {
    fn start_tag(&self) -> &str {
        ROOT
    }
    fn end_tag(&self) -> &str {
        "endruptime_lax"
    }
    fn description(&self) -> &str {
        ""
    }
}

impl ParseBlock for LaxRoot {
    fn parse(
        &self,
        mut arguments: TagTokenIter<'_>,
        mut tokens: TagBlock<'_, '_>,
        options: &Language,
    ) -> liquid_core::Result<Box<dyn Renderable>> {
        arguments.expect_nothing()?;
        let body = Template::new(tokens.parse_all(options)?);
        tokens.assert_empty();
        Ok(Box::new(LaxBody(body)))
    }
    fn reflection(&self) -> &dyn BlockReflection {
        self
    }
}

#[derive(Debug)]
struct LaxBody(Template);

impl Renderable for LaxBody {
    fn render_to(&self, writer: &mut dyn Write, runtime: &dyn Runtime) -> liquid_core::Result<()> {
        self.0.render_to(writer, &LaxRuntime(runtime))
    }
}

// ---------- for ----------

/// `for` as LiquidJS runs it: items are borrowed (so they keep their key order and stay lenient),
/// an object gives `[key, value]` pairs, a non-empty string one item, `offset` then `limit` then
/// `reversed` apply, and there is no `forloop.parentloop`.
#[derive(Clone, Debug)]
struct LaxFor;

impl BlockReflection for LaxFor {
    fn start_tag(&self) -> &str {
        "for"
    }
    fn end_tag(&self) -> &str {
        "endfor"
    }
    fn description(&self) -> &str {
        ""
    }
}

#[derive(Debug)]
struct For {
    var_name: KString,
    range: RangeExpression,
    limit: Option<Expression>,
    offset: Option<Expression>,
    reversed: bool,
    item_template: Template,
    else_template: Option<Template>,
}

impl ParseBlock for LaxFor {
    fn parse(
        &self,
        mut arguments: TagTokenIter<'_>,
        mut tokens: TagBlock<'_, '_>,
        options: &Language,
    ) -> liquid_core::Result<Box<dyn Renderable>> {
        let var_name = arguments
            .expect_next("Identifier expected.")?
            .expect_identifier()
            .into_result()?;
        arguments
            .expect_next("\"in\" expected.")?
            .expect_str("in")
            .into_result_custom_msg("\"in\" expected.")?;
        let range = arguments.expect_next("Array or range expected.")?;
        let range = match range.expect_value() {
            TryMatchToken::Matches(array) => RangeExpression::Array(array),
            TryMatchToken::Fails(range) => match range.expect_range() {
                TryMatchToken::Matches((start, stop)) => RangeExpression::Counted(start, stop),
                TryMatchToken::Fails(range) => return range.raise_error().into_err(),
            },
        };
        let (mut limit, mut offset, mut reversed) = (None, None, false);
        while let Some(token) = arguments.next() {
            match token.as_str() {
                "limit" => limit = Some(parse_attr(&mut arguments)?),
                "offset" => offset = Some(parse_attr(&mut arguments)?),
                "reversed" => reversed = true,
                _ => {
                    return token
                        .raise_custom_error("\"limit\", \"offset\" or \"reversed\" expected.")
                        .into_err();
                }
            }
        }
        arguments.expect_nothing()?;

        let mut item_template = Vec::new();
        let mut else_template = None;
        while let Some(element) = tokens.next()? {
            match element {
                BlockElement::Tag(mut tag) => match tag.name() {
                    "else" => {
                        tag.tokens().expect_nothing()?;
                        else_template = Some(Template::new(tokens.parse_all(options)?));
                        break;
                    }
                    _ => item_template.push(tag.parse(&mut tokens, options)?),
                },
                element => item_template.push(element.parse(&mut tokens, options)?),
            }
        }
        tokens.assert_empty();
        Ok(Box::new(For {
            var_name: KString::from_ref(var_name),
            range,
            limit,
            offset,
            reversed,
            item_template: Template::new(item_template),
            else_template,
        }))
    }
    fn reflection(&self) -> &dyn BlockReflection {
        self
    }
}

fn parse_attr(arguments: &mut TagTokenIter<'_>) -> liquid_core::Result<Expression> {
    arguments
        .expect_next("\":\" expected.")?
        .expect_str(":")
        .into_result_custom_msg("\":\" expected.")?;
    arguments
        .expect_next("Value expected.")?
        .expect_value()
        .into_result()
}

/// A whole-number attribute (`limit: 2`); negative counts as 0.
fn attr(e: &Expression, runtime: &dyn Runtime) -> liquid_core::Result<usize> {
    let v = e.evaluate(runtime)?;
    let n = v.as_scalar().and_then(|s| s.to_integer()).ok_or_else(|| {
        liquid_core::Error::with_msg(format!("Expected whole number, found `{}`", v.type_name()))
    })?;
    Ok(usize::try_from(n).unwrap_or(0))
}

impl For {
    fn trace(&self) -> String {
        format!("{{% for {} in {} %}}", self.var_name, self.range)
    }
}

/// A loop item: borrowed from the collection, an object's `[key, value]` pair, or a counted number.
enum Item<'a> {
    View(&'a dyn ValueView),
    Pair(Pair<'a>),
    Owned(LValue),
}

impl Item<'_> {
    fn view(&self) -> &dyn ValueView {
        match self {
            Item::View(v) => *v,
            Item::Pair(p) => p,
            Item::Owned(v) => v,
        }
    }
}

/// LiquidJS `toEnumerable`.
fn enumerate(v: &dyn ValueView) -> Vec<Item<'_>> {
    if let Some(a) = v.as_array() {
        a.values().map(Item::View).collect()
    } else if let Some(o) = v.as_object() {
        o.iter()
            .map(|(k, value)| {
                Item::Pair(Pair {
                    key: LValue::scalar(k.into_owned()),
                    value,
                })
            })
            .collect()
    } else if v.type_name() == "string" && !v.to_kstr().is_empty() {
        vec![Item::View(v)]
    } else {
        Vec::new()
    }
}

impl Renderable for For {
    fn render_to(&self, writer: &mut dyn Write, runtime: &dyn Runtime) -> liquid_core::Result<()> {
        let range = self
            .range
            .evaluate(runtime)
            .trace_with(|| self.trace().into())?;
        let mut items = match &range {
            Range::Array(v) => enumerate(v.as_view()),
            Range::Counted(start, stop) => (*start..=*stop)
                .map(|i| Item::Owned(LValue::scalar(i)))
                .collect(),
        };
        if let Some(e) = &self.offset {
            let n = attr(e, runtime)?.min(items.len());
            items.drain(..n);
        }
        if let Some(e) = &self.limit {
            items.truncate(attr(e, runtime)?);
        }
        if self.reversed {
            items.reverse();
        }
        if items.is_empty() {
            if let Some(t) = &self.else_template {
                t.render_to(writer, runtime)
                    .trace("{% else %}")
                    .trace_with(|| self.trace().into())?;
            }
            return Ok(());
        }
        let length = items.len() as i64;
        for (i, item) in items.iter().enumerate() {
            let i = i as i64;
            let forloop = Forloop {
                length,
                index0: i,
                index: i + 1,
                rindex0: length - i - 1,
                rindex: length - i,
                first: i == 0,
                last: i == length - 1,
            };
            let mut root = HashMap::<KStringRef<'_>, &dyn ValueView>::new();
            root.insert("forloop".into(), &forloop);
            root.insert(self.var_name.as_ref(), item.view());
            let scope = StackFrame::new(runtime, &root);
            self.item_template
                .render_to(writer, &LaxRuntime(&scope))
                .trace_with(|| self.trace().into())?;
            // `continue` needs nothing more at the end of the body; `break` ends the loop
            let interrupt = scope.registers().get_mut::<InterruptRegister>().reset();
            if let Some(Interrupt::Break) = interrupt {
                break;
            }
        }
        Ok(())
    }
}

#[derive(Debug, liquid::ValueView, liquid::ObjectView)]
struct Forloop {
    length: i64,
    index0: i64,
    index: i64,
    rindex0: i64,
    rindex: i64,
    first: bool,
    last: bool,
}

/// An object entry as a loop item: `[key, value]` with the value borrowed.
#[derive(Debug)]
struct Pair<'a> {
    key: LValue,
    value: &'a dyn ValueView,
}

impl ValueView for Pair<'_> {
    fn as_debug(&self) -> &dyn std::fmt::Debug {
        self
    }
    fn render(&self) -> DisplayCow<'_> {
        DisplayCow::Owned(Box::new(js_string(self)))
    }
    fn source(&self) -> DisplayCow<'_> {
        DisplayCow::Owned(Box::new(self.to_value().source().to_string()))
    }
    fn type_name(&self) -> &'static str {
        "array"
    }
    fn query_state(&self, state: State) -> bool {
        state == State::Truthy
    }
    fn to_kstr(&self) -> KStringCow<'_> {
        KStringCow::from_string(js_string(self))
    }
    fn to_value(&self) -> LValue {
        LValue::Array(vec![self.key.clone(), self.value.to_value()])
    }
    fn as_array(&self) -> Option<&dyn ArrayView> {
        Some(self)
    }
}

impl ArrayView for Pair<'_> {
    fn as_value(&self) -> &dyn ValueView {
        self
    }
    fn size(&self) -> i64 {
        2
    }
    fn values<'k>(&'k self) -> Box<dyn Iterator<Item = &'k dyn ValueView> + 'k> {
        Box::new([&self.key as &dyn ValueView, self.value].into_iter())
    }
    fn contains_key(&self, index: i64) -> bool {
        (-2..2).contains(&index)
    }
    fn get(&self, index: i64) -> Option<&dyn ValueView> {
        match index {
            0 | -2 => Some(&self.key),
            1 | -1 => Some(self.value),
            _ => None,
        }
    }
    fn first(&self) -> Option<&dyn ValueView> {
        Some(&self.key)
    }
    fn last(&self) -> Option<&dyn ValueView> {
        Some(self.value)
    }
}

/// LiquidJS `{% tablerow %}`: rows of `cols` cells (default: all in one row), lenient items like
/// [`LaxFor`], `offset` / `limit` as a slice, and a `tablerowloop` object.
#[derive(Clone, Debug)]
struct LaxTableRow;

impl BlockReflection for LaxTableRow {
    fn start_tag(&self) -> &str {
        "tablerow"
    }
    fn end_tag(&self) -> &str {
        "endtablerow"
    }
    fn description(&self) -> &str {
        ""
    }
}

#[derive(Debug)]
struct TableRow {
    var_name: KString,
    range: RangeExpression,
    cols: Option<Expression>,
    limit: Option<Expression>,
    offset: Option<Expression>,
    item_template: Template,
}

impl ParseBlock for LaxTableRow {
    fn parse(
        &self,
        mut arguments: TagTokenIter<'_>,
        mut tokens: TagBlock<'_, '_>,
        options: &Language,
    ) -> liquid_core::Result<Box<dyn Renderable>> {
        let var_name = arguments
            .expect_next("Identifier expected.")?
            .expect_identifier()
            .into_result()?;
        arguments
            .expect_next("\"in\" expected.")?
            .expect_str("in")
            .into_result_custom_msg("\"in\" expected.")?;
        let range = arguments.expect_next("Array or range expected.")?;
        let range = match range.expect_value() {
            TryMatchToken::Matches(array) => RangeExpression::Array(array),
            TryMatchToken::Fails(range) => match range.expect_range() {
                TryMatchToken::Matches((start, stop)) => RangeExpression::Counted(start, stop),
                TryMatchToken::Fails(range) => return range.raise_error().into_err(),
            },
        };
        let (mut cols, mut limit, mut offset) = (None, None, None);
        while let Some(token) = arguments.next() {
            match token.as_str() {
                "cols" => cols = Some(parse_attr(&mut arguments)?),
                "limit" => limit = Some(parse_attr(&mut arguments)?),
                "offset" => offset = Some(parse_attr(&mut arguments)?),
                _ => {
                    return token
                        .raise_custom_error("\"cols\", \"limit\" or \"offset\" expected.")
                        .into_err();
                }
            }
        }
        arguments.expect_nothing()?;
        let item_template = Template::new(tokens.parse_all(options)?);
        tokens.assert_empty();
        Ok(Box::new(TableRow {
            var_name: KString::from_ref(var_name),
            range,
            cols,
            limit,
            offset,
            item_template,
        }))
    }
    fn reflection(&self) -> &dyn BlockReflection {
        self
    }
}

impl Renderable for TableRow {
    fn render_to(&self, writer: &mut dyn Write, runtime: &dyn Runtime) -> liquid_core::Result<()> {
        let trace = || format!("{{% tablerow {} in {} %}}", self.var_name, self.range);
        let range = self.range.evaluate(runtime).trace_with(|| trace().into())?;
        let mut items = match &range {
            Range::Array(v) => enumerate(v.as_view()),
            Range::Counted(start, stop) => (*start..=*stop)
                .map(|i| Item::Owned(LValue::scalar(i)))
                .collect(),
        };
        if let Some(e) = &self.offset {
            let n = attr(e, runtime)?.min(items.len());
            items.drain(..n);
        }
        if let Some(e) = &self.limit {
            items.truncate(attr(e, runtime)?);
        }
        let length = items.len();
        let cols = match &self.cols {
            Some(e) => attr(e, runtime)?,
            None => 0,
        };
        let cols = if cols == 0 { length } else { cols };
        for (i, item) in items.iter().enumerate() {
            let (row, col0) = (i / cols + 1, i % cols);
            let loop_vars = Tablerowloop {
                length: length as i64,
                cols: cols as i64,
                index0: i as i64,
                index: i as i64 + 1,
                rindex0: (length - i - 1) as i64,
                rindex: (length - i) as i64,
                first: i == 0,
                last: i == length - 1,
                row: row as i64,
                col0: col0 as i64,
                col: col0 as i64 + 1,
                col_first: col0 == 0,
                col_last: col0 + 1 == cols,
            };
            if col0 == 0 {
                if row != 1 {
                    write!(writer, "</tr>").replace("Failed to render")?;
                }
                write!(writer, "<tr class=\"row{row}\">").replace("Failed to render")?;
            }
            write!(writer, "<td class=\"col{}\">", col0 + 1).replace("Failed to render")?;
            let mut root = HashMap::<KStringRef<'_>, &dyn ValueView>::new();
            root.insert("tablerowloop".into(), &loop_vars);
            root.insert(self.var_name.as_ref(), item.view());
            let scope = StackFrame::new(runtime, &root);
            self.item_template
                .render_to(writer, &LaxRuntime(&scope))
                .trace_with(|| trace().into())?;
            write!(writer, "</td>").replace("Failed to render")?;
        }
        if length > 0 {
            write!(writer, "</tr>").replace("Failed to render")?;
        }
        Ok(())
    }
}

#[derive(Debug, liquid::ValueView, liquid::ObjectView)]
struct Tablerowloop {
    length: i64,
    cols: i64,
    index0: i64,
    index: i64,
    rindex0: i64,
    rindex: i64,
    first: bool,
    last: bool,
    row: i64,
    col0: i64,
    col: i64,
    col_first: bool,
    col_last: bool,
}

/// LiquidJS `stringify`: arrays joined without separator, objects `[object Object]`, nil empty.
fn js_string(v: &dyn ValueView) -> String {
    if let Some(a) = v.as_array() {
        a.values().map(js_string).collect()
    } else if v.as_object().is_some() {
        "[object Object]".into()
    } else if v.is_nil() {
        String::new()
    } else {
        v.render().to_string()
    }
}

/// JavaScript `string.length`: UTF-16 code units.
fn js_len(s: &str) -> i64 {
    s.encode_utf16().count() as i64
}

// ---------- template values ----------

/// The template's values, in their JSON key order, with `undefined` apart from `null`.
#[derive(Debug)]
enum Lax {
    /// A missing variable, key or index (only ever [`UNDEF`]).
    Undef,
    Nil,
    Val(LValue),
    Arr(Vec<Lax>),
    Obj(Vec<(KString, Lax)>),
}

static UNDEF: Lax = Lax::Undef;

impl Lax {
    fn from_json(v: Value) -> anyhow::Result<Lax> {
        Ok(match v {
            Value::Null => Lax::Nil,
            Value::Array(a) => Lax::Arr(
                a.into_iter()
                    .map(Lax::from_json)
                    .collect::<anyhow::Result<_>>()?,
            ),
            Value::Object(m) => Lax::Obj(
                m.into_iter()
                    .map(|(k, v)| Ok((KString::from(k), Lax::from_json(v)?)))
                    .collect::<anyhow::Result<_>>()?,
            ),
            // JSON has one number type: 1.0 is the integer 1, as in JavaScript
            Value::Number(n) => match n.as_f64() {
                Some(f) if !n.is_i64() && f.fract() == 0.0 && f.abs() < 9_007_199_254_740_992.0 => {
                    Lax::Val(LValue::scalar(f as i64))
                }
                _ => Lax::Val(liquid::model::to_value(&n)?),
            },
            other => Lax::Val(liquid::model::to_value(&other)?),
        })
    }
    fn entries(&self) -> &[(KString, Lax)] {
        match self {
            Lax::Obj(o) => o,
            _ => &[],
        }
    }
    fn items(&self) -> &[Lax] {
        match self {
            Lax::Arr(a) => a,
            _ => &[],
        }
    }
}

impl ValueView for Lax {
    fn as_debug(&self) -> &dyn std::fmt::Debug {
        self
    }
    fn render(&self) -> DisplayCow<'_> {
        match self {
            Lax::Val(v) => v.render(),
            _ => DisplayCow::Owned(Box::new(js_string(self))),
        }
    }
    fn source(&self) -> DisplayCow<'_> {
        match self {
            Lax::Val(v) => v.source(),
            _ => DisplayCow::Owned(Box::new(self.to_value().source().to_string())),
        }
    }
    fn type_name(&self) -> &'static str {
        match self {
            Lax::Undef | Lax::Nil => "nil",
            Lax::Val(v) => v.type_name(),
            Lax::Arr(_) => "array",
            Lax::Obj(_) => "object",
        }
    }
    fn query_state(&self, state: State) -> bool {
        match self {
            Lax::Undef | Lax::Nil => LValue::Nil.query_state(state),
            Lax::Val(v) => v.query_state(state),
            Lax::Arr(_) | Lax::Obj(_) => match state {
                State::Truthy => true,
                State::DefaultValue | State::Empty | State::Blank => {
                    self.items().is_empty() && self.entries().is_empty()
                }
            },
        }
    }
    fn to_kstr(&self) -> KStringCow<'_> {
        match self {
            Lax::Val(v) => v.to_kstr(),
            _ => KStringCow::from_string(js_string(self)),
        }
    }
    fn to_value(&self) -> LValue {
        match self {
            Lax::Undef | Lax::Nil => LValue::Nil,
            Lax::Val(v) => v.clone(),
            Lax::Arr(a) => LValue::Array(a.iter().map(ValueView::to_value).collect()),
            Lax::Obj(o) => {
                LValue::Object(o.iter().map(|(k, v)| (k.clone(), v.to_value())).collect())
            }
        }
    }
    fn as_scalar(&self) -> Option<ScalarCow<'_>> {
        match self {
            Lax::Val(v) => v.as_scalar(),
            _ => None,
        }
    }
    fn as_array(&self) -> Option<&dyn ArrayView> {
        match self {
            Lax::Arr(_) => Some(self),
            _ => None,
        }
    }
    fn as_object(&self) -> Option<&dyn ObjectView> {
        match self {
            Lax::Obj(_) => Some(self),
            _ => None,
        }
    }
    fn is_nil(&self) -> bool {
        match self {
            Lax::Undef | Lax::Nil => true,
            Lax::Val(v) => v.is_nil(),
            Lax::Arr(_) | Lax::Obj(_) => false,
        }
    }
}

impl ArrayView for Lax {
    fn as_value(&self) -> &dyn ValueView {
        self
    }
    fn size(&self) -> i64 {
        self.items().len() as i64
    }
    fn values<'k>(&'k self) -> Box<dyn Iterator<Item = &'k dyn ValueView> + 'k> {
        Box::new(self.items().iter().map(|v| v as &dyn ValueView))
    }
    fn contains_key(&self, index: i64) -> bool {
        ArrayView::get(self, index).is_some()
    }
    fn get(&self, index: i64) -> Option<&dyn ValueView> {
        let items = self.items();
        // negative indexes count from the end
        let i = if index < 0 {
            index + items.len() as i64
        } else {
            index
        };
        let item = usize::try_from(i).ok().and_then(|i| items.get(i))?;
        Some(item)
    }
    fn first(&self) -> Option<&dyn ValueView> {
        ArrayView::get(self, 0)
    }
    fn last(&self) -> Option<&dyn ValueView> {
        ArrayView::get(self, -1)
    }
}

impl ObjectView for Lax {
    fn as_value(&self) -> &dyn ValueView {
        self
    }
    fn size(&self) -> i64 {
        self.entries().len() as i64
    }
    fn keys<'k>(&'k self) -> Box<dyn Iterator<Item = KStringCow<'k>> + 'k> {
        Box::new(self.entries().iter().map(|(k, _)| k.as_ref().into()))
    }
    fn values<'k>(&'k self) -> Box<dyn Iterator<Item = &'k dyn ValueView> + 'k> {
        Box::new(self.entries().iter().map(|(_, v)| v as &dyn ValueView))
    }
    fn iter<'k>(&'k self) -> Box<dyn Iterator<Item = (KStringCow<'k>, &'k dyn ValueView)> + 'k> {
        Box::new(
            self.entries()
                .iter()
                .map(|(k, v)| (k.as_ref().into(), v as &dyn ValueView)),
        )
    }
    fn contains_key(&self, index: &str) -> bool {
        self.entries().iter().any(|(k, _)| k.as_str() == index)
    }
    fn get<'s>(&'s self, index: &str) -> Option<&'s dyn ValueView> {
        let (_, v) = self.entries().iter().find(|(k, _)| k.as_str() == index)?;
        Some(v)
    }
}

// ---------- filters ----------

/// LiquidJS `json` filter: `JSON.stringify(value, null, space)`.
/// shortcut: an object copied by `assign` / `capture` (liquid stores those as hash maps) comes out
/// in hash order; template values keep their key order.
#[derive(Clone, Debug)]
struct JsonFilter(&'static str);

#[derive(Debug)]
struct Json(Option<Expression>);

impl std::fmt::Display for Json {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("json")
    }
}

impl FilterReflection for JsonFilter {
    fn name(&self) -> &str {
        self.0
    }
    fn description(&self) -> &str {
        "JSON.stringify(value, null, space)"
    }
    fn positional_parameters(&self) -> &'static [ParameterReflection] {
        &[]
    }
    fn keyword_parameters(&self) -> &'static [ParameterReflection] {
        &[]
    }
}

impl ParseFilter for JsonFilter {
    fn parse(&self, mut args: FilterArguments<'_>) -> liquid_core::Result<Box<dyn Filter>> {
        // further arguments are ignored, as in JavaScript
        Ok(Box::new(Json(args.positional.next())))
    }
    fn reflection(&self) -> &dyn FilterReflection {
        self
    }
}

impl Filter for Json {
    fn evaluate(
        &self,
        input: &dyn ValueView,
        runtime: &dyn Runtime,
    ) -> liquid_core::Result<LValue> {
        // JSON.stringify(undefined) is undefined, which renders empty
        if std::ptr::addr_eq(input as *const dyn ValueView, &UNDEF as *const Lax) {
            return Ok(LValue::Nil);
        }
        let space = match &self.0 {
            Some(e) => e.evaluate(runtime)?.into_owned(),
            None => LValue::Nil,
        };
        // a number gives that many spaces (at most 10), a string its first 10 chars
        let indent: String = match space.as_scalar() {
            Some(s) if space.type_name() == "string" => s.into_cow_str().chars().take(10).collect(),
            Some(s) => " ".repeat(s.to_float().map_or(0, |f| f.clamp(0.0, 10.0) as usize)),
            None => String::new(),
        };
        let v = view_to_json(input);
        let out = if indent.is_empty() {
            v.to_string()
        } else {
            let mut buf = Vec::new();
            let fmt = serde_json::ser::PrettyFormatter::with_indent(indent.as_bytes());
            serde::Serialize::serialize(
                &v,
                &mut serde_json::Serializer::with_formatter(&mut buf, fmt),
            )
            .map_err(|e| liquid_core::Error::with_msg(e.to_string()))?;
            String::from_utf8_lossy(&buf).into_owned()
        };
        Ok(LValue::scalar(out))
    }
}

/// A liquid value as JSON in its key order, numbers printed like JavaScript (`1.0` is `1`).
fn view_to_json(v: &dyn ValueView) -> Value {
    if let Some(s) = v.as_scalar() {
        if let Some(f) = s.to_float().filter(|f| {
            v.type_name() != "string" && f.fract() == 0.0 && f.abs() < 9_007_199_254_740_992.0
        }) {
            return json!(f as i64);
        }
        serde_json::to_value(&s).unwrap_or(Value::Null)
    } else if let Some(a) = v.as_array() {
        Value::Array(a.values().map(view_to_json).collect())
    } else if let Some(o) = v.as_object() {
        Value::Object(
            o.iter()
                .map(|(k, v)| (k.as_str().to_owned(), view_to_json(v)))
                .collect(),
        )
    } else {
        Value::Null
    }
}

/// A filter LiquidJS would skip (`strictFilters: false`): passes its input through.
#[derive(Clone, Debug)]
struct Passthrough(String);

impl std::fmt::Display for Passthrough {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl FilterReflection for Passthrough {
    fn name(&self) -> &str {
        &self.0
    }
    fn description(&self) -> &str {
        "unknown filter, skipped"
    }
    fn positional_parameters(&self) -> &'static [ParameterReflection] {
        &[]
    }
    fn keyword_parameters(&self) -> &'static [ParameterReflection] {
        &[]
    }
}

impl ParseFilter for Passthrough {
    fn parse(&self, _args: FilterArguments<'_>) -> liquid_core::Result<Box<dyn Filter>> {
        Ok(Box::new(self.clone()))
    }
    fn reflection(&self) -> &dyn FilterReflection {
        self
    }
}

impl Filter for Passthrough {
    fn evaluate(
        &self,
        input: &dyn ValueView,
        _runtime: &dyn Runtime,
    ) -> liquid_core::Result<LValue> {
        Ok(input.to_value())
    }
}

/// LiquidJS `size`: `(v && v.length) || 0`, i.e. a string's UTF-16 length, an array's length, else 0.
#[derive(Clone, Debug)]
struct SizeFilter;

impl std::fmt::Display for SizeFilter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("size")
    }
}

impl FilterReflection for SizeFilter {
    fn name(&self) -> &str {
        "size"
    }
    fn description(&self) -> &str {
        "(v && v.length) || 0"
    }
    fn positional_parameters(&self) -> &'static [ParameterReflection] {
        &[]
    }
    fn keyword_parameters(&self) -> &'static [ParameterReflection] {
        &[]
    }
}

impl ParseFilter for SizeFilter {
    fn parse(&self, _args: FilterArguments<'_>) -> liquid_core::Result<Box<dyn Filter>> {
        Ok(Box::new(self.clone()))
    }
    fn reflection(&self) -> &dyn FilterReflection {
        self
    }
}

impl Filter for SizeFilter {
    fn evaluate(
        &self,
        input: &dyn ValueView,
        _runtime: &dyn Runtime,
    ) -> liquid_core::Result<LValue> {
        let n = match (input.as_array(), input.as_scalar()) {
            (Some(a), _) => a.size(),
            (None, Some(s)) if input.type_name() == "string" => js_len(&s.into_cow_str()),
            _ => 0,
        };
        Ok(LValue::scalar(n))
    }
}
