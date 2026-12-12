//! Installed, switched off, without credentials, outside rupees, configured through the store's
//! existing admin configuration: when checkout lists PayU and when it does not.

use laravel::testing::prelude::*;
use rusty_register::models::sales::Order;
use rusty_register::payment::gateways::Gateway;
use rusty_register_payu::PayUGateway;
use rusty_register_payu::payments;
use rusty_register_payu::settings::Settings;

use crate::mock::{KEY, PayU};
use crate::offline;
use crate::support::{
    Shopper, admin_configured, admin_setting, disabled, disabled_beside_offline, enabled, in_dollars,
    in_dollars_beside_offline, product, sell_in_inr, without_keys,
};

#[laravel::test(app = disabled)]
async fn reports_can_name_payments_without_a_stored_title(_app: Application) -> laravel::Result<()> {
    let core = rusty_register::support::core::load().await?;
    assert_eq!(rusty_register::payment::display_title(&core, "payu", None), "PayU");
    assert!(!rusty_register::payment::is_offline("payu"));
    Ok(())
}

#[laravel::test(app = disabled)]
async fn installed_but_not_enabled_it_stays_out_of_checkout(app: Application) -> laravel::Result<()> {
    let http = PayU::default().fake();
    app.assert_database_count("payu_payments", 0).await;
    app.assert_database_count("payu_attempts", 0).await;
    app.assert_database_count("payu_notifications", 0).await;
    sell_in_inr().await?;
    let product = product(&app, "499.00").await?;
    let shopper = Shopper::new(&app);

    // PayU is the store's only payment package, and it is off: checkout offers nothing.
    let (listed, cart_id) = shopper.prepare(&product, false).await?;
    assert!(listed.is_empty(), "{listed:?}");

    // Neither the disabled method nor one no package registers is accepted, and no order is
    // placed without a method.
    shopper.choose("payu").await.assert_status(403);
    shopper.choose("cashondelivery").await.assert_status(403);
    shopper.place_order_refused(cart_id).await?;
    app.assert_database_count("orders", 0).await;
    app.assert_database_count("payu_payments", 0).await;
    http.assert_nothing_sent();

    Ok(())
}

#[laravel::test(app = disabled_beside_offline)]
async fn installed_but_not_enabled_it_leaves_another_method_alone(app: Application) -> laravel::Result<()> {
    let http = PayU::default().fake();
    sell_in_inr().await?;
    let product = product(&app, "499.00").await?;
    let shopper = Shopper::new(&app);

    let (listed, _) = shopper.prepare(&product, false).await?;
    assert_eq!(listed, [offline::CODE]);
    shopper.choose("payu").await.assert_status(403);

    shopper.choose(offline::CODE).await.assert_ok();
    let next = shopper.place_order().await?;
    assert!(next.contains("/checkout/onepage/success"), "{next}");
    app.assert_database_count("orders", 1).await;
    app.assert_database_count("payu_payments", 0).await;

    // The order a disabled PayU is asked to open is refused, which rolls back the core's placement.
    let order = Order::query().first().await?.expect("the order");
    assert!(PayUGateway.checkout_redirect(&order).await.is_err());
    app.assert_database_count("payu_payments", 0).await;
    http.assert_nothing_sent();

    Ok(())
}

#[laravel::test(app = without_keys)]
async fn without_a_merchant_key_and_salt_it_is_not_offered(app: Application) -> laravel::Result<()> {
    sell_in_inr().await?;
    let product = product(&app, "499.00").await?;
    let shopper = Shopper::new(&app);

    let (listed, cart_id) = shopper.prepare(&product, false).await?;
    assert!(listed.is_empty(), "{listed:?}");
    shopper.choose("payu").await.assert_status(403);
    shopper.place_order_refused(cart_id).await?;
    assert!(!Settings::load().await?.is_available());

    Ok(())
}

#[laravel::test(app = in_dollars)]
async fn a_store_that_does_not_sell_in_rupees_is_not_offered_payu(app: Application) -> laravel::Result<()> {
    // The installer's store sells in US dollars.
    let product = product(&app, "20.00").await?;
    let shopper = Shopper::new(&app);

    let (listed, cart_id) = shopper.prepare(&product, false).await?;
    assert!(listed.is_empty(), "{listed:?}");
    shopper.choose("payu").await.assert_status(403);
    shopper.choose("cashondelivery").await.assert_status(403);
    shopper.place_order_refused(cart_id).await?;
    app.assert_database_count("orders", 0).await;

    Ok(())
}

#[laravel::test(app = in_dollars_beside_offline)]
async fn payu_refuses_an_order_that_is_not_in_rupees(app: Application) -> laravel::Result<()> {
    let product = product(&app, "20.00").await?;
    let shopper = Shopper::new(&app);

    let (listed, _) = shopper.prepare(&product, false).await?;
    assert_eq!(listed, [offline::CODE]);
    shopper.choose("payu").await.assert_status(403);

    shopper.choose(offline::CODE).await.assert_ok();
    shopper.place_order().await?;
    let order = Order::query().first().await?.expect("the order");
    let refused = PayUGateway.checkout_redirect(&order).await.unwrap_err().to_string();
    assert!(refused.contains("USD"), "{refused}");
    app.assert_database_count("payu_payments", 0).await;

    Ok(())
}

#[laravel::test(app = enabled)]
async fn enabled_it_is_listed_with_its_title_logo_and_position(app: Application) -> laravel::Result<()> {
    sell_in_inr().await?;
    let product = product(&app, "499.00").await?;
    let shopper = Shopper::new(&app);

    let (listed, _) = shopper.prepare(&product, false).await?;
    assert_eq!(listed, ["payu"]);

    let listing = PayUGateway.listing().await?;
    assert_eq!(listing.title, "PayU");
    assert_eq!(
        listing.description,
        "Pay securely using Credit Card, Debit Card, Net Banking, UPI & Wallets via PayU"
    );
    assert_eq!(listing.sort, 3);
    assert!(
        listing.image.contains("/vendor/payu/images/payu.png"),
        "{}",
        listing.image
    );
    app.get("/vendor/payu/images/payu.png").await.assert_ok();

    // Chosen at checkout, the cart's payment carries the method's title.
    shopper.choose("payu").await.assert_ok();
    let cart = rusty_register::models::checkout::Cart::query()
        .order_by(rusty_register::models::checkout::Cart::id.desc())
        .first()
        .await?
        .expect("the cart");
    let payment = cart.payment().first().await?.expect("the cart's payment");
    assert_eq!(payment.method, "payu");
    assert_eq!(payment.method_title.as_deref(), Some("PayU"));

    Ok(())
}

#[laravel::test(app = admin_configured)]
async fn the_admin_configuration_of_the_built_in_method_keeps_working(app: Application) -> laravel::Result<()> {
    let _http = PayU::default().fake();
    sell_in_inr().await?;

    // Nothing saved: not offered, and no placeholder is taken for a credential.
    assert!(!Settings::load().await?.is_available());

    admin_setting("active", "1").await?;
    admin_setting("merchant_key", "stored-merchant-key").await?;
    admin_setting("merchant_salt", "stored-merchant-salt").await?;
    admin_setting("sandbox", "0").await?;
    admin_setting("title", "UPI, cards and net banking").await?;
    admin_setting("sort", "7").await?;

    let settings = Settings::load().await?;
    assert!(settings.is_available());
    assert_eq!(
        settings
            .credentials
            .as_ref()
            .map(|credentials| credentials.key.as_str()),
        Some("stored-merchant-key")
    );
    assert!(!settings.sandbox);
    assert_eq!(settings.payment_url, "https://secure.payu.in/_payment");
    assert_eq!(
        settings.verify_url,
        "https://info.payu.in/merchant/postservice.php?form=2"
    );
    assert_eq!(settings.title, "UPI, cards and net banking");
    assert_eq!(settings.sort, 7);

    let product = product(&app, "250.00").await?;
    let shopper = Shopper::new(&app);
    let (listed, _) = shopper.prepare(&product, false).await?;
    assert!(listed.iter().any(|code| code == "payu"), "{listed:?}");

    // The store's switch in the admin panel still turns the method off.
    admin_setting("active", "").await?;
    assert!(!Settings::load().await?.is_available());
    let (listed, _) = Shopper::new(&app).prepare(&product, false).await?;
    assert!(!listed.iter().any(|code| code == "payu"), "{listed:?}");

    Ok(())
}

#[laravel::test(app = enabled)]
async fn the_environment_wins_over_the_admin_configuration(app: Application) -> laravel::Result<()> {
    let _ = &app;
    admin_setting("merchant_key", "stored-merchant-key").await?;
    admin_setting("sandbox", "0").await?;

    let settings = Settings::load().await?;
    assert_eq!(
        settings
            .credentials
            .as_ref()
            .map(|credentials| credentials.key.as_str()),
        Some(KEY)
    );
    assert!(settings.sandbox);
    assert!(format!("{:?}", settings.credentials).contains(KEY));
    assert!(
        !format!("{:?}", settings.credentials).contains("salt"),
        "the salt is never printed"
    );

    // No order: nothing to open.
    assert!(payments::by_reference("missing").await?.is_none());

    Ok(())
}
