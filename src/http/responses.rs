//! `POST /payu/success`, `/payu/failure` and `/payu/cancel`: the customer's browser, back from
//! PayU's page with PayU's signed response. A failure or a cancellation is taken note of; a
//! success is checked with PayU's verification API before the order counts as paid. The customer
//! then goes on to the return page, where their session is available again.

use laravel::prelude::*;
use rusty_register::http::handlers::shop::input;

use super::returns;
use crate::pay_u::Response as PayUResponse;
use crate::payments::{self, Outcome, Source};

pub async fn success() -> laravel::Result<Response> {
    respond(Source::Success).await
}

pub async fn failure() -> laravel::Result<Response> {
    respond(Source::Failure).await
}

pub async fn cancel() -> laravel::Result<Response> {
    respond(Source::Cancel).await
}

async fn respond(source: Source) -> laravel::Result<Response> {
    let response = PayUResponse::from_input(&input());
    let received = payments::receive(source, &response).await?;

    let reason = match received.outcome {
        Outcome::InvalidHash | Outcome::InvalidAccount | Outcome::NotConfigured => Some("hash"),
        Outcome::Unknown => Some("unknown"),
        _ => None,
    };

    let url = match (reason, &received.payment) {
        (None, Some(payment)) => route!(
            returns::show,
            reference = payment.reference.as_str(),
            result = source.as_str()
        )?,
        (reason, _) => route!(returns::unmatched, reason = reason.unwrap_or("unknown"))?,
    };

    Ok(Redirect::to(url).into_response())
}
