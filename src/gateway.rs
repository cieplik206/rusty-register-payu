//! `payu` in the storefront's payment gateway registry (`rusty_register::payment::gateways`).
//! Registered whenever the provider is; checkout lists it only while it is switched on, its
//! credentials are set and the cart is priced in rupees.

use std::sync::Arc;

use laravel::container::Registrar;
use rusty_register::checkout::cart::Cart;
use rusty_register::models::sales::Order;
use rusty_register::payment::gateways::{self, Gateway, GatewayFuture, Listing};

use crate::settings::Settings;
use crate::{pay_u, payments};

/// Registers the method with checkout.
pub fn register(app: &Registrar) {
    gateways::register(app, Arc::new(PayUGateway));
}

/// PayU India as the core's checkout sees it.
pub struct PayUGateway;

impl Gateway for PayUGateway {
    fn code(&self) -> &str {
        pay_u::CODE
    }

    fn is_available<'a>(&'a self, cart: &'a Cart) -> GatewayFuture<'a, bool> {
        Box::pin(async move {
            if !Settings::load().await?.is_available() {
                return Ok(false);
            }

            let Some(model) = cart.get_cart().await? else {
                return Ok(false);
            };

            // PayU charges the base grand total, which must be in rupees.
            Ok(model
                .base_currency_code
                .as_deref()
                .is_some_and(pay_u::is_currency_supported))
        })
    }

    fn listing(&self) -> GatewayFuture<'_, Listing> {
        Box::pin(async move {
            let settings = Settings::load().await?;

            Ok(Listing {
                title: settings.title,
                description: settings.description,
                image: settings.image,
                sort: settings.sort,
            })
        })
    }

    /// The order's payment page, opened once in the transaction that placed the order. PayU is
    /// reached only from that page and afterwards, outside the transaction.
    fn checkout_redirect<'a>(&'a self, order: &'a Order) -> GatewayFuture<'a, String> {
        Box::pin(async move { payments::open(order).await })
    }
}
