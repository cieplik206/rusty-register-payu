//! From the cart to PayU's page: the order placed once by the core's checkout, the stable local
//! payment page, the form and its hash, for a cart and for "buy now".

use laravel::testing::prelude::*;
use rusty_register::models::sales::Order;
use rusty_register::payment::gateways::Gateway;
use rusty_register_payu::PayUGateway;
use rusty_register_payu::models::PayUPayment;
use rusty_register_payu::pay_u::sha512_hex;

use crate::mock::{KEY, PAYMENT_URL, PayU, SALT};
use crate::support::{Shopper, attempts_of, enabled, order_with_payu, path_of, payment_of, product, sell_in_inr};

#[laravel::test(app = enabled)]
async fn a_cart_becomes_one_order_waiting_on_a_stable_payment_page(app: Application) -> laravel::Result<()> {
    let http = PayU::default().fake();
    sell_in_inr().await?;
    let product = product(&app, "1234.56").await?;

    let (shopper, page, order, payment) = order_with_payu(&app, &product).await?;

    assert_eq!(Order::query().count().await?, 1);
    assert_eq!(order.status.as_deref(), Some(Order::STATUS_PENDING_PAYMENT));
    assert_eq!(
        order.payment().first().await?.map(|payment| payment.method).as_deref(),
        Some("payu")
    );
    assert_eq!(page, format!("/payu/pay/{}", payment.reference));
    assert_eq!(payment.amount, 123456);
    assert_eq!(payment.currency, "INR");
    assert_eq!(payment.cart_id, order.cart_id);

    // The core asks again for the same order: the same payment and page.
    let again = PayUGateway.checkout_redirect(&order).await?;
    assert_eq!(path_of(&again), page);
    assert_eq!(PayUPayment::query().count().await?, 1);

    // The page posts the order's form to PayU, the same form however often it is opened.
    let (response, form) = shopper.payment_form(&page).await;
    response.assert_see(PAYMENT_URL).assert_see("1234.56");
    assert_eq!(form["key"], KEY);
    assert_eq!(form["amount"], "1234.56");
    assert_eq!(form["productinfo"], format!("Order #{}", order.increment_id));
    assert_eq!(form["email"], "shopper@example.test");
    assert_eq!(form["firstname"], "Asha");
    assert_eq!(form["phone"], "9000000000");
    assert_eq!(form["udf1"], order.cart_id.unwrap().to_string());
    assert!(form["surl"].ends_with("/payu/success"), "{}", form["surl"]);
    assert!(form["furl"].ends_with("/payu/failure"), "{}", form["furl"]);
    assert!(form["curl"].ends_with("/payu/cancel"), "{}", form["curl"]);
    assert!(form["txnid"].len() <= 25 && form["txnid"].chars().all(|c| c.is_ascii_alphanumeric()));
    let expected = sha512_hex(&format!(
        "{KEY}|{}|1234.56|{}|Asha|shopper@example.test|{}||||||||||{SALT}",
        form["txnid"], form["productinfo"], form["udf1"]
    ));
    assert_eq!(form["hash"], expected);

    let (_, again) = shopper.payment_form(&page).await;
    assert_eq!(again["txnid"], form["txnid"]);
    assert_eq!(attempts_of(&payment).await?.len(), 1);

    // An unknown reference is not a page.
    shopper.get("/payu/pay/not-a-payment").await.assert_status(404);

    // The built-in method's redirect, from a checkout page opened before the move, places nothing
    // and sends the customer back to checkout.
    shopper
        .get("/payu/redirect")
        .await
        .assert_redirect_contains("/checkout/onepage");
    assert_eq!(attempts_of(&payment).await?.len(), 1);
    http.assert_nothing_sent();

    Ok(())
}

#[laravel::test(app = enabled)]
async fn buy_now_places_one_order_and_leaves_the_basket(app: Application) -> laravel::Result<()> {
    let _http = PayU::default().fake();
    sell_in_inr().await?;
    let in_basket = product(&app, "100.00").await?;
    let bought_now = product(&app, "300.00").await?;
    let shopper = Shopper::new(&app);

    // Something already in the regular basket.
    shopper
        .post_json(
            &rusty_register::support::routes::url("shop.api.checkout.cart.store", vec![])?,
            serde_json::json!({ "product_id": in_basket.id, "quantity": 1 }),
        )
        .await
        .assert_ok();

    let (listed, cart_id) = shopper.prepare(&bought_now, true).await?;
    assert!(listed.iter().any(|code| code == "payu"), "{listed:?}");
    shopper.choose("payu").await.assert_ok();
    let page = shopper.place_order().await?;
    assert!(page.contains("/payu/pay/"), "{page}");

    let order = Order::query()
        .filter(Order::cart_id.eq(cart_id as i32))
        .first()
        .await?
        .expect("the order");
    assert_eq!(Order::query().count().await?, 1);
    let payment = payment_of(&order).await?;
    assert_eq!(payment.amount, 30000);

    // The buy now cart is done with; the basket keeps its product.
    let basket = rusty_register::models::checkout::Cart::query()
        .filter(rusty_register::models::checkout::Cart::is_active.eq(Some(true)))
        .get()
        .await?;
    assert_eq!(basket.len(), 1);
    assert_ne!(basket[0].id, cart_id);
    assert!(
        basket[0]
            .items()
            .get()
            .await?
            .iter()
            .any(|item| item.product_id == in_basket.id)
    );

    Ok(())
}
