//! The service provider a store registers to install the package.

use laravel::config::{Config, Env};
use laravel::container::{Container, Registrar};
use laravel::foundation::ServiceProvider;
use rusty_register::support::core::config as core_config;

use crate::{admin, gateway, http, migrations};

/// Adds the `payu` method to checkout, with its tables, routes, views, translations, logo and its
/// section of the admin panel's configuration.
/// The method is offered only once `PAYU_ENABLED` is set and the merchant key and salt are known.
pub struct PayUServiceProvider;

impl ServiceProvider for PayUServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.discover(env!("CARGO_CRATE_NAME"), env);
    }

    fn register(&self, app: &mut Registrar) {
        app.discover(env!("CARGO_CRATE_NAME"));
        app.migrations().add(migrations());
        app.views().namespace("payu", laravel::embed!("resources/views"));
        app.routing()
            .web(http::routes)
            .assets("payu", laravel::embed!("public"));

        gateway::register(app);
    }

    async fn boot(&self, _app: &Container) -> laravel::Result<()> {
        // The method's settings in the admin panel, which the core no longer declares.
        admin::register();

        let key = "payment_methods.payu.title";
        if core_config::get(key).is_none() {
            let config = crate::PayUConfig::current();
            let title = config
                .title
                .as_deref()
                .map(str::trim)
                .filter(|title| !title.is_empty())
                .unwrap_or("PayU");
            core_config::set(key, title.into());
        }

        Ok(())
    }
}
