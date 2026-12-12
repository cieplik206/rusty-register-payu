//! The `PAYU_*` settings, read from the environment. The method stays out of checkout until
//! `PAYU_ENABLED` is on, whatever the store's admin configuration says.

use laravel::config::Section;
use laravel::time::ExactDuration;

/// How the plugin talks to PayU India.
///
/// Every setting but `PAYU_ENABLED` may be left unset: the store's existing admin configuration
/// (`sales.payment_methods.payu.*`, as the built-in method kept it) is used then, so a store that
/// moves to the plugin keeps its merchant key, salt, title and sandbox switch. See
/// [`crate::settings`].
#[derive(Clone, Section)]
pub struct PayUConfig {
    /// Offer PayU at checkout at all. Off by default, so a store can install and migrate first.
    #[env("PAYU_ENABLED", default = false)]
    pub enabled: bool,

    /// The merchant key PayU issued for the account.
    #[env("PAYU_MERCHANT_KEY")]
    pub merchant_key: Option<String>,

    /// The merchant salt the hashes are computed with.
    #[env("PAYU_MERCHANT_SALT")]
    pub merchant_salt: Option<String>,

    /// `true` for PayU's test environment, `false` for live payments. Unset: the admin
    /// configuration's sandbox switch, else the test environment.
    #[env("PAYU_SANDBOX")]
    pub sandbox: Option<String>,

    /// The method's title at checkout, over the admin configuration and the translations.
    #[env("PAYU_TITLE")]
    pub title: Option<String>,

    #[env("PAYU_DESCRIPTION")]
    pub description: Option<String>,

    /// The method's position among the checkout's methods.
    #[env("PAYU_SORT")]
    pub sort: Option<String>,

    /// Overrides the address of PayU's payment page (`/_payment`), for a local stand-in.
    #[env("PAYU_PAYMENT_URL")]
    pub payment_url: Option<String>,

    /// Overrides the address of PayU's verification API (`postservice.php?form=2`).
    #[env("PAYU_VERIFY_URL")]
    pub verify_url: Option<String>,

    /// How long a call to the verification API may take.
    #[env("PAYU_TIMEOUT", seconds, default = 15)]
    pub timeout: ExactDuration,
}

impl std::fmt::Debug for PayUConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PayUConfig")
            .field("enabled", &self.enabled)
            .field("sandbox", &self.sandbox)
            .field("payment_url", &self.payment_url)
            .field("verify_url", &self.verify_url)
            .finish_non_exhaustive()
    }
}

impl PayUConfig {
    /// The current application's settings.
    pub fn current() -> Self {
        laravel::config().section::<Self>().clone()
    }
}

/// A setting given as text: `None` when unset or blank.
pub(crate) fn filled(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

/// A switch given as text, the way PHP and `.env` files spell it.
pub(crate) fn flag(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "on" | "yes" => Some(true),
        "0" | "false" | "off" | "no" | "" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_switches_as_text() {
        assert_eq!(flag("1"), Some(true));
        assert_eq!(flag(" TRUE "), Some(true));
        assert_eq!(flag("0"), Some(false));
        assert_eq!(flag(""), Some(false));
        assert_eq!(flag("maybe"), None);
        assert_eq!(filled(Some("  ")), None);
        assert_eq!(filled(Some(" key ")), Some("key".to_owned()));
    }
}
