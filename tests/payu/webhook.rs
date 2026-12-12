//! PayU's webhook: a signed, matching success settles the order once however often and however
//! concurrently it is reported; anything else leaves the order unpaid.

use laravel::testing::prelude::*;
use rusty_register::models::sales::Order;
use rusty_register_payu::models::AttemptStatus;
use serde_json::json;

use crate::mock::{Known, PayU, response, sign, verifications};
use crate::support::{
    assert_settled, assert_unpaid, attempts_of, comments_of, enabled, fresh_order, invoices_of, order_with_payu,
    product, sell_in_inr, transactions_of, webhook, without_keys,
};

#[laravel::test(app = enabled)]
async fn a_signed_success_settles_the_order_once(app: Application) -> laravel::Result<()> {
    let payu = PayU::default();
    let http = payu.fake();
    sell_in_inr().await?;
    let product = product(&app, "999.99").await?;
    let (shopper, page, order, payment) = order_with_payu(&app, &product).await?;
    let (_, form) = shopper.payment_form(&page).await;
    let report = response(&form, "success", json!({}));

    let answer = webhook(&app, report.clone()).await;
    answer.assert_ok();
    assert_eq!(answer.json()["status"], "settled");
    assert_settled(&order, &payment, &form["txnid"]).await?;
    assert_eq!(
        verifications(&http),
        0,
        "a webhook signed with the salt is PayU's own word"
    );

    let comments = comments_of(&order).await?;
    assert!(
        comments.iter().any(|comment| comment.contains(&form["txnid"])),
        "{comments:?}"
    );

    // PayU sends it again, and the customer comes back too.
    let again = webhook(&app, report.clone()).await;
    again.assert_ok();
    assert_eq!(again.json()["status"], "already_paid");
    shopper.come_back("/payu/success", report).await.assert_redirect();
    assert_settled(&order, &payment, &form["txnid"]).await?;

    Ok(())
}

#[laravel::test(app = enabled)]
async fn concurrent_reports_of_one_payment_settle_it_once(app: Application) -> laravel::Result<()> {
    let payu = PayU::default();
    let _http = payu.fake();
    sell_in_inr().await?;
    let product = product(&app, "640.00").await?;
    let (shopper, page, order, payment) = order_with_payu(&app, &product).await?;
    let (_, form) = shopper.payment_form(&page).await;
    payu.knows(
        &form["txnid"],
        Known {
            status: "success",
            amount: "640.00".to_owned(),
            udf1: form["udf1"].clone(),
            mihpayid: "403993715521937565".to_owned(),
            unmapped: "captured",
        },
    );
    let report = response(&form, "success", json!({}));

    let (first, second, third, browser) = tokio::join!(
        webhook(&app, report.clone()),
        webhook(&app, report.clone()),
        webhook(&app, report.clone()),
        shopper.come_back("/payu/success", report.clone()),
    );
    for answer in [&first, &second, &third] {
        answer.assert_ok();
    }
    browser.assert_redirect();

    let statuses: Vec<String> = [&first, &second, &third]
        .iter()
        .map(|answer| answer.json()["status"].as_str().unwrap_or_default().to_owned())
        .collect();
    assert!(
        statuses.iter().filter(|status| *status == "settled").count() <= 1,
        "{statuses:?}"
    );
    assert_settled(&order, &payment, &form["txnid"]).await?;

    Ok(())
}

#[laravel::test(app = enabled)]
async fn refused_reports_leave_the_order_unpaid(app: Application) -> laravel::Result<()> {
    let payu = PayU::default();
    let _http = payu.fake();
    sell_in_inr().await?;
    let product = product(&app, "500.00").await?;
    let (shopper, page, order, payment) = order_with_payu(&app, &product).await?;
    let (_, form) = shopper.payment_form(&page).await;

    // Not PayU's hash.
    let mut forged = response(&form, "success", json!({}));
    forged["hash"] = json!("deadbeef");
    let answer = webhook(&app, forged).await;
    answer.assert_status(400);
    assert_eq!(answer.json()["status"], "invalid_hash");
    webhook(&app, json!({})).await.assert_status(400);

    // Signed for another merchant account.
    let mut other_account = response(&form, "success", json!({}));
    other_account["key"] = json!("another-merchant");
    let answer = webhook(&app, sign(other_account)).await;
    answer.assert_status(400);
    assert_eq!(answer.json()["status"], "invalid_account");

    // A transaction no order of the store has.
    let mut stranger = form.clone();
    stranger.insert("txnid".to_owned(), "RR999999T1ABCDEF".to_owned());
    let answer = webhook(&app, response(&stranger, "success", json!({}))).await;
    answer.assert_ok();
    assert_eq!(answer.json()["status"], "unknown_transaction");

    // A failure and a pending payment are only noted.
    let answer = webhook(&app, response(&form, "pending", json!({}))).await;
    assert_eq!(answer.json()["status"], "recorded");
    assert_eq!(attempts_of(&payment).await?[0].state(), AttemptStatus::Pending);
    assert_unpaid(&order, &payment).await?;

    // Paid, but not for this order: less money, another cart, another currency.
    for overrides in [
        json!({ "amount": "499.99" }),
        json!({ "udf1": "424242" }),
        json!({ "currency": "USD" }),
    ] {
        let answer = webhook(&app, response(&form, "success", overrides.clone())).await;
        answer.assert_ok();
        assert_eq!(answer.json()["status"], "rejected", "{overrides}");
    }
    assert_eq!(attempts_of(&payment).await?[0].state(), AttemptStatus::Rejected);
    assert_unpaid(&order, &payment).await?;

    Ok(())
}

#[laravel::test(app = enabled)]
async fn a_second_payment_of_a_paid_order_is_left_for_a_refund(app: Application) -> laravel::Result<()> {
    let payu = PayU::default();
    let _http = payu.fake();
    sell_in_inr().await?;
    let product = product(&app, "300.00").await?;
    let (shopper, page, order, payment) = order_with_payu(&app, &product).await?;

    let (_, first) = shopper.payment_form(&page).await;
    shopper
        .come_back("/payu/failure", response(&first, "failure", json!({})))
        .await
        .assert_redirect();
    let (_, second) = shopper.payment_form(&page).await;

    webhook(&app, response(&second, "success", json!({}))).await.assert_ok();
    assert_settled(&order, &payment, &second["txnid"]).await?;

    // The first attempt turns out paid after all.
    let late = webhook(&app, response(&first, "success", json!({}))).await;
    late.assert_ok();
    assert_eq!(late.json()["status"], "second_payment");
    assert_settled(&order, &payment, &second["txnid"]).await?;
    let comments = comments_of(&order).await?;
    assert!(
        comments
            .iter()
            .any(|comment| comment.contains("second payment") && comment.contains(&first["txnid"])),
        "{comments:?}"
    );

    Ok(())
}

#[laravel::test(app = enabled)]
async fn a_payment_of_a_canceled_order_is_noted_not_invoiced(app: Application) -> laravel::Result<()> {
    let payu = PayU::default();
    let _http = payu.fake();
    sell_in_inr().await?;
    let product = product(&app, "300.00").await?;
    let (shopper, page, order, payment) = order_with_payu(&app, &product).await?;
    let (_, form) = shopper.payment_form(&page).await;

    laravel::model::update!(Order::query().filter(Order::id.eq(order.id)) {
        status: Order::STATUS_CANCELED.to_owned(),
    })
    .await?;

    webhook(&app, response(&form, "success", json!({}))).await.assert_ok();

    let payment = crate::support::fresh_payment(&payment).await?;
    assert!(payment.is_paid());
    assert_eq!(
        fresh_order(&order).await?.status.as_deref(),
        Some(Order::STATUS_CANCELED)
    );
    assert!(invoices_of(&order).await?.is_empty());
    assert!(transactions_of(&order).await?.is_empty());
    assert!(
        comments_of(&order)
            .await?
            .iter()
            .any(|comment| comment.contains("after it was canceled"))
    );

    Ok(())
}

#[laravel::test(app = without_keys)]
async fn without_credentials_nothing_can_be_checked(app: Application) -> laravel::Result<()> {
    let answer = webhook(
        &app,
        json!({ "txnid": "RR1T1ABCDEF", "status": "success", "hash": "x" }),
    )
    .await;
    answer.assert_status(503);
    assert_eq!(answer.json()["status"], "not_configured");

    Ok(())
}
