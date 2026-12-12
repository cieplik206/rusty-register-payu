//! The customer back from PayU's page: a success counts only once PayU's verification API
//! confirms it; a failure or a cancellation offers the payment again; forged and unknown
//! responses change nothing.

use laravel::testing::prelude::*;
use rusty_register_payu::models::{AttemptStatus, PayUNotification};
use serde_json::json;

use crate::mock::{Known, PayU, response, verifications};
use crate::support::{assert_settled, assert_unpaid, attempts_of, enabled, order_with_payu, product, sell_in_inr};

fn success(amount: &str, udf1: &str) -> Known {
    Known {
        status: "success",
        amount: amount.to_owned(),
        udf1: udf1.to_owned(),
        mihpayid: "403993715521937565".to_owned(),
        unmapped: "captured",
    }
}

#[laravel::test(app = enabled)]
async fn a_return_settles_the_order_once_payu_confirms_it(app: Application) -> laravel::Result<()> {
    let payu = PayU::default();
    let http = payu.fake();
    sell_in_inr().await?;
    let product = product(&app, "750.00").await?;
    let (shopper, page, order, payment) = order_with_payu(&app, &product).await?;
    let (_, form) = shopper.payment_form(&page).await;
    payu.knows(&form["txnid"], success("750.00", &form["udf1"]));

    let back = shopper
        .come_back("/payu/success", response(&form, "success", json!({})))
        .await;
    back.assert_redirect_contains(&format!("/payu/return/{}?result=success", payment.reference));
    assert_eq!(
        verifications(&http),
        1,
        "PayU was asked before the order counted as paid"
    );
    assert_settled(&order, &payment, &form["txnid"]).await?;

    let landing = shopper
        .get(&format!("/payu/return/{}?result=success", payment.reference))
        .await;
    landing.assert_redirect_contains("/checkout/onepage/success");
    assert_eq!(landing.session("order_id"), Some(&json!(order.id)));

    // The same response again: nothing more.
    shopper
        .come_back("/payu/success", response(&form, "success", json!({})))
        .await
        .assert_redirect();
    assert_settled(&order, &payment, &form["txnid"]).await?;

    // The paid page now leads to the confirmation.
    shopper
        .get(&page)
        .await
        .assert_redirect_contains("/checkout/onepage/success");

    Ok(())
}

#[laravel::test(app = enabled)]
async fn a_browser_success_payu_has_not_confirmed_pays_nothing_until_it_does(app: Application) -> laravel::Result<()> {
    let payu = PayU::default();
    let http = payu.fake();
    sell_in_inr().await?;
    let product = product(&app, "750.00").await?;
    let (shopper, page, order, payment) = order_with_payu(&app, &product).await?;
    let (_, form) = shopper.payment_form(&page).await;

    // PayU's verification API does not know the transaction yet.
    shopper
        .come_back("/payu/success", response(&form, "success", json!({})))
        .await
        .assert_redirect_contains("/payu/return/");
    assert_unpaid(&order, &payment).await?;
    assert_eq!(attempts_of(&payment).await?[0].state(), AttemptStatus::Pending);

    let waiting = shopper
        .get(&format!("/payu/return/{}?result=success", payment.reference))
        .await;
    waiting
        .assert_ok()
        .assert_see("Confirming your payment")
        .assert_see("http-equiv=\"refresh\"");

    // The payment page does not offer a second payment meanwhile.
    shopper.get(&page).await.assert_redirect_contains("/payu/return/");
    assert_eq!(attempts_of(&payment).await?.len(), 1);

    // PayU's API is down: still nothing paid.
    payu.go_down(true);
    app.travel(10.seconds());
    shopper
        .get(&format!("/payu/return/{}?result=success", payment.reference))
        .await
        .assert_ok()
        .assert_see("Confirming your payment");
    assert_unpaid(&order, &payment).await?;

    // PayU confirms: the next check settles the order.
    payu.go_down(false);
    payu.knows(&form["txnid"], success("750.00", &form["udf1"]));
    app.travel(10.seconds());
    shopper
        .get(&format!("/payu/return/{}?result=success", payment.reference))
        .await
        .assert_redirect_contains("/checkout/onepage/success");
    assert_settled(&order, &payment, &form["txnid"]).await?;
    assert!(verifications(&http) >= 3);

    Ok(())
}

#[laravel::test(app = enabled)]
async fn a_success_payu_reports_as_failed_or_for_another_amount_pays_nothing(app: Application) -> laravel::Result<()> {
    let payu = PayU::default();
    let _http = payu.fake();
    sell_in_inr().await?;
    let product = product(&app, "750.00").await?;
    let (shopper, page, order, payment) = order_with_payu(&app, &product).await?;
    let (_, form) = shopper.payment_form(&page).await;

    payu.knows(
        &form["txnid"],
        Known {
            status: "failure",
            amount: "750.00".to_owned(),
            udf1: form["udf1"].clone(),
            mihpayid: "1".to_owned(),
            unmapped: "failed",
        },
    );
    shopper
        .come_back("/payu/success", response(&form, "success", json!({})))
        .await
        .assert_redirect();
    assert_unpaid(&order, &payment).await?;
    assert_eq!(attempts_of(&payment).await?[0].state(), AttemptStatus::Failure);

    // The next form, which PayU confirms for less than the order.
    let (page_view, second) = shopper.payment_form(&page).await;
    page_view.assert_ok();
    assert_ne!(second["txnid"], form["txnid"]);
    payu.knows(&second["txnid"], success("1.00", &second["udf1"]));
    shopper
        .come_back("/payu/success", response(&second, "success", json!({})))
        .await
        .assert_redirect();
    assert_unpaid(&order, &payment).await?;
    assert_eq!(attempts_of(&payment).await?[1].state(), AttemptStatus::Rejected);

    shopper
        .get(&format!("/payu/return/{}?result=success", payment.reference))
        .await
        .assert_redirect_contains("/payu/pay/");

    Ok(())
}

#[laravel::test(app = enabled)]
async fn a_failure_or_a_cancellation_offers_the_payment_again(app: Application) -> laravel::Result<()> {
    let payu = PayU::default();
    let _http = payu.fake();
    sell_in_inr().await?;
    let product = product(&app, "750.00").await?;
    let (shopper, page, order, payment) = order_with_payu(&app, &product).await?;

    let (_, first) = shopper.payment_form(&page).await;
    let back = shopper
        .come_back("/payu/failure", response(&first, "failure", json!({})))
        .await;
    back.assert_redirect_contains("?result=failure");
    let to_page = shopper
        .get(&format!("/payu/return/{}?result=failure", payment.reference))
        .await;
    to_page.assert_redirect_contains(&page);
    let (again, second) = shopper.payment_form(&page).await;
    again.assert_see("Payment failed. Please try again.");
    assert!(
        !again.text().contains("payu_payment_form').submit()"),
        "no automatic post after a failure"
    );
    assert_ne!(second["txnid"], first["txnid"]);

    let back = shopper
        .come_back(
            "/payu/cancel",
            response(&second, "failure", json!({ "unmappedstatus": "userCancelled" })),
        )
        .await;
    back.assert_redirect_contains("?result=cancel");
    shopper
        .get(&format!("/payu/return/{}?result=cancel", payment.reference))
        .await
        .assert_redirect_contains(&page);
    let (again, third) = shopper.payment_form(&page).await;
    again.assert_see("Payment was cancelled. You can try again.");
    assert_ne!(third["txnid"], second["txnid"]);

    let states: Vec<AttemptStatus> = attempts_of(&payment)
        .await?
        .iter()
        .map(|attempt| attempt.state())
        .collect();
    assert_eq!(
        states,
        [AttemptStatus::Failure, AttemptStatus::Cancelled, AttemptStatus::Opened]
    );
    assert_unpaid(&order, &payment).await?;

    Ok(())
}

#[laravel::test(app = enabled)]
async fn forged_or_unknown_responses_change_nothing(app: Application) -> laravel::Result<()> {
    let payu = PayU::default();
    let http = payu.fake();
    sell_in_inr().await?;
    let product = product(&app, "750.00").await?;
    let (shopper, page, order, payment) = order_with_payu(&app, &product).await?;
    let (_, form) = shopper.payment_form(&page).await;

    // A hash that is not PayU's.
    let mut forged = response(&form, "success", json!({}));
    forged["hash"] = json!("0".repeat(128));
    let back = shopper.come_back("/payu/success", forged).await;
    back.assert_redirect_contains("/payu/unmatched?reason=hash");
    let cart = shopper.get("/payu/unmatched?reason=hash").await;
    cart.assert_redirect_contains("/checkout/cart");
    assert_eq!(
        cart.session("error"),
        Some(&json!("Payment verification failed. Hash mismatch."))
    );

    // A response tampered with after PayU signed it.
    let mut tampered = response(&form, "success", json!({}));
    tampered["amount"] = json!("1.00");
    shopper
        .come_back("/payu/success", tampered)
        .await
        .assert_redirect_contains("reason=hash");

    // A transaction of the built-in method, from before the plugin.
    let mut legacy = form.clone();
    legacy.insert("txnid".to_owned(), "PAYU_6758a1b2c3d4e".to_owned());
    shopper
        .come_back("/payu/success", response(&legacy, "success", json!({})))
        .await
        .assert_redirect_contains("/payu/unmatched?reason=unknown");

    assert_unpaid(&order, &payment).await?;
    assert_eq!(attempts_of(&payment).await?[0].state(), AttemptStatus::Opened);
    assert_eq!(
        verifications(&http),
        0,
        "nothing is asked about responses that are not PayU's"
    );

    let outcomes: Vec<String> = PayUNotification::query()
        .order_by(PayUNotification::id.asc())
        .get()
        .await?
        .into_iter()
        .map(|notification| notification.outcome)
        .collect();
    assert_eq!(outcomes, ["invalid_hash", "invalid_hash", "unknown_transaction"]);

    Ok(())
}
