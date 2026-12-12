//! The plugin's strings: the core's former `payu::app.*` translations in every locale the core
//! ships, read in the storefront's current locale with English as the fallback. The core's
//! translator reads only its own files, so the plugin carries its catalog.

use std::collections::HashMap;
use std::sync::LazyLock;

use serde_json::Value;

static CATALOGS: LazyLock<HashMap<&'static str, HashMap<String, String>>> = LazyLock::new(|| {
    [
        ("ar", include_str!("../resources/lang/ar.json")),
        ("bn", include_str!("../resources/lang/bn.json")),
        ("ca", include_str!("../resources/lang/ca.json")),
        ("de", include_str!("../resources/lang/de.json")),
        ("en", include_str!("../resources/lang/en.json")),
        ("es", include_str!("../resources/lang/es.json")),
        ("fa", include_str!("../resources/lang/fa.json")),
        ("fr", include_str!("../resources/lang/fr.json")),
        ("he", include_str!("../resources/lang/he.json")),
        ("hi_IN", include_str!("../resources/lang/hi_IN.json")),
        ("id", include_str!("../resources/lang/id.json")),
        ("it", include_str!("../resources/lang/it.json")),
        ("ja", include_str!("../resources/lang/ja.json")),
        ("nl", include_str!("../resources/lang/nl.json")),
        ("pl", include_str!("../resources/lang/pl.json")),
        ("pt_BR", include_str!("../resources/lang/pt_BR.json")),
        ("ro", include_str!("../resources/lang/ro.json")),
        ("ru", include_str!("../resources/lang/ru.json")),
        ("sin", include_str!("../resources/lang/sin.json")),
        ("sw", include_str!("../resources/lang/sw.json")),
        ("tr", include_str!("../resources/lang/tr.json")),
        ("uk", include_str!("../resources/lang/uk.json")),
        ("zh_CN", include_str!("../resources/lang/zh_CN.json")),
    ]
    .into_iter()
    .map(|(locale, json)| {
        (
            locale,
            flatten(&serde_json::from_str(json).expect("the plugin's translations parse")),
        )
    })
    .collect()
});

/// The locales the plugin speaks.
pub fn locales() -> Vec<&'static str> {
    let mut locales: Vec<_> = CATALOGS.keys().copied().collect();
    locales.sort_unstable();
    locales
}

/// The storefront's locale, when the plugin speaks it, else English.
pub fn locale() -> String {
    let locale = rusty_register::support::translator::locale();

    if CATALOGS.contains_key(locale.as_str()) {
        locale
    } else {
        "en".to_owned()
    }
}

/// The string under `key` (`app.title`), or the key itself when no catalog has it.
pub fn get(key: &str) -> String {
    get_with(key, &[])
}

/// The string under `key` with its `:placeholders` replaced.
pub fn get_with(key: &str, replace: &[(&str, &str)]) -> String {
    let line = get_in(key, &locale());

    rusty_register::support::translator::make_replacements(&line, replace)
}

/// The string under `key` in `locale` (`pt_BR`), else in English, else the key itself.
pub fn get_in(key: &str, locale: &str) -> String {
    CATALOGS
        .get(locale)
        .and_then(|catalog| catalog.get(key))
        .or_else(|| CATALOGS["en"].get(key))
        .cloned()
        .unwrap_or_else(|| key.to_owned())
}

/// Every string of the current locale over English, nested as the files are, for the views.
pub fn all() -> Value {
    let mut strings = CATALOGS["en"].clone();

    if let Some(catalog) = CATALOGS.get(locale().as_str()) {
        strings.extend(catalog.clone());
    }

    let mut nested = serde_json::Map::new();
    for (key, line) in strings {
        let mut node = &mut nested;
        let mut segments = key.split('.').peekable();
        while let Some(segment) = segments.next() {
            if segments.peek().is_none() {
                node.insert(segment.to_owned(), Value::String(line.clone()));
            } else {
                let child = node
                    .entry(segment.to_owned())
                    .or_insert_with(|| Value::Object(serde_json::Map::new()));
                if !child.is_object() {
                    *child = Value::Object(serde_json::Map::new());
                }
                node = child.as_object_mut().expect("the node is an object");
            }
        }
    }

    Value::Object(nested)
}

fn flatten(value: &Value) -> HashMap<String, String> {
    fn walk(prefix: &str, value: &Value, into: &mut HashMap<String, String>) {
        match value {
            Value::Object(map) => {
                for (key, value) in map {
                    let key = if prefix.is_empty() {
                        key.clone()
                    } else {
                        format!("{prefix}.{key}")
                    };
                    walk(&key, value, into);
                }
            }
            Value::String(line) => {
                into.insert(prefix.to_owned(), line.clone());
            }
            _ => {}
        }
    }

    let mut strings = HashMap::new();
    walk("", value, &mut strings);
    strings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_locale_parses_and_keeps_the_core_keys() {
        for locale in locales() {
            let catalog = &CATALOGS[locale];
            for key in [
                "app.title",
                "app.description",
                "app.response.payment-success",
                "app.redirect.redirecting",
            ] {
                assert!(catalog.contains_key(key), "{locale} lacks {key}");
            }
        }
        assert!(locales().len() >= 20);
    }

    #[test]
    fn english_has_every_key_another_locale_has() {
        for locale in locales() {
            for key in CATALOGS[locale].keys() {
                assert!(CATALOGS["en"].contains_key(key), "en lacks {key} of {locale}");
            }
        }
    }
}
