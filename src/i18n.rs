//! Translations. The English text in the source is the key; each `i18n/<lang>.toml`
//! maps it to that language. The language follows the system locale
//! (`LANGUAGE`, `LC_ALL`, `LC_MESSAGES`, `LANG`), falling back to English.
//!
//! To add a language, add `i18n/<code>.toml` and a line to `CATALOGS`.

use std::collections::HashMap;
use std::sync::OnceLock;

const CATALOGS: &[(&str, &str)] = &[("es", include_str!("../i18n/es.toml"))];

fn catalog() -> Option<&'static HashMap<String, String>> {
    static CAT: OnceLock<Option<HashMap<String, String>>> = OnceLock::new();
    CAT.get_or_init(|| {
        let lang = system_languages().into_iter().find(|l| l == "en" || CATALOGS.iter().any(|(c, _)| c == l))?;
        let (_, src) = CATALOGS.iter().find(|(c, _)| *c == lang)?;
        toml::from_str(src).map_err(|e| tracing::warn!("bad {lang} translation: {e}")).ok()
    })
    .as_ref()
}

/// Preferred languages, most preferred first, as bare codes ("es", "en").
fn system_languages() -> Vec<String> {
    let var = |k| std::env::var(k).ok().filter(|v: &String| !v.is_empty());
    let mut out = Vec::new();
    // LANGUAGE is a priority list, but glibc ignores it when the locale is C/POSIX.
    let locale = var("LC_ALL").or_else(|| var("LC_MESSAGES")).or_else(|| var("LANG"));
    if let Some(list) = var("LANGUAGE").filter(|_| !matches!(locale.as_deref(), Some("C" | "POSIX"))) {
        out.extend(list.split(':').map(String::from));
    }
    out.extend(locale);
    out.into_iter()
        .map(|l| l.split(['_', '.', '@', '-']).next().unwrap_or("").to_lowercase())
        .filter(|l| !l.is_empty() && l != "c" && l != "posix")
        .collect()
}

/// Translate `s`, or return it unchanged.
pub fn tr(s: &'static str) -> &'static str {
    catalog().and_then(|c| c.get(s)).map_or(s, |t| t.as_str())
}

/// Translate `s` and fill `{name}` placeholders.
pub fn trf(s: &'static str, args: &[(&str, &dyn std::fmt::Display)]) -> String {
    args.iter().fold(tr(s).to_string(), |acc, (k, v)| acc.replace(&format!("{{{k}}}"), &v.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCES: &[&str] = &[include_str!("ui.rs"), include_str!("tray.rs"), include_str!("main.rs")];

    /// Every string passed to tr()/trf() in the source.
    fn keys() -> Vec<String> {
        let mut keys = Vec::new();
        for src in SOURCES {
            for call in ["tr(\"", "trf(\""] {
                for (i, _) in src.match_indices(call) {
                    // Skip e.g. `push_str("`: the call must not be part of a longer name.
                    if src[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_') {
                        continue;
                    }
                    let rest = &src[i + call.len()..];
                    keys.push(rest[..rest.find('"').unwrap()].to_string());
                }
            }
        }
        keys.sort();
        keys.dedup();
        keys
    }

    #[test]
    fn catalogs_are_complete() {
        let keys = keys();
        assert!(keys.len() > 20, "found only {} keys", keys.len());
        for (lang, src) in CATALOGS {
            let cat: HashMap<String, String> = toml::from_str(src).unwrap_or_else(|e| panic!("{lang}: {e}"));
            let missing: Vec<_> = keys.iter().filter(|k| !cat.contains_key(*k)).collect();
            assert!(missing.is_empty(), "{lang} is missing: {missing:?}");
            let unused: Vec<_> = cat.keys().filter(|k| !keys.contains(k)).collect();
            assert!(unused.is_empty(), "{lang} has unused entries: {unused:?}");
        }
    }

    #[test]
    fn placeholders() {
        assert_eq!(trf("{n} minutes", &[("n", &5)]).split(' ').next(), Some("5"));
    }
}
