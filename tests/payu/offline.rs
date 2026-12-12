//! A method paid outside the store that only the tests register, for scenarios that need checkout
//! to offer something besides PayU: an order placed with another method, or an admin switching
//! PayU off while another method stays on. The core ships no method of its own, and the tests
//! depend on no other plugin.

use std::sync::Arc;

use laravel::container::{Container, Registrar};
use laravel::foundation::ServiceProvider;
use rusty_register::checkout::cart::Cart;
use rusty_register::models::sales::Order;
use rusty_register::payment::gateways::{self, Gateway, GatewayFuture, Listing};
use rusty_register::support::core::config;
use rusty_register::support::routes;
use serde_json::json;

/// The method's code, which no real method uses.
pub const CODE: &str = "payu_tests_offline";

/// Always available, and sends the shopper to the standard confirmation, as a method paid on
/// delivery does.
pub struct OfflineGateway;

impl Gateway for OfflineGateway {
    fn code(&self) -> &str {
        CODE
    }

    fn is_available<'a>(&'a self, _cart: &'a Cart) -> GatewayFuture<'a, bool> {
        Box::pin(async { Ok(true) })
    }

    fn listing(&self) -> GatewayFuture<'_, Listing> {
        Box::pin(async {
            Ok(Listing {
                title: "Paid on delivery (tests)".to_owned(),
                description: String::new(),
                image: String::new(),
                sort: 1,
            })
        })
    }

    fn checkout_redirect<'a>(&'a self, _order: &'a Order) -> GatewayFuture<'a, String> {
        Box::pin(async { routes::url("shop.checkout.onepage.success", vec![]) })
    }
}

/// Registers [`OfflineGateway`] and declares it paid offline.
pub struct OfflineProvider;

impl ServiceProvider for OfflineProvider {
    fn register(&self, app: &mut Registrar) {
        gateways::register(app, Arc::new(OfflineGateway));
    }

    async fn boot(&self, _app: &Container) -> laravel::Result<()> {
        config::set(
            &format!("payment_methods.{CODE}"),
            json!({ "title": "Paid on delivery (tests)", "offline": true }),
        );

        Ok(())
    }
}
