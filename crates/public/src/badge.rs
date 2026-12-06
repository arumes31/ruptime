//! Shields-style SVG badges: a port of badge-maker 3.3.1 (CC0, badges/shields), which upstream uses.
//! Supported: styles flat, flat-square, plastic, for-the-badge, social; colors as badge-maker named colors and
//! aliases, hex with or without `#`, CSS named colors and `rgb()/rgba()` with comma-separated integers.
//! Not ported (unused by upstream's routes): logos, links, `hsl()` colors and space-separated or percent `rgb()`
//! syntax (those colors count as invalid, so the style's default color is used).
use std::sync::LazyLock;

const FONT_FAMILY: &str = r#"font-family="Verdana,Geneva,DejaVu Sans,sans-serif""#;
const STYLES: &str = "plastic,flat,flat-square,for-the-badge,social";

pub struct Badge<'a> {
    pub label: &'a str,
    pub message: &'a str,
    pub color: Option<&'a str>,
    pub label_color: Option<&'a str>,
    pub style: &'a str,
}

/// Render a badge. `Err` carries badge-maker's validation message (unknown style).
pub fn make_badge(b: &Badge) -> Result<String, String> {
    let label = b.label.trim();
    let message = b.message.trim();
    let color = b.color.and_then(to_svg_color);
    let label_color = b.label_color.and_then(to_svg_color);
    let svg = match b.style {
        "flat" => classic(Classic::Flat, label, message, color, label_color),
        "flat-square" => classic(Classic::FlatSquare, label, message, color, label_color),
        "plastic" => classic(Classic::Plastic, label, message, color, label_color),
        "social" => social(label, message),
        "for-the-badge" => for_the_badge(label, message, color, label_color),
        _ => return Err(format!("Field `style` must be one of ({STYLES})")),
    };
    Ok(strip_xml_whitespace(&svg))
}

// ---------- text measurement (anafanafo 2.0.0 tables + char-width-table-consumer) ----------

#[derive(Clone, Copy)]
enum Font {
    Verdana11,
    Verdana10,
    Verdana10Bold,
    Helvetica11Bold,
}

type Table = Vec<(u32, u32, f64)>;

static TABLES: LazyLock<[Table; 4]> = LazyLock::new(|| {
    // Embedded data checked by a unit test; an unparsable table would only make widths fall back to 0.
    let parse = |s: &str| serde_json::from_str::<Table>(s).unwrap_or_default();
    [
        parse(include_str!("../data/verdana-11px-normal.json")),
        parse(include_str!("../data/verdana-10px-normal.json")),
        parse(include_str!("../data/verdana-10px-bold.json")),
        parse(include_str!("../data/helvetica-11px-bold.json")),
    ]
});

fn char_width(table: &Table, c: u32) -> Option<f64> {
    if c <= 31 || c == 127 {
        return Some(0.0);
    }
    let i = table.partition_point(|&(lower, _, _)| lower <= c);
    let &(lower, upper, w) = table.get(i.checked_sub(1)?)?;
    (lower <= c && c <= upper).then_some(w)
}

fn width_of(s: &str, font: Font) -> f64 {
    let table = &TABLES[font as usize];
    let em = char_width(table, 'm' as u32).unwrap_or(0.0);
    s.chars()
        .map(|c| char_width(table, c as u32).unwrap_or(em))
        .sum()
}

/// `roundUpToOdd(width | 0)`: odd widths increase the chance of pixel grid alignment.
fn preferred_width(s: &str, font: Font) -> f64 {
    let w = width_of(s, font).trunc();
    if w % 2.0 == 0.0 { w + 1.0 } else { w }
}

// ---------- colors ----------

const NAMED: [(&str, &str); 9] = [
    ("brightgreen", "#4c1"),
    ("green", "#97ca00"),
    ("yellow", "#dfb317"),
    ("yellowgreen", "#a4a61d"),
    ("orange", "#fe7d37"),
    ("red", "#e05d44"),
    ("blue", "#007ec6"),
    ("grey", "#555"),
    ("lightgrey", "#9f9f9f"),
];
const ALIASES: [(&str, &str); 7] = [
    ("gray", "grey"),
    ("lightgray", "lightgrey"),
    ("critical", "red"),
    ("important", "orange"),
    ("success", "brightgreen"),
    ("informational", "blue"),
    ("inactive", "lightgrey"),
];

fn named(name: &str) -> Option<&'static str> {
    NAMED.iter().find(|(n, _)| *n == name).map(|(_, c)| *c)
}

/// badge-maker `toSvgColor`: `None` for invalid colors (the renderer then uses its default).
fn to_svg_color(color: &str) -> Option<String> {
    if let Some(c) = named(color) {
        return Some(c.into());
    }
    if let Some((_, orig)) = ALIASES.iter().find(|(a, _)| *a == color) {
        return named(orig).map(Into::into);
    }
    let is_hex = matches!(color.len(), 3 | 6) && color.chars().all(|c| c.is_ascii_hexdigit());
    if is_hex {
        return Some(format!("#{}", color.to_lowercase()));
    }
    css_rgb(color.trim()).map(|_| color.to_lowercase())
}

/// css-color-converter `fromString` (subset, see module docs) -> rgb.
fn css_rgb(s: &str) -> Option<[f64; 3]> {
    if let Some((_, v)) = CSS_NAMED.iter().find(|(n, _)| *n == s) {
        return Some([
            (v >> 16) as f64,
            ((v >> 8) & 0xff) as f64,
            (v & 0xff) as f64,
        ]);
    }
    if let Some(h) = s.strip_prefix('#') {
        if !h.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let n = match h.len() {
            3 | 4 => 1,
            6 | 8 => 2,
            _ => return None,
        };
        let channel = |i: usize| -> Option<f64> {
            let v = u8::from_str_radix(h.get(i * n..i * n + n)?, 16).ok()?;
            Some(if n == 1 {
                f64::from(v) * 17.0
            } else {
                f64::from(v)
            })
        };
        return Some([channel(0)?, channel(1)?, channel(2)?]);
    }
    let inner = s
        .strip_prefix("rgba(")
        .or_else(|| s.strip_prefix("rgb("))?
        .strip_suffix(')')?;
    let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
    if !(3..=4).contains(&parts.len()) {
        return None;
    }
    let mut rgb = [0.0; 3];
    for (slot, p) in rgb.iter_mut().zip(&parts) {
        if p.is_empty() || !p.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        *slot = p.parse().ok()?;
    }
    // Alpha as css-color-converter accepts it: 0 | 1 | 0?.digits | digits%.
    if let Some(a) = parts.get(3) {
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        let ok = matches!(*a, "0" | "1")
            || a.strip_prefix("0.")
                .or_else(|| a.strip_prefix('.'))
                .is_some_and(digits)
            || a.strip_suffix('%').is_some_and(digits);
        if !ok {
            return None;
        }
    }
    Some(rgb)
}

fn brightness(color: &str) -> f64 {
    css_rgb(color).map_or(0.0, |[r, g, b]| {
        ((r * 299.0 + g * 587.0 + b * 114.0) / 255000.0 * 100.0).round() / 100.0
    })
}

/// (text color, shadow color)
fn colors_for_background(color: &str) -> (&'static str, &'static str) {
    if brightness(color) <= 0.69 {
        ("#fff", "#010101")
    } else {
        ("#333", "#ccc")
    }
}

// ---------- rendering ----------

pub fn escape_xml(s: &str) -> String {
    // Characters XML 1.0 cannot represent would make the SVG unparsable; badge-maker keeps them, we drop them.
    let valid = |c: &char| matches!(*c, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..);
    let s: String = s.chars().filter(valid).collect();
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// badge-maker `stripXmlWhitespace`: drops whitespace after `>` and `<`, then trims.
fn strip_xml_whitespace(xml: &str) -> String {
    let mut out = String::with_capacity(xml.len());
    let mut skip_ws = false;
    for c in xml.chars() {
        if skip_ws && c.is_whitespace() {
            continue;
        }
        skip_ws = c == '>' || c == '<';
        out.push(c);
    }
    out.trim().to_string()
}

/// JavaScript `Number#toString` for the numbers badges and metrics print.
pub fn js_num(v: f64) -> String {
    if v.is_infinite() {
        return if v > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    if v != 0.0 && v.is_finite() && (v.abs() < 1e-6 || v.abs() >= 1e21) {
        let s = format!("{v:e}");
        // Rust prints `1e21`, JavaScript `1e+21`.
        return if s.contains("e-") {
            s
        } else {
            s.replace('e', "e+")
        };
    }
    format!("{v}")
}

fn accessible_text(label: &str, message: &str) -> String {
    if label.is_empty() {
        message.to_string()
    } else {
        format!("{label}: {message}")
    }
}

fn render_badge(
    left_width: f64,
    right_width: f64,
    height: f64,
    label: &str,
    message: &str,
    main: &str,
) -> String {
    let width = js_num(left_width + right_width);
    let text = escape_xml(&accessible_text(label, message));
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{width}" height="{height}" role="img" aria-label="{text}"><title>{text}</title>{main}</svg>"#
    )
}

#[derive(Clone, Copy)]
enum Classic {
    Flat,
    FlatSquare,
    Plastic,
}

/// Returns (rendered text, width).
fn render_text(
    left_margin: f64,
    content: &str,
    vertical_margin: f64,
    shadow: bool,
    color: &str,
) -> (String, f64) {
    if content.is_empty() {
        return (String::new(), 0.0);
    }
    let text_length = preferred_width(content, Font::Verdana11);
    let escaped = escape_xml(content);
    let out_len = js_num(10.0 * text_length);
    let x = js_num(10.0 * (left_margin + 0.5 * text_length + 5.0));
    let (text_color, shadow_color) = colors_for_background(color);
    let mut out = String::new();
    if shadow {
        out += &format!(
            r#"<text aria-hidden="true" x="{x}" y="{}" fill="{shadow_color}" fill-opacity=".3" transform="scale(.1)" textLength="{out_len}">{escaped}</text>"#,
            js_num(150.0 + vertical_margin)
        );
    }
    out += &format!(
        r#"<text x="{x}" y="{}" transform="scale(.1)" fill="{text_color}" textLength="{out_len}">{escaped}</text>"#,
        js_num(140.0 + vertical_margin)
    );
    (out, text_length)
}

fn classic(
    style: Classic,
    label: &str,
    message: &str,
    color: Option<String>,
    label_color: Option<String>,
) -> String {
    let (height, vertical_margin, shadow) = match style {
        Classic::Plastic => (18.0, -10.0, true),
        Classic::Flat => (20.0, 0.0, true),
        Classic::FlatSquare => (20.0, 0.0, false),
    };
    let color = escape_xml(color.as_deref().unwrap_or("#4c1"));
    let has_label = !label.is_empty() || label_color.is_some();
    let label_color = if has_label {
        escape_xml(label_color.as_deref().unwrap_or("#555"))
    } else {
        color.clone()
    };

    let (rendered_label, label_width) =
        render_text(1.0, label, vertical_margin, shadow, &label_color);
    let left_width = if has_label { label_width + 10.0 } else { 0.0 };
    let mut message_margin = left_width - if message.is_empty() { 0.0 } else { 1.0 };
    if !has_label {
        message_margin += 1.0;
    }
    let (rendered_message, message_width) =
        render_text(message_margin, message, vertical_margin, shadow, &color);
    let right_width = message_width + 10.0;
    let (w, lw, rw, h) = (
        js_num(left_width + right_width),
        js_num(left_width),
        js_num(right_width),
        js_num(height),
    );

    let rects = format!(
        r#"<rect width="{lw}" height="{h}" fill="{label_color}"/><rect x="{lw}" width="{rw}" height="{h}" fill="{color}"/>"#
    );
    let background = match style {
        Classic::Plastic => format!(
            r##"<linearGradient id="s" x2="0" y2="100%"><stop offset="0"  stop-color="#fff" stop-opacity=".7"/><stop offset=".1" stop-color="#aaa" stop-opacity=".1"/><stop offset=".9" stop-color="#000" stop-opacity=".3"/><stop offset="1"  stop-color="#000" stop-opacity=".5"/></linearGradient><clipPath id="r"><rect width="{w}" height="{h}" rx="4" fill="#fff"/></clipPath><g clip-path="url(#r)">{rects}<rect width="{w}" height="{h}" fill="url(#s)"/></g>"##
        ),
        Classic::Flat => format!(
            r##"<linearGradient id="s" x2="0" y2="100%"><stop offset="0" stop-color="#bbb" stop-opacity=".1"/><stop offset="1" stop-opacity=".1"/></linearGradient><clipPath id="r"><rect width="{w}" height="{h}" rx="3" fill="#fff"/></clipPath><g clip-path="url(#r)">{rects}<rect width="{w}" height="{h}" fill="url(#s)"/></g>"##
        ),
        Classic::FlatSquare => format!(r#"<g shape-rendering="crispEdges">{rects}</g>"#),
    };
    let main = format!(
        r##"{background}<g fill="#fff" text-anchor="middle" {FONT_FAMILY} text-rendering="geometricPrecision" font-size="110">{rendered_label}{rendered_message}</g>"##
    );
    render_badge(left_width, right_width, height, label, message, &main)
}

fn social(label: &str, message: &str) -> String {
    let mut chars = label.chars();
    let label: String = chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default();
    let internal_height = 19.0;
    let gutter = 6.0;
    let label_text_width = preferred_width(&label, Font::Helvetica11Bold);
    let message_text_width = preferred_width(message, Font::Helvetica11Bold);
    let label_rect_width = label_text_width + 10.0;
    let message_rect_width = message_text_width + 8.0;
    let has_message = !message.is_empty();
    let (lrw, mrw) = (js_num(label_rect_width), js_num(message_rect_width));

    let bubble = if has_message {
        let main_x = js_num(label_rect_width + gutter + 0.5);
        let notch_x = js_num(label_rect_width + gutter);
        format!(
            r##"<rect x="{main_x}" y="0.5" width="{mrw}" height="{internal_height}" rx="2" fill="#fafafa"/><rect x="{notch_x}" y="7.5" width="0.5" height="5" stroke="#fafafa"/><path d="M{main_x} 6.5 l-3 3v1 l3 3" stroke="d5d5d5" fill="#fafafa"/>"##
        )
    } else {
        String::new()
    };
    let escaped_label = escape_xml(&label);
    let label_x = js_num(10.0 * (label_text_width / 2.0 + 5.0));
    let label_len = js_num(10.0 * label_text_width);
    let label_text = format!(
        r##"<rect id="llink" stroke="#d5d5d5" fill="url(#a)" x=".5" y=".5" width="{lrw}" height="{internal_height}" rx="2" /><text aria-hidden="true" x="{label_x}" y="150" fill="#fff" transform="scale(.1)" textLength="{label_len}">{escaped_label}</text><text x="{label_x}" y="140" transform="scale(.1)" textLength="{label_len}">{escaped_label}</text>"##
    );
    let message_text = if has_message {
        let escaped = escape_xml(message);
        let x = js_num(10.0 * (label_rect_width + gutter + message_rect_width / 2.0));
        let len = js_num(10.0 * message_text_width);
        format!(
            r##"<text aria-hidden="true" x="{x}" y="150" fill="#fff" transform="scale(.1)" textLength="{len}">{escaped}</text><text id="rlink" x="{x}" y="140" transform="scale(.1)" textLength="{len}">{escaped}</text>"##
        )
    } else {
        String::new()
    };
    let main = format!(
        r##"<style>a:hover #llink{{fill:url(#b);stroke:#ccc}}a:hover #rlink{{fill:#4183c4}}</style><linearGradient id="a" x2="0" y2="100%"><stop offset="0" stop-color="#fcfcfc" stop-opacity="0"/><stop offset="1" stop-opacity=".1"/></linearGradient><linearGradient id="b" x2="0" y2="100%"><stop offset="0" stop-color="#ccc" stop-opacity=".1"/><stop offset="1" stop-opacity=".1"/></linearGradient><g stroke="#d5d5d5"><rect stroke="none" fill="#fcfcfc" x="0.5" y="0.5" width="{lrw}" height="{internal_height}" rx="2"/>{bubble}</g><g aria-hidden="true" fill="#333" text-anchor="middle" font-family="Helvetica Neue,Helvetica,Arial,sans-serif" text-rendering="geometricPrecision" font-weight="700" font-size="110px" line-height="14px">{label_text}{message_text}</g>"##
    );
    let right = if has_message {
        gutter + message_rect_width
    } else {
        0.0
    };
    render_badge(label_rect_width + 1.0, right, 20.0, &label, message, &main)
}

fn for_the_badge(
    label: &str,
    message: &str,
    color: Option<String>,
    label_color: Option<String>,
) -> String {
    const TEXT_MARGIN: f64 = 12.0;
    let label = label.to_uppercase();
    let message = message.to_uppercase();
    let color = escape_xml(color.as_deref().unwrap_or("#4c1"));
    let out_label_color = escape_xml(label_color.as_deref().unwrap_or("#555"));
    // badge-maker adds 1.25 per UTF-16 code unit (`.length`) of letter spacing.
    let text_width = |s: &str, font| {
        if s.is_empty() {
            0.0
        } else {
            width_of(s, font).trunc() + 1.25 * s.encode_utf16().count() as f64
        }
    };
    let label_text_width = text_width(&label, Font::Verdana10);
    let message_text_width = text_width(&message, Font::Verdana10Bold);

    let has_label = !label.is_empty();
    let label_rect_width = if has_label {
        TEXT_MARGIN + label_text_width + TEXT_MARGIN
    } else {
        0.0
    };
    let message_text_min_x = if has_label {
        label_rect_width + TEXT_MARGIN
    } else {
        TEXT_MARGIN
    };
    let message_rect_width = 2.0 * TEXT_MARGIN + message_text_width;
    let (lrw, mrw) = (js_num(label_rect_width), js_num(message_rect_width));

    let background = if has_label {
        format!(
            r#"<rect width="{lrw}" height="28" fill="{out_label_color}"/><rect x="{lrw}" width="{mrw}" height="28" fill="{color}"/>"#
        )
    } else {
        format!(r#"<rect width="{mrw}" height="28" fill="{color}"/>"#)
    };
    let label_el = if has_label {
        let (text_color, _) = colors_for_background(&out_label_color);
        format!(
            r#"<text transform="scale(.1)" x="{}" y="175" textLength="{}" fill="{text_color}">{}</text>"#,
            js_num(10.0 * (TEXT_MARGIN + 0.5 * label_text_width)),
            js_num(10.0 * label_text_width),
            escape_xml(&label)
        )
    } else {
        String::new()
    };
    let (text_color, _) = colors_for_background(&color);
    let message_el = format!(
        r#"<text transform="scale(.1)" x="{}" y="175" textLength="{}" fill="{text_color}" font-weight="bold">{}</text>"#,
        js_num(10.0 * (message_text_min_x + 0.5 * message_text_width)),
        js_num(10.0 * message_text_width),
        escape_xml(&message)
    );
    let main = format!(
        r##"<g shape-rendering="crispEdges">{background}</g><g fill="#fff" text-anchor="middle" {FONT_FAMILY} text-rendering="geometricPrecision" font-size="100">{label_el}{message_el}</g>"##
    );
    render_badge(
        label_rect_width,
        message_rect_width,
        28.0,
        &label,
        &message,
        &main,
    )
}

// ---------- helpers shared by the badge routes ----------

/// JavaScript `Number#toPrecision(4)`, used for the uptime percentage.
pub fn to_precision4(v: f64) -> String {
    if !v.is_finite() {
        return js_num(v);
    }
    if v == 0.0 {
        return "0.000".into();
    }
    // Round half away from zero on the exact decimal value like the spec's toPrecision
    // (Rust's formatter rounds exact ties to even).
    let sci = format!("{:.30e}", v.abs());
    let (mantissa, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let mut exp: i32 = exp.parse().unwrap_or(0);
    let all: Vec<u8> = mantissa
        .bytes()
        .filter(u8::is_ascii_digit)
        .map(|b| b - b'0')
        .collect();
    let mut digits: u32 = all
        .iter()
        .take(4)
        .fold(0, |acc, d| acc * 10 + u32::from(*d));
    if all.get(4).is_some_and(|d| *d >= 5) {
        digits += 1;
        if digits == 10_000 {
            digits = 1000;
            exp += 1;
        }
    }
    let d = digits.to_string();
    let sign = if v < 0.0 { "-" } else { "" };
    if !(-6..4).contains(&exp) {
        return format!(
            "{sign}{}.{}e{}{exp}",
            &d[..1],
            &d[1..],
            if exp < 0 { "" } else { "+" }
        );
    }
    let body = if exp >= 0 {
        let int_len = exp as usize + 1;
        if int_len >= 4 {
            d
        } else {
            format!("{}.{}", &d[..int_len], &d[int_len..])
        }
    } else {
        format!("0.{}{d}", "0".repeat((-exp - 1) as usize))
    };
    format!("{sign}{body}")
}

/// upstream `percentageToColor`: chroma `hsl(hue, 90%, 40%)` as hex, hue from 10 (red) to 90 (green).
pub fn percentage_to_color(p: f64) -> String {
    if !p.is_finite() {
        return "#999".into();
    }
    // chroma-js hsl2rgb: no hue normalisation, each channel offset is wrapped once (out-of-range hues go dark).
    let h = (p * 80.0 + 10.0) / 360.0;
    let (s, l) = (0.9, 0.4);
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p2 = 2.0 * l - q;
    let channel = |t: f64| {
        let t = if t < 0.0 {
            t + 1.0
        } else if t > 1.0 {
            t - 1.0
        } else {
            t
        };
        let v = if t < 1.0 / 6.0 {
            p2 + (q - p2) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p2 + (q - p2) * (2.0 / 3.0 - t) * 6.0
        } else {
            p2
        };
        (v * 255.0).round().clamp(0.0, 255.0) as u8
    };
    format!(
        "#{:02x}{:02x}{:02x}",
        channel(h + 1.0 / 3.0),
        channel(h),
        channel(h - 1.0 / 3.0)
    )
}

/// upstream `filterAndJoin`: concatenates the non-empty parts.
pub fn filter_and_join(parts: &[Option<&str>]) -> String {
    parts.iter().flatten().copied().collect()
}

#[rustfmt::skip]
const CSS_NAMED: [(&str, u32); 148] = [
    ("aliceblue", 0xf0f8ff), ("antiquewhite", 0xfaebd7), ("aqua", 0x00ffff), ("aquamarine", 0x7fffd4),
    ("azure", 0xf0ffff), ("beige", 0xf5f5dc), ("bisque", 0xffe4c4), ("black", 0x000000),
    ("blanchedalmond", 0xffebcd), ("blue", 0x0000ff), ("blueviolet", 0x8a2be2), ("brown", 0xa52a2a),
    ("burlywood", 0xdeb887), ("cadetblue", 0x5f9ea0), ("chartreuse", 0x7fff00), ("chocolate", 0xd2691e),
    ("coral", 0xff7f50), ("cornflowerblue", 0x6495ed), ("cornsilk", 0xfff8dc), ("crimson", 0xdc143c),
    ("cyan", 0x00ffff), ("darkblue", 0x00008b), ("darkcyan", 0x008b8b), ("darkgoldenrod", 0xb8860b),
    ("darkgray", 0xa9a9a9), ("darkgreen", 0x006400), ("darkgrey", 0xa9a9a9), ("darkkhaki", 0xbdb76b),
    ("darkmagenta", 0x8b008b), ("darkolivegreen", 0x556b2f), ("darkorange", 0xff8c00), ("darkorchid", 0x9932cc),
    ("darkred", 0x8b0000), ("darksalmon", 0xe9967a), ("darkseagreen", 0x8fbc8f), ("darkslateblue", 0x483d8b),
    ("darkslategray", 0x2f4f4f), ("darkslategrey", 0x2f4f4f), ("darkturquoise", 0x00ced1), ("darkviolet", 0x9400d3),
    ("deeppink", 0xff1493), ("deepskyblue", 0x00bfff), ("dimgray", 0x696969), ("dimgrey", 0x696969),
    ("dodgerblue", 0x1e90ff), ("firebrick", 0xb22222), ("floralwhite", 0xfffaf0), ("forestgreen", 0x228b22),
    ("fuchsia", 0xff00ff), ("gainsboro", 0xdcdcdc), ("ghostwhite", 0xf8f8ff), ("gold", 0xffd700),
    ("goldenrod", 0xdaa520), ("gray", 0x808080), ("green", 0x008000), ("greenyellow", 0xadff2f), ("grey", 0x808080),
    ("honeydew", 0xf0fff0), ("hotpink", 0xff69b4), ("indianred", 0xcd5c5c), ("indigo", 0x4b0082),
    ("ivory", 0xfffff0), ("khaki", 0xf0e68c), ("lavender", 0xe6e6fa), ("lavenderblush", 0xfff0f5),
    ("lawngreen", 0x7cfc00), ("lemonchiffon", 0xfffacd), ("lightblue", 0xadd8e6), ("lightcoral", 0xf08080),
    ("lightcyan", 0xe0ffff), ("lightgoldenrodyellow", 0xfafad2), ("lightgray", 0xd3d3d3), ("lightgreen", 0x90ee90),
    ("lightgrey", 0xd3d3d3), ("lightpink", 0xffb6c1), ("lightsalmon", 0xffa07a), ("lightseagreen", 0x20b2aa),
    ("lightskyblue", 0x87cefa), ("lightslategray", 0x778899), ("lightslategrey", 0x778899),
    ("lightsteelblue", 0xb0c4de), ("lightyellow", 0xffffe0), ("lime", 0x00ff00), ("limegreen", 0x32cd32),
    ("linen", 0xfaf0e6), ("magenta", 0xff00ff), ("maroon", 0x800000), ("mediumaquamarine", 0x66cdaa),
    ("mediumblue", 0x0000cd), ("mediumorchid", 0xba55d3), ("mediumpurple", 0x9370db), ("mediumseagreen", 0x3cb371),
    ("mediumslateblue", 0x7b68ee), ("mediumspringgreen", 0x00fa9a), ("mediumturquoise", 0x48d1cc),
    ("mediumvioletred", 0xc71585), ("midnightblue", 0x191970), ("mintcream", 0xf5fffa), ("mistyrose", 0xffe4e1),
    ("moccasin", 0xffe4b5), ("navajowhite", 0xffdead), ("navy", 0x000080), ("oldlace", 0xfdf5e6),
    ("olive", 0x808000), ("olivedrab", 0x6b8e23), ("orange", 0xffa500), ("orangered", 0xff4500),
    ("orchid", 0xda70d6), ("palegoldenrod", 0xeee8aa), ("palegreen", 0x98fb98), ("paleturquoise", 0xafeeee),
    ("palevioletred", 0xdb7093), ("papayawhip", 0xffefd5), ("peachpuff", 0xffdab9), ("peru", 0xcd853f),
    ("pink", 0xffc0cb), ("plum", 0xdda0dd), ("powderblue", 0xb0e0e6), ("purple", 0x800080),
    ("rebeccapurple", 0x663399), ("red", 0xff0000), ("rosybrown", 0xbc8f8f), ("royalblue", 0x4169e1),
    ("saddlebrown", 0x8b4513), ("salmon", 0xfa8072), ("sandybrown", 0xf4a460), ("seagreen", 0x2e8b57),
    ("seashell", 0xfff5ee), ("sienna", 0xa0522d), ("silver", 0xc0c0c0), ("skyblue", 0x87ceeb),
    ("slateblue", 0x6a5acd), ("slategray", 0x708090), ("slategrey", 0x708090), ("snow", 0xfffafa),
    ("springgreen", 0x00ff7f), ("steelblue", 0x4682b4), ("tan", 0xd2b48c), ("teal", 0x008080),
    ("thistle", 0xd8bfd8), ("tomato", 0xff6347), ("turquoise", 0x40e0d0), ("violet", 0xee82ee), ("wheat", 0xf5deb3),
    ("white", 0xffffff), ("whitesmoke", 0xf5f5f5), ("yellow", 0xffff00), ("yellowgreen", 0x9acd32),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_badge_maker_output() {
        let cases: Vec<(serde_json::Value, String)> =
            serde_json::from_str(include_str!("../tests/fixtures/badges.json")).expect("fixture");
        for (input, expected) in cases {
            let s = |k: &str| input.get(k).and_then(|v| v.as_str());
            let badge = Badge {
                label: s("label").unwrap_or(""),
                message: s("message").unwrap_or(""),
                color: s("color"),
                label_color: s("labelColor"),
                style: s("style").unwrap_or("flat"),
            };
            // badge-maker keeps XML-invalid control characters; we drop them (see escape_xml).
            let expected = expected.replace('\u{7}', "");
            assert_eq!(
                make_badge(&badge).expect("render"),
                expected,
                "input {input}"
            );
        }
    }

    #[test]
    fn unknown_style_is_rejected() {
        let b = Badge {
            label: "",
            message: "x",
            color: None,
            label_color: None,
            style: "nope",
        };
        assert!(make_badge(&b).is_err());
    }

    #[test]
    fn width_tables_load() {
        assert!(TABLES.iter().all(|t| t.len() > 10_000));
    }

    #[test]
    fn to_precision_matches_js() {
        assert_eq!(to_precision4(100.0), "100.0");
        assert_eq!(to_precision4(99.5), "99.50");
        assert_eq!(to_precision4(0.0), "0.000");
        assert_eq!(to_precision4(99.996), "100.0");
        assert_eq!(to_precision4(5.0), "5.000");
        assert_eq!(to_precision4(78.125), "78.13");
        assert_eq!(to_precision4(0.5), "0.5000");
        assert_eq!(to_precision4(0.0001234), "0.0001234");
        assert_eq!(to_precision4(12345.0), "1.235e+4");
        assert_eq!(to_precision4(f64::INFINITY), "Infinity");
    }

    #[test]
    fn percentage_colors_match_chroma() {
        assert_eq!(percentage_to_color(1.0), "#66c20a");
        assert_eq!(percentage_to_color(0.0), "#c2290a");
        // upstream `?value=99` (chroma-js wraps the channel offset once)
        assert_eq!(percentage_to_color(99.0), "#0a0a0a");
    }

    #[test]
    fn js_numbers() {
        assert_eq!(js_num(235.0), "235");
        assert_eq!(js_num(47.5), "47.5");
        assert_eq!(js_num(1e-7), "1e-7");
    }
}
