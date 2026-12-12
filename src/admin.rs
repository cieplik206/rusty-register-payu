//! The method's section of the admin panel's configuration (`sales.payment_methods.payu`), which
//! the plugin adds to `config('core')` itself, so the store keeps editing its PayU settings once
//! the core no longer declares them.
//!
//! The section has the fields, codes, scopes (channel, locale) and validation the built-in method
//! had, so the values a store saved before are loaded and saved again under the same rows of
//! `core_config`. It holds no default credentials, and the panel shows only what the store saved
//! there: never the `PAYU_*` environment.
//!
//! The labels are the core's own translation keys while the core still ships them, so the panel
//! translates them in every admin's locale as before. A label the core no longer ships is the
//! plugin's translation in the store's locale (`APP_LOCALE`, else English): the core's panel reads
//! only its own translation files.

use rusty_register::support::core::config;
use rusty_register::support::translator;
use serde_json::{Value, json};

use crate::lang;
use crate::settings::ADMIN_GROUP;

/// Where the core keeps the labels of its payment methods' settings.
const CORE_LABELS: &str = "admin::app.configuration.index.sales.payment-methods";

/// The prefix the payment methods' sections share in `config('core')`.
const PAYMENT_METHODS: &str = "sales.payment_methods.";

/// The section as `config('core')` declares one.
pub fn section() -> Value {
    json!({
        "key": ADMIN_GROUP,
        "name": label("payu", "name"),
        "info": label("payu-info", "info"),
        "sort": 3,
        "fields": [
            {
                "name": "active",
                "title": label("status", "status"),
                "info": own("active-info"),
                "type": "boolean",
                "default": 1,
                "channel_based": true,
                "locale_based": false,
            },
            {
                "name": "title",
                "title": label("title", "title"),
                "type": "text",
                "default": "PayU",
                "depends": "active:1",
                "validation": "required_if:active,1",
                "channel_based": true,
                "locale_based": true,
            },
            {
                "name": "description",
                "title": label("description", "description"),
                "type": "textarea",
                "default": "PayU",
                "depends": "active:1",
                "channel_based": true,
                "locale_based": true,
            },
            {
                "name": "image",
                "title": label("logo", "logo"),
                "type": "image",
                "info": label("logo-information", "logo-information"),
                "depends": "active:1",
                "channel_based": true,
                "locale_based": false,
                "validation": "mimes:bmp,jpeg,jpg,png,webp",
            },
            {
                "name": "merchant_key",
                "title": label("merchant-key", "merchant-key"),
                "info": label("payu-merchant-key-info", "merchant-key-info"),
                "type": "password",
                "depends": "active:1",
                "channel_based": true,
                "locale_based": false,
            },
            {
                "name": "merchant_salt",
                "title": label("merchant-salt", "merchant-salt"),
                "info": label("payu-merchant-salt-info", "merchant-salt-info"),
                "type": "password",
                "depends": "active:1",
                "channel_based": true,
                "locale_based": false,
            },
            {
                "name": "sandbox",
                "title": label("sandbox", "sandbox"),
                "type": "boolean",
                "default": 1,
                "depends": "active:1",
                "channel_based": true,
                "locale_based": false,
            },
            {
                "name": "sort",
                "title": label("sort-order", "sort-order"),
                "type": "number",
                "default": 3,
                "depends": "active:1",
                "validation": "required_if:active,1|integer|min:1",
                "channel_based": true,
                "locale_based": false,
            },
        ],
    })
}

/// Puts [`section`] into the application's `config('core')`: in place of any section under the
/// same key (the core's own, while it still has one), else after the last payment method. The
/// other sections, whoever added them, are kept as they are. Nothing is written when the
/// configuration already holds exactly this section once, so booting again changes nothing.
pub fn register() {
    let current = match config::get("core") {
        Some(Value::Array(entries)) => entries.clone(),
        _ => Vec::new(),
    };

    let merged = merge(&current, section());

    if merged != current {
        config::set("core", Value::Array(merged));
    }
}

/// `entries` with `section` once, under its key.
fn merge(entries: &[Value], section: Value) -> Vec<Value> {
    let key = section["key"].clone();
    let mut merged = Vec::with_capacity(entries.len() + 1);
    let mut section = Some(section);

    for entry in entries {
        if entry["key"] == key {
            // The first section under the key is replaced; any later one is a duplicate.
            if let Some(section) = section.take() {
                merged.push(section);
            }
        } else {
            merged.push(entry.clone());
        }
    }

    if let Some(section) = section {
        let after = merged
            .iter()
            .rposition(|entry| {
                entry["key"]
                    .as_str()
                    .is_some_and(|key| key.starts_with(PAYMENT_METHODS))
            })
            .map_or(merged.len(), |index| index + 1);
        merged.insert(after, section);
    }

    merged
}

/// The core's label `name` while the core ships it, else the plugin's `app.admin.{own}`.
fn label(name: &str, own_key: &str) -> String {
    let key = format!("{CORE_LABELS}.{name}");

    if translator::has_in(&key, &translator::fallback_locale()) {
        key
    } else {
        own(own_key)
    }
}

/// The plugin's `app.admin.{key}` in the store's locale.
fn own(key: &str) -> String {
    lang::get_in(&format!("app.admin.{key}"), &translator::default_locale())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(key: &str) -> Value {
        json!({ "key": key, "name": key })
    }

    fn keys(entries: &[Value]) -> Vec<&str> {
        entries.iter().filter_map(|entry| entry["key"].as_str()).collect()
    }

    #[test]
    fn replaces_the_section_under_its_key_once() {
        let ours = json!({ "key": ADMIN_GROUP, "name": "ours" });
        let entries = vec![
            entry("sales.payment_methods.cashondelivery"),
            entry(ADMIN_GROUP),
            entry("sales.payment_methods.moneytransfer"),
            entry(ADMIN_GROUP),
        ];

        let merged = merge(&entries, ours.clone());

        assert_eq!(
            keys(&merged),
            [
                "sales.payment_methods.cashondelivery",
                ADMIN_GROUP,
                "sales.payment_methods.moneytransfer"
            ]
        );
        assert_eq!(merged[1], ours);
        assert_eq!(merge(&merged, ours), merged, "merging again changes nothing");
    }

    #[test]
    fn adds_the_section_after_the_last_payment_method() {
        let entries = vec![
            entry("general.general"),
            entry("sales.payment_methods.cashondelivery"),
            entry("sales.payment_methods.moneytransfer"),
            entry("sales.order_settings"),
        ];

        let merged = merge(&entries, json!({ "key": ADMIN_GROUP }));

        assert_eq!(
            keys(&merged),
            [
                "general.general",
                "sales.payment_methods.cashondelivery",
                "sales.payment_methods.moneytransfer",
                ADMIN_GROUP,
                "sales.order_settings"
            ]
        );
        assert_eq!(keys(&merge(&[], json!({ "key": ADMIN_GROUP }))), [ADMIN_GROUP]);
    }
}
