//! The installed plugin in the host: off by default, then a simple product bought through the
//! storefront's checkout and PayU India's stand-in, on the host's migrated PostgreSQL database.

#![recursion_limit = "256"]

#[path = "../../tests/payu/mock.rs"]
#[allow(dead_code)]
mod mock;
#[path = "../../tests/payu/support.rs"]
#[allow(dead_code)]
mod support;

use laravel::testing::prelude::*;
use rusty_register::models::sales::Order;
use serde_json::json;

use mock::{PayU, response};
use support::{Shopper, assert_settled, order_with_payu, payu_envs, product, sell_in_inr, webhook};

fn host(envs: Vec<(String, String)>) -> Application {
    let database = std::env::var("TEST_DATABASE_URL").ok();

    host::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs(database.iter().map(|url| ("DATABASE_URL", url.as_str())))
        .with_envs([
            ("APP_ENV", "testing"),
            ("BCRYPT_ROUNDS", "4"),
            ("BROADCAST_CONNECTION", "discard"),
            ("CACHE_STORE", "memory"),
            ("FEATURE_STORE", "memory"),
            ("MAIL_MAILER", "log"),
            ("OTEL_SDK_DISABLED", "true"),
            ("QUEUE_CONNECTION", "sync"),
            ("SEARCH_ENGINE", "database"),
            ("SESSION_DRIVER", "memory"),
            ("SMS_SENDER", "log"),
            ("WORKFLOW_STORE", "memory"),
        ])
        .with_envs(envs)
        .refresh_database()
        .seed_once(rusty_register::seeders::bagisto)
        .create()
}

/// The host as installed: no `PAYU_*` settings at all.
fn installed() -> Application {
    host(vec![("APP_CURRENCY".into(), "INR".into())])
}

/// Enabled, with fictional credentials and PayU's stand-in.
fn enabled() -> Application {
    host(payu_envs(&[]))
}

#[laravel::test(app = installed)]
async fn the_installed_plugin_stays_out_of_checkout_until_enabled(app: Application) -> laravel::Result<()> {
    let http = PayU::default().fake();
    app.assert_database_count("payu_payments", 0).await;
    sell_in_inr().await?;
    let product = product(&app, "199.00").await?;
    let shopper = Shopper::new(&app);

    let (listed, _) = shopper.prepare(&product, false).await?;
    assert!(!listed.iter().any(|code| code == "payu"), "{listed:?}");
    shopper.choose("payu").await.assert_status(403);

    shopper.choose("cashondelivery").await.assert_ok();
    let next = shopper.place_order().await?;
    assert!(next.contains("/checkout/onepage/success"), "{next}");
    http.assert_nothing_sent();

    Ok(())
}

#[laravel::test(app = enabled)]
async fn a_simple_product_is_bought_with_payu(app: Application) -> laravel::Result<()> {
    let payu = PayU::default();
    let _http = payu.fake();
    sell_in_inr().await?;
    let product = product(&app, "199.00").await?;

    let (shopper, page, order, payment) = order_with_payu(&app, &product).await?;
    let (_, form) = shopper.payment_form(&page).await;
    assert_eq!(form["amount"], "199.00");

    webhook(&app, response(&form, "success", json!({}))).await.assert_ok();
    shopper
        .get(&format!("/payu/return/{}", payment.reference))
        .await
        .assert_redirect_contains("/checkout/onepage/success");

    assert_settled(&order, &payment, &form["txnid"]).await?;
    let order = Order::find_or_fail(order.id).await?;
    println!(
        "EVIDENCE scenario=host-purchase order=#{} status={} txnid={}",
        order.increment_id,
        order.status.unwrap_or_default(),
        form["txnid"]
    );

    Ok(())
}
