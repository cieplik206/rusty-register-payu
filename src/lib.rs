#![recursion_limit = "256"]

//! PayU India (`payu.in`) for Rusty Register: the `payu` payment method in rupees, PayU's hosted
//! checkout form, its signed responses, the webhook, and the customer's return after a success,
//! a failure or a cancellation. Off until `PAYU_ENABLED` is set.
//!
//! ```no_run
//! # use laravel::Application;
//! Application::configure().with_providers(|providers| {
//!     providers.add(rusty_register::RustyRegisterServiceProvider);
//!     providers.add(rusty_register_payu::PayUServiceProvider);
//! });
//! ```

pub mod admin;
pub mod config;
pub mod gateway;
pub mod http;
pub mod lang;
pub mod models;
pub mod money;
pub mod pay_u;
pub mod payments;
pub mod settings;

mod provider;

pub use config::PayUConfig;
pub use gateway::PayUGateway;
pub use provider::PayUServiceProvider;

laravel::db::migrations!(pub fn migrations = "database/migrations");
