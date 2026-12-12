//! The plugin's routes under `/payu`: the payment page checkout sends the customer to, the
//! return page, the three URLs PayU sends the customer back to (`surl`, `furl`, `curl`, at the
//! paths the core's built-in method used) and PayU's webhook (`/payu/webhook`, the address a
//! merchant already registered in PayU's dashboard).

pub mod pay;
pub mod responses;
pub mod returns;
pub mod webhook;

use laravel::http::middleware::{PreventRequestForgery, Throttle};
use laravel::prelude::*;
use laravel::session::StartSession;
use rusty_register::http::middleware::shop::shop;

use crate::lang;
use crate::models::PayUPayment;

pub fn routes(route: &mut Router) {
    route.prefix("/payu").group(|route| {
        route.middleware(shop).group(|route| {
            route.get("/pay/{reference}", pay::show);
            route
                .get("/return/{reference}", returns::show)
                .middleware(Throttle::per_minute(30).bucket("payu-returns"));
            route.get("/unmatched", returns::unmatched);
            route.get("/redirect", returns::earlier_redirect);
        });

        // PayU posts these from its own pages: no CSRF token, and no session, so a customer's
        // session cookie (which a cross-site POST does not carry) is never replaced.
        route
            .post("/success", responses::success)
            .without_middleware::<StartSession>()
            .without_middleware::<PreventRequestForgery>();
        route
            .post("/failure", responses::failure)
            .without_middleware::<StartSession>()
            .without_middleware::<PreventRequestForgery>();
        route
            .post("/cancel", responses::cancel)
            .without_middleware::<StartSession>()
            .without_middleware::<PreventRequestForgery>();
        route
            .post("/webhook", webhook::store)
            .without_middleware::<StartSession>()
            .without_middleware::<PreventRequestForgery>();
    });
}

/// The storefront's order confirmation, which shows the order flashed to it.
fn to_success(session: &Session, payment: &PayUPayment) -> laravel::Result<Response> {
    session.flash("order_id", payment.order_key());
    session.flash("success", lang::get("app.response.payment-success"));

    Ok(rusty_register::support::routes::redirect("shop.checkout.onepage.success")?.into_response())
}
