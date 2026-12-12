//! The settings PayU runs with now: the `PAYU_*` environment first, then what the store saved in
//! its admin configuration under `sales.payment_methods.payu.*` (the fields the built-in method
//! had), then the plugin's defaults.
//!
//! Only rows the store saved are read, never the core's declared defaults, so no placeholder key
//! is ever taken for a credential. The method is offered only when `PAYU_ENABLED` is on, both
//! credentials are set and the admin configuration does not switch it off.

use laravel::time::ExactDuration;
use rusty_register::models::core::CoreConfig;
use rusty_register::support::core;

use crate::config::{PayUConfig, filled, flag};
use crate::lang;

/// The admin configuration group the built-in method kept its settings in.
pub const ADMIN_GROUP: &str = "sales.payment_methods.payu";

/// The position the built-in method had in `config('payment_methods')`.
const DEFAULT_SORT: i64 = 3;

const TEST_PAYMENT_URL: &str = "https://test.payu.in/_payment";
const LIVE_PAYMENT_URL: &str = "https://secure.payu.in/_payment";
const TEST_VERIFY_URL: &str = "https://test.payu.in/merchant/postservice.php?form=2";
const LIVE_VERIFY_URL: &str = "https://info.payu.in/merchant/postservice.php?form=2";

/// The merchant key and salt, present only when both are set.
#[derive(Clone)]
pub struct Credentials {
    pub key: String,
    pub salt: String,
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Credentials")
            .field("key", &self.key)
            .finish_non_exhaustive()
    }
}

/// The effective settings.
#[derive(Clone, Debug)]
pub struct Settings {
    /// `PAYU_ENABLED` is on and the admin configuration does not switch the method off.
    pub enabled: bool,
    pub credentials: Option<Credentials>,
    pub sandbox: bool,
    pub title: String,
    pub description: String,
    pub image: String,
    pub sort: i64,
    pub payment_url: String,
    pub verify_url: String,
    pub timeout: ExactDuration,
}

impl Settings {
    /// The settings for the current channel and locale.
    pub async fn load() -> laravel::Result<Self> {
        let config = PayUConfig::current();
        let stored = Stored::load().await?;

        let admin_active = stored.raw("active").map(|value| flag(&value).unwrap_or(false));
        let sandbox = config
            .sandbox
            .as_deref()
            .and_then(flag)
            .or_else(|| stored.raw("sandbox").map(|value| flag(&value).unwrap_or(false)))
            .unwrap_or(true);

        let key = filled(config.merchant_key.as_deref()).or_else(|| stored.get("merchant_key"));
        let salt = filled(config.merchant_salt.as_deref()).or_else(|| stored.get("merchant_salt"));
        let credentials = match (key, salt) {
            (Some(key), Some(salt)) => Some(Credentials { key, salt }),
            _ => None,
        };

        let image = match stored.get("image") {
            Some(path) => laravel::storage::url(&path).await?,
            None => laravel::url::vendor_asset("payu", "images/payu.png"),
        };

        let sort = filled(config.sort.as_deref())
            .or_else(|| stored.get("sort"))
            .and_then(|sort| sort.trim().parse::<i64>().ok())
            .unwrap_or(DEFAULT_SORT);

        Ok(Self {
            enabled: config.enabled && admin_active != Some(false),
            credentials,
            sandbox,
            title: filled(config.title.as_deref())
                .or_else(|| stored.get("title"))
                .unwrap_or_else(|| lang::get("app.title")),
            description: filled(config.description.as_deref())
                .or_else(|| stored.get("description"))
                .unwrap_or_else(|| lang::get("app.description")),
            image,
            sort,
            payment_url: filled(config.payment_url.as_deref())
                .unwrap_or_else(|| if sandbox { TEST_PAYMENT_URL } else { LIVE_PAYMENT_URL }.to_owned()),
            verify_url: filled(config.verify_url.as_deref())
                .unwrap_or_else(|| if sandbox { TEST_VERIFY_URL } else { LIVE_VERIFY_URL }.to_owned()),
            timeout: config.timeout,
        })
    }

    /// Whether checkout may offer the method: switched on, with both credentials.
    pub fn is_available(&self) -> bool {
        self.enabled && self.credentials.is_some()
    }
}

/// The rows the store saved under [`ADMIN_GROUP`], for the current channel and locale.
struct Stored {
    rows: Vec<CoreConfig>,
    channel: Option<String>,
    locale: String,
}

impl Stored {
    async fn load() -> laravel::Result<Self> {
        let rows = CoreConfig::query()
            .filter(CoreConfig::code.starts_with(format!("{ADMIN_GROUP}.")))
            .get()
            .await?;

        let core = core::load().await?;

        Ok(Self {
            rows,
            channel: core.current_channel_code().map(str::to_owned),
            locale: rusty_register::support::translator::locale(),
        })
    }

    /// The field's value for the channel and locale. A blank value counts as unset, as an empty
    /// admin field does.
    fn get(&self, field: &str) -> Option<String> {
        self.raw(field).and_then(|value| filled(Some(&value)))
    }

    /// The field's value as saved, blank included (a switch turned off is saved blank), the most
    /// specific row for the channel and locale winning.
    fn raw(&self, field: &str) -> Option<String> {
        let code = format!("{ADMIN_GROUP}.{field}");

        self.rows
            .iter()
            .filter(|row| row.code == code)
            .filter_map(|row| {
                let channel = match (&row.channel_code, &self.channel) {
                    (None, _) => 1,
                    (Some(row_channel), Some(current)) if row_channel == current => 2,
                    (Some(_), None) => 1,
                    (Some(_), Some(_)) => return None,
                };
                let locale = match &row.locale_code {
                    None => 1,
                    Some(row_locale) if *row_locale == self.locale => 2,
                    Some(_) => return None,
                };

                Some((channel + locale, row))
            })
            .max_by_key(|(score, row)| (*score, row.id))
            .map(|(_, row)| row.value.clone())
    }
}
