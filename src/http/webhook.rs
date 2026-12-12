//! `POST /payu/webhook`: PayU's server-to-server report of a transaction. It settles the order only
//! when the hash is PayU's for the store's merchant key and salt, the `txnid` is one of the
//! order's attempts, and the status, amount, cart and currency match. A `500` makes PayU send the
//! report again; a refused report is answered `400` and changes nothing.

use laravel::prelude::*;
use rusty_register::http::handlers::shop::input;
use serde_json::json;

use crate::pay_u::Response as PayUResponse;
use crate::payments::{self, Outcome, Source};

pub async fn store() -> laravel::Result<Response> {
    let response = PayUResponse::from_input(&input());
    let received = payments::receive(Source::Webhook, &response).await?;

    let status = match received.outcome {
        Outcome::InvalidHash | Outcome::InvalidAccount => StatusCode::BAD_REQUEST,
        Outcome::NotConfigured => StatusCode::SERVICE_UNAVAILABLE,
        _ => StatusCode::OK,
    };

    Ok((status, Json(json!({ "status": received.outcome.as_str() }))).into_response())
}
