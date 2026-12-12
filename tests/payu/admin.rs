//! The method's settings in the admin panel: the plugin adds their section itself, so the panel
//! lists, loads, validates and saves them whether or not the core still declares them.

use laravel::Application;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use rusty_register::http::auth;
use rusty_register::models::core::CoreConfig;
use rusty_register::models::user::Admin;
use rusty_register::support::core::config;
use rusty_register::support::routes;
use rusty_register_payu::admin;
use rusty_register_payu::settings::{ADMIN_GROUP, Settings};
use serde_json::{Value, json};

use crate::mock::{KEY, PayU, SALT};
use crate::offline;
use crate::support::*;

const FIELDS: [&str; 8] = [
    "active",
    "title",
    "description",
    "image",
    "merchant_key",
    "merchant_salt",
    "sandbox",
    "sort",
];

async fn admin_session() -> laravel::Result<Value> {
    let admin = Admin::factory().create().await?;
    Ok(json!({ auth::admin::SESSION_KEY: admin.id }))
}

fn payment_methods_page() -> String {
    routes::url(
        "admin.configuration.index",
        vec!["sales".into(), "payment_methods".into()],
    )
    .expect("the configuration page has a route")
}

fn store_url() -> String {
    routes::url(
        "admin.configuration.store",
        vec!["sales".into(), "payment_methods".into()],
    )
    .expect("the configuration form has a route")
}

/// The Inertia page object of a panel response: the JSON of an `X-Inertia` visit, or the
/// `<script data-page="app">` of a full page load.
fn inertia_page(response: &TestResponse) -> Value {
    let text = response.text();
    if let Ok(page) = serde_json::from_str::<Value>(&text) {
        return page;
    }
    let start = text
        .find("<script data-page=\"app\" type=\"application/json\">")
        .expect("a panel page");
    let json = &text[start..];
    let json = &json[json.find('>').expect("the script tag") + 1..];
    serde_json::from_str(&json[..json.find("</script>").expect("the script's end")]).expect("the page parses")
}

/// The sections under `config('core')` keyed as PayU's.
fn declared_sections() -> usize {
    config::get("core").and_then(Value::as_array).map_or(0, |entries| {
        entries.iter().filter(|entry| entry["key"] == ADMIN_GROUP).count()
    })
}

fn stored(code: &str) -> impl Fn(&CoreConfig) -> bool + '_ {
    move |row| row.code == format!("{ADMIN_GROUP}.{code}")
}

#[laravel::test(app = enabled)]
async fn the_panel_lists_the_payu_settings_without_the_environment(app: Application) -> laravel::Result<()> {
    let _http = PayU::default().fake();

    // Declared once, and booting again (another provider, a second application) adds nothing.
    assert_eq!(declared_sections(), 1);
    admin::register();
    assert_eq!(declared_sections(), 1);

    let response = app
        .get(payment_methods_page())
        .with_session(admin_session().await?)
        .await;
    response.assert_ok();

    let page = inertia_page(&response);
    let active = &page["props"]["systemConfig"]["active"];
    let sections: Vec<&Value> = active["children"]
        .as_array()
        .expect("the payment methods' sections")
        .iter()
        .filter(|child| child["key"] == ADMIN_GROUP)
        .collect();
    assert_eq!(sections.len(), 1, "PayU's section is listed once");

    let section = sections[0];
    assert_eq!(section["name"], "PayU");
    assert!(
        !section["info"].as_str().unwrap_or_default().is_empty() && section["info"] != "info",
        "{}",
        section["info"]
    );

    let fields = section["fields"].as_array().expect("the section's fields");
    let names: Vec<&str> = fields.iter().filter_map(|field| field["name"].as_str()).collect();
    assert_eq!(names, FIELDS);

    let field = |name: &str| fields.iter().find(|field| field["name"] == name).expect("the field");
    for name in FIELDS {
        let field = field(name);
        assert_eq!(field["channel_based"], true, "{name}");
        assert_eq!(
            field["locale_based"],
            json!(matches!(name, "title" | "description")),
            "{name}"
        );
        assert_eq!(field["name_key"], format!("{ADMIN_GROUP}.{name}"));
        // Every label is a text or a key the panel translates, never a raw key of this plugin.
        assert!(
            !field["title"].as_str().unwrap_or_default().starts_with("app."),
            "{}",
            field["title"]
        );
    }
    assert_eq!(field("merchant_key")["type"], "password");
    assert_eq!(field("merchant_salt")["type"], "password");
    assert_eq!(field("title")["validation"], "required_if:active,1");
    assert_eq!(field("sort")["validation"], "required_if:active,1|integer|min:1");
    assert_eq!(field("image")["validation"], "mimes:bmp,jpeg,jpg,png,webp");
    assert_eq!(field("merchant_salt")["default"], Value::Null);
    assert_eq!(field("merchant_key")["default"], Value::Null);

    // The environment's credentials stay out of the page.
    let text = response.text();
    assert!(!text.contains(KEY), "the environment's merchant key is not shown");
    assert!(!text.contains(SALT), "the environment's merchant salt is not shown");
    let values = &page["props"]["systemConfig"]["values"];
    assert_ne!(values[format!("{ADMIN_GROUP}.merchant_key")], KEY);
    assert_ne!(values[format!("{ADMIN_GROUP}.merchant_salt")], SALT);

    Ok(())
}

#[laravel::test(app = admin_configured_beside_offline)]
async fn the_panel_loads_and_saves_the_payu_settings(app: Application) -> laravel::Result<()> {
    let _http = PayU::default().fake();
    sell_in_inr().await?;
    let session = admin_session().await?;

    // What the store saved under the built-in method is what the panel loads.
    admin_setting("merchant_key", "stored-merchant-key").await?;
    admin_setting("title", "Stored title").await?;
    admin_setting("sort", "7").await?;

    let page = inertia_page(
        &app.get(format!("{}?channel=default&locale=en", payment_methods_page()))
            .with_session(session.clone())
            .await,
    );
    let values = &page["props"]["systemConfig"]["values"];
    assert_eq!(values[format!("{ADMIN_GROUP}.merchant_key")], "stored-merchant-key");
    assert_eq!(values[format!("{ADMIN_GROUP}.title")], "Stored title");
    assert_eq!(values[format!("{ADMIN_GROUP}.sort")], "7");

    // Saving through the panel writes the same rows, in the field's channel and locale.
    app.post(store_url())
        .with_session(session.clone())
        .json(json!({
            "channel": "default",
            "locale": "en",
            "sales": { "payment_methods": { "payu": {
                "active": 1,
                "title": "Saved title",
                "description": "Pay in rupees",
                "merchant_key": "saved-merchant-key",
                "merchant_salt": "saved-merchant-salt",
                "sandbox": 0,
                "sort": 5,
            } } },
        }))
        .await
        .assert_redirect()
        .assert_session_has(
            "success",
            json!(rusty_register::support::translator::trans(
                "admin::app.configuration.index.save-message",
                &[]
            )),
        );

    let rows = CoreConfig::query()
        .filter(CoreConfig::code.starts_with(format!("{ADMIN_GROUP}.")))
        .get()
        .await?;
    for code in ["title", "description"] {
        let matching: Vec<_> = rows.iter().filter(|row| stored(code)(row)).collect();
        assert_eq!(matching.len(), 1, "{code}");
        assert_eq!(matching[0].channel_code.as_deref(), Some("default"), "{code}");
        assert_eq!(matching[0].locale_code.as_deref(), Some("en"), "{code}");
    }
    for code in ["merchant_key", "merchant_salt", "sandbox", "sort"] {
        let matching: Vec<_> = rows.iter().filter(|row| stored(code)(row)).collect();
        assert_eq!(matching.len(), 1, "{code}");
        assert_eq!(matching[0].channel_code.as_deref(), Some("default"), "{code}");
        assert_eq!(matching[0].locale_code, None, "{code}");
    }

    // The method runs with what was saved.
    let settings = Settings::load().await?;
    assert!(settings.is_available());
    assert_eq!(
        settings
            .credentials
            .as_ref()
            .map(|credentials| credentials.key.as_str()),
        Some("saved-merchant-key")
    );
    assert!(!settings.sandbox);
    assert_eq!(settings.title, "Saved title");
    assert_eq!(settings.description, "Pay in rupees");
    assert_eq!(settings.sort, 5);

    let page = inertia_page(
        &app.get(format!("{}?channel=default&locale=en", payment_methods_page()))
            .with_session(session.clone())
            .await,
    );
    let values = &page["props"]["systemConfig"]["values"];
    assert_eq!(values[format!("{ADMIN_GROUP}.title")], "Saved title");
    assert_eq!(values[format!("{ADMIN_GROUP}.sandbox")], "0");

    // The fields' rules still hold, as the core applies them (`required_if:active,1` names a
    // top-level `active`, so only the panel's own form enforces it).
    app.post(store_url())
        .with_session(session.clone())
        .json(json!({
            "channel": "default",
            "locale": "en",
            "sales": { "payment_methods": { "payu": { "active": 1, "title": "", "sort": 0 } } },
        }))
        .await
        .assert_status(422)
        .assert_invalid(&[&format!("{ADMIN_GROUP}.sort")]);
    assert_eq!(Settings::load().await?.sort, 5);
    assert_eq!(Settings::load().await?.title, "Saved title");

    let product = product(&app, "250.00").await?;
    let (listed, _) = Shopper::new(&app).prepare(&product, false).await?;
    assert_eq!(listed, [offline::CODE, "payu"]);

    // Switching the method off in the panel, while the store's other method stays on, takes it
    // out of checkout, PAYU_ENABLED or not.
    app.post(store_url())
        .with_session(session)
        .json(json!({
            "channel": "default",
            "locale": "en",
            "sales": { "payment_methods": { "payu": { "active": 0 } } },
        }))
        .await
        .assert_redirect()
        .assert_session_has(
            "success",
            json!(rusty_register::support::translator::trans(
                "admin::app.configuration.index.save-message",
                &[]
            )),
        );
    assert!(!Settings::load().await?.is_available());

    let (listed, _) = Shopper::new(&app).prepare(&product, false).await?;
    assert_eq!(listed, [offline::CODE]);

    Ok(())
}

#[laravel::test(app = disabled)]
async fn saving_the_panel_does_not_enable_payu_without_the_environment(app: Application) -> laravel::Result<()> {
    let _http = PayU::default().fake();
    sell_in_inr().await?;

    app.post(store_url())
        .with_session(admin_session().await?)
        .json(json!({
            "channel": "default",
            "locale": "en",
            "sales": { "payment_methods": { "payu": {
                "active": 1,
                "title": "PayU",
                "merchant_key": "saved-merchant-key",
                "merchant_salt": "saved-merchant-salt",
                "sort": 3,
            } } },
        }))
        .await
        .assert_redirect();

    let settings = Settings::load().await?;
    assert!(settings.credentials.is_some());
    assert!(!settings.is_available(), "PAYU_ENABLED is still required");

    let product = product(&app, "250.00").await?;
    let shopper = Shopper::new(&app);
    let (listed, cart_id) = shopper.prepare(&product, false).await?;
    assert!(listed.is_empty(), "{listed:?}");
    shopper.choose("payu").await.assert_status(403);
    shopper.place_order_refused(cart_id).await?;

    Ok(())
}
