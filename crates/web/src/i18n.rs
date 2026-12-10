//! Translations loaded from upstream's language JSON (assets/lang, MIT). OWNER: web-core agent.
//!
//! `t("key")` is reactive (re-renders when the language changes) and falls back to English, then to the key.
use std::collections::HashMap;
use std::sync::Arc;

use leptos::prelude::*;

type Dict = Arc<HashMap<String, String>>;

/// Language codes and names offered in settings (upstream src/i18n.js `languageList`, plus English).
pub const LANGUAGES: &[(&str, &str)] = &[
    ("en", "English"),
    ("ar-SY", "العربية"),
    ("cs-CZ", "Čeština"),
    ("zh-HK", "繁體中文 (香港)"),
    ("bg-BG", "Български"),
    ("be", "Беларуская"),
    ("de-DE", "Deutsch (Deutschland)"),
    ("de-CH", "Deutsch (Schweiz)"),
    ("bar", "Bairisch"),
    ("nl-NL", "Nederlands"),
    ("nb-NO", "Norsk"),
    ("es-ES", "Español"),
    ("eu", "Euskara"),
    ("fa", "Farsi"),
    ("pt-PT", "Português (Portugal)"),
    ("pt-BR", "Português (Brasileiro)"),
    ("fi", "Suomi"),
    ("fr-FR", "Français (France)"),
    ("he-IL", "עברית"),
    ("hu", "Magyar"),
    ("hr-HR", "Hrvatski"),
    ("it-IT", "Italiano (Italian)"),
    ("id-ID", "Bahasa Indonesia (Indonesian)"),
    ("ja", "日本語"),
    ("da-DK", "Danish (Danmark)"),
    ("sr", "Српски"),
    ("sl-SI", "Slovenščina"),
    ("sr-latn", "Srpski"),
    ("sv-SE", "Svenska"),
    ("tr-TR", "Türkçe"),
    ("ko-KR", "한국어"),
    ("lt", "Lietuvių"),
    ("ru-RU", "Русский"),
    ("zh-CN", "简体中文"),
    ("pl", "Polski"),
    ("et-EE", "eesti"),
    ("vi-VN", "Tiếng Việt"),
    ("zh-TW", "繁體中文 (台灣)"),
    ("uk-UA", "Українська"),
    ("th-TH", "ไทย"),
    ("el-GR", "Ελληνικά"),
    ("yue", "繁體中文 (廣東話 / 粵語)"),
    ("ro", "Limba română"),
    ("ur", "Urdu"),
    ("uz", "O'zbek tili"),
    ("ga", "Gaeilge"),
    ("sk", "Slovenčina"),
    ("en-GB", "English (United Kingdom)"),
    ("ca", "Català"),
];

const RTL: &[&str] = &["he-IL", "fa", "ar-SY", "ur"];

#[derive(Clone, Copy)]
struct I18n {
    locale: RwSignal<String>,
    dict: RwSignal<Option<Dict>>,
}

thread_local! {
    static EN: Dict = Arc::new(parse(include_str!("../assets/lang/en.json")));
    // Created from main() before mount so the signals have no owner and live for the whole app.
    static I18N: I18n = I18n { locale: RwSignal::new("en".into()), dict: RwSignal::new(None) };
}

type RawDict = HashMap<String, serde_json::Value>;

fn parse(s: &str) -> HashMap<String, String> {
    serde_json::from_str::<RawDict>(s)
        .map(strings)
        .unwrap_or_default()
}

fn strings(m: RawDict) -> HashMap<String, String> {
    m.into_iter()
        .filter_map(|(k, v)| v.as_str().map(|s| (k, s.to_string())))
        .collect()
}

fn i18n() -> I18n {
    I18N.with(|i| *i)
}

/// Pick the best locale for the given candidates (upstream `currentLocale`).
pub fn match_locale<'a>(candidates: impl IntoIterator<Item = &'a str>) -> &'static str {
    let known = |code: &str| LANGUAGES.iter().find(|(c, _)| *c == code).map(|(c, _)| *c);
    for loc in candidates {
        if loc.is_empty() {
            continue;
        }
        if let Some(c) = known(loc) {
            return c;
        }
        let alt = if loc.len() == 2 {
            format!("{loc}-{}", loc.to_uppercase())
        } else {
            loc.chars().take(2).collect()
        };
        if let Some(c) = known(&alt) {
            return c;
        }
    }
    "en"
}

/// Called once from main() before mount: creates the signals (no owner) and returns the preferred locale.
/// Load it with `set_locale` after mount (the async executor only exists then).
pub fn init() -> &'static str {
    let _ = i18n();
    let stored = crate::state::local_get("locale");
    let nav = web_sys::window().map(|w| w.navigator());
    let browser: Vec<String> = nav
        .map(|n| {
            let mut v: Vec<String> = n.language().into_iter().collect();
            v.extend(n.languages().iter().filter_map(|l| l.as_string()));
            v
        })
        .unwrap_or_default();
    let cands: Vec<&str> = stored
        .as_deref()
        .into_iter()
        .chain(browser.iter().map(String::as_str))
        .collect();
    match_locale(cands)
}

/// Current language code (reactive).
pub fn locale() -> String {
    i18n().locale.get()
}

/// Switch the language: fetches `/lang/<code>.json`, stores the choice in localStorage `locale`.
pub fn set_locale(code: &str) {
    let code = match_locale([code]).to_string();
    crate::state::local_set("locale", &code);
    if let Some(el) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.document_element())
    {
        let _ = el.set_attribute("lang", &code);
        let _ = el.set_attribute(
            "dir",
            if RTL.contains(&code.as_str()) {
                "rtl"
            } else {
                "ltr"
            },
        );
    }
    let i = i18n();
    if code == "en" {
        i.dict.set(None);
        i.locale.set(code);
        return;
    }
    leptos::task::spawn_local(async move {
        match crate::api::get::<RawDict>(&format!("/lang/{code}.json")).await {
            Ok(v) => {
                i.dict.set(Some(Arc::new(strings(v))));
                i.locale.set(code);
            }
            Err(e) => {
                crate::components::toast::toast_error(format!("{} {code}: {e}", t("Language")))
            }
        }
    });
}

fn lookup(key: &str) -> String {
    let i = i18n();
    let hit = i.dict.with(|d| {
        d.as_ref()
            .and_then(|d| d.get(key).filter(|s| !s.is_empty()).cloned())
    });
    hit.or_else(|| EN.with(|en| en.get(key).cloned()))
        .unwrap_or_else(|| key.to_string())
}

/// Translate `key` (reactive). Falls back to English, then to the key itself.
pub fn t(key: &str) -> String {
    lookup(key)
}

/// Translate and substitute positional `{0}`, `{1}`, ... placeholders.
pub fn tf(key: &str, args: &[&str]) -> String {
    interpolate(&lookup(key), args)
}

/// Pluralised translation for messages like `"{n} hour | {n} hours"`.
pub fn tn(key: &str, n: i64) -> String {
    plural(&lookup(key), n)
}

pub fn interpolate(s: &str, args: &[&str]) -> String {
    args.iter().enumerate().fold(s.to_string(), |acc, (i, a)| {
        acc.replace(&format!("{{{i}}}"), a)
    })
}

/// vue-i18n plural choice: 2 forms = (one | many), 3 forms = (zero | one | many).
pub fn plural(s: &str, n: i64) -> String {
    let parts: Vec<&str> = s.split(" | ").collect();
    let idx = match parts.len() {
        2 => usize::from(n != 1),
        3 => (n.clamp(0, 2)) as usize,
        _ => 0,
    };
    let n_str = n.to_string();
    parts
        .get(idx)
        .unwrap_or(&s)
        .trim()
        .replace("{n}", &n_str)
        .replace("{count}", &n_str)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// English and German are fully supported: every English string has a German translation.
    #[test]
    fn german_is_complete() {
        let en = parse(include_str!("../assets/lang/en.json"));
        for (name, src) in [
            ("de-DE", include_str!("../assets/lang/de-DE.json")),
            ("de-CH", include_str!("../assets/lang/de-CH.json")),
        ] {
            let de = parse(src);
            let mut missing: Vec<_> = en
                .keys()
                .filter(|k| de.get(*k).is_none_or(String::is_empty))
                .collect();
            missing.sort();
            assert!(missing.is_empty(), "{name} lacks {missing:?}");
            // `{0}`, `{here}` ... must survive translation, or the value is never filled in.
            let holes = |s: &str| {
                let mut v: Vec<String> = s
                    .split('{')
                    .skip(1)
                    .filter_map(|p| p.split_once('}'))
                    .map(|(h, _)| h.to_string())
                    .collect();
                v.sort();
                v
            };
            for (k, v) in &en {
                assert_eq!(holes(v), holes(&de[k]), "{name}: placeholders of {k:?}");
            }
        }
    }

    /// Literal keys passed to `t(`, `tf(` or `tn(` in Rust source (comment lines are skipped).
    fn literal_keys(src: &str) -> Vec<String> {
        let code: String = src
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut out = vec![];
        for (open, _) in code.match_indices('(') {
            let before = &code[..open];
            let name_start = before
                .rfind(|c: char| !(c.is_alphanumeric() || c == '_'))
                .map_or(0, |p| p + 1);
            if !matches!(&before[name_start..], "t" | "tf" | "tn")
                || before[..name_start].ends_with('.')
            {
                continue;
            }
            let Some(literal) = code[open + 1..].trim_start().strip_prefix('"') else {
                continue;
            };
            let mut key = String::new();
            let mut chars = literal.chars();
            while let Some(c) = chars.next() {
                match c {
                    '"' => {
                        out.push(key);
                        break;
                    }
                    '\\' => match chars.next() {
                        Some('n') => key.push('\n'),
                        Some(c) => key.push(c),
                        None => break,
                    },
                    c => key.push(c),
                }
            }
        }
        out
    }

    #[test]
    fn key_scanner() {
        let src = concat!(
            "let a = t(\"Save\"); x.t(\"no\"); // t(\"tail\")\n",
            "// t(\"comment\")\n",
            "tf(\n    \"say \\\"{0}\\\"\", &[]); crate::i18n::tn(\"days\", 1); t(key); format(\"x\")",
        );
        assert_eq!(
            literal_keys(src),
            vec!["Save", "tail", "say \"{0}\"", "days"]
        );
    }

    /// Every literal key used anywhere in the crate must exist in the bundled English file, or the UI shows
    /// the raw key in every language.
    #[test]
    fn every_literal_key_is_in_en_json() {
        let mut missing = vec![];
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut dirs = vec![root.join("src")];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir)
                .expect("readable source dir")
                .flatten()
            {
                let path = entry.path();
                if path.is_dir() {
                    dirs.push(path);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let src = std::fs::read_to_string(&path).expect("readable source file");
                    let file = path
                        .strip_prefix(root)
                        .unwrap_or(&path)
                        .display()
                        .to_string();
                    for key in literal_keys(&src) {
                        if !EN.with(|en| en.contains_key(&key)) {
                            missing.push(format!("{}: {key:?}", file.replace('\\', "/")));
                        }
                    }
                }
            }
        }
        missing.sort();
        missing.dedup();
        assert!(
            missing.is_empty(),
            "keys missing from assets/lang/en.json:\n{}",
            missing.join("\n")
        );
    }

    #[test]
    fn locale_matching() {
        assert_eq!(match_locale(["de-DE"]), "de-DE");
        assert_eq!(match_locale(["fr"]), "fr-FR");
        assert_eq!(match_locale(["ja-JP"]), "ja");
        assert_eq!(match_locale(["", "xx", "pl-PL"]), "pl");
        assert_eq!(match_locale(["xx"]), "en");
    }

    #[test]
    fn plural_and_interpolation() {
        assert_eq!(plural("{n} hour | {n} hours", 1), "1 hour");
        assert_eq!(plural("{n} hour | {n} hours", 24), "24 hours");
        assert_eq!(plural("none | one | {n} many", 0), "none");
        assert_eq!(
            interpolate("Signed in as {0}", &["bob"]),
            "Signed in as bob"
        );
        assert!(EN.with(|en| en.contains_key("Dashboard")));
    }
}
