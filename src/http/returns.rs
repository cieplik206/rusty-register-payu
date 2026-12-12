//! `GET /payu/return/{reference}`: where the customer lands after PayU. The order counts as paid
//! only once PayU confirmed it, by its webhook or its verification API, which this page asks
//! about an open attempt. While PayU has not confirmed a payment the customer waits here; after a
//! failure or a cancellation they go back to the payment page to try again.

use laravel::prelude::*;
use rusty_register::http::handlers::shop::input;
use rusty_register::models::sales::Order;
use serde_json::json;

use super::{pay, to_success};
use crate::lang;
use crate::models::{AttemptStatus, PayUAttempt};
use crate::payments;

/// How often the page asks PayU about the same attempt.
const CHECK_EVERY_SECONDS: i64 = 5;

/// How long after its form was opened an attempt the customer reported paid is waited for.
const WAIT_FOR_SECONDS: i64 = 30 * 60;

pub async fn show(Params(reference): Params<String>, session: Session) -> laravel::Result<Response> {
    let payment = payments::by_reference(&reference).await?.or_abort(404)?;

    if payment.is_paid() {
        return to_success(&session, &payment);
    }

    let result = input()["result"].as_str().unwrap_or_default().to_owned();

    if let Some(attempt) = payments::latest_attempt(payment.id).await?
        && attempt.state().is_open()
        && age(attempt.checked_at.as_ref()).is_none_or(|age| age >= CHECK_EVERY_SECONDS)
        && payments::confirm(payment.id, attempt.id).await?.is_paid()
    {
        return to_success(&session, &payment);
    }

    let payment = payments::by_reference(&reference).await?.or_abort(404)?;
    if payment.is_paid() {
        return to_success(&session, &payment);
    }

    let Some(attempt) = payments::latest_attempt(payment.id).await? else {
        return to_payment_page(&reference, None, &session);
    };

    match attempt.state() {
        AttemptStatus::Pending | AttemptStatus::Success => wait(&reference, &payment, &result).await,
        AttemptStatus::Opened if result == "success" && waited_for(&attempt) < WAIT_FOR_SECONDS => {
            wait(&reference, &payment, &result).await
        }
        AttemptStatus::Opened => {
            let message = match result.as_str() {
                "cancel" => Some("payment-cancelled"),
                "failure" => Some("payment-failed"),
                "success" => Some("payment-pending"),
                _ => None,
            };
            to_payment_page(&reference, message, &session)
        }
        AttemptStatus::Cancelled => to_payment_page(&reference, Some("payment-cancelled"), &session),
        AttemptStatus::Failure => to_payment_page(&reference, Some("payment-failed"), &session),
        AttemptStatus::Rejected => to_payment_page(&reference, Some("payment-mismatch"), &session),
    }
}

/// `GET /payu/unmatched`: a response PayU sent back that names no payment of the store, or whose
/// hash is not PayU's. The customer goes to their cart with the reason.
pub async fn unmatched(session: Session) -> laravel::Result<Response> {
    let key = match input()["reason"].as_str() {
        Some("hash") => "app.response.hash-mismatch",
        _ => "app.response.unknown-transaction",
    };

    session.flash("error", lang::get(key));

    Ok(rusty_register::support::routes::redirect("shop.checkout.cart.index")?.into_response())
}

/// The built-in method's `GET /payu/redirect`, which a checkout page opened before the move may
/// still send the customer to. It no longer places anything: the customer goes back to checkout,
/// where placing the order opens its payment page.
pub async fn earlier_redirect() -> laravel::Result<Response> {
    Ok(rusty_register::support::routes::redirect("shop.checkout.onepage.index")?.into_response())
}

fn to_payment_page(reference: &str, message: Option<&str>, session: &Session) -> laravel::Result<Response> {
    if let Some(message) = message {
        session.flash("payu_message", message.to_owned());
    }

    Ok(Redirect::to(route!(pay::show, reference)?).into_response())
}

/// The page that waits for PayU's confirmation, asking again on its own.
async fn wait(reference: &str, payment: &crate::models::PayUPayment, result: &str) -> laravel::Result<Response> {
    let order = Order::find_or_fail(payment.order_key()).await?;
    let again = if result.is_empty() {
        route!(show, reference)?
    } else {
        route!(show, reference = reference, result = result)?
    };

    Ok(view(
        "payu::wait",
        json!({
            "lang": lang::all(),
            "title": lang::get("app.wait.title"),
            "message": lang::get_with("app.wait.message", &[("order", &order.increment_id)]),
            "again_url": again,
            "refresh_seconds": CHECK_EVERY_SECONDS + 1,
            "store_url": rusty_register::support::routes::url("shop.home.index", vec![])?,
        }),
    )
    .into_response())
}

/// Seconds since the instant.
fn age(instant: Option<&laravel::time::Timestamp>) -> Option<i64> {
    instant.map(|instant| laravel::now().timestamp().as_second() - instant.as_second())
}

fn waited_for(attempt: &PayUAttempt) -> i64 {
    age(attempt.created_at.as_ref()).unwrap_or(0)
}
