//! PayU India's hosted checkout (`payu.in`), ported from the core's `payment::pay_u` (itself a
//! port of Bagisto's `Webkul\PayU\Payment\PayU`): the SHA-512 hashes salted with the merchant salt
//! that sign the form posted to PayU and the responses PayU sends back, and PayU's
//! `verify_payment` API, which the plugin asks before it trusts a customer's return.

use std::collections::BTreeMap;

use laravel::http::client;
use serde_json::Value;
use sha2::{Digest, Sha512};

use crate::money;
use crate::settings::{Credentials, Settings};

/// The method's code in carts and orders, as the core's built-in method had it.
pub const CODE: &str = "payu";

/// PayU India settles in rupees only: the amount goes with two decimals, right for INR.
pub const SUPPORTED_CURRENCIES: [&str; 1] = [money::CURRENCY];

/// Whether PayU India settles in the currency.
pub fn is_currency_supported(currency: &str) -> bool {
    SUPPORTED_CURRENCIES.contains(&currency.trim().to_uppercase().as_str())
}

/// `hash('sha512', $message)`, lower case hex.
pub fn sha512_hex(message: &str) -> String {
    hex::encode(Sha512::digest(message.as_bytes()))
}

/// `hash_equals`: compares in time independent of where the strings differ.
fn hash_equals(known: &str, user: &str) -> bool {
    if known.len() != user.len() {
        return false;
    }

    known
        .bytes()
        .zip(user.bytes())
        .fold(0u8, |difference, (left, right)| difference | (left ^ right))
        == 0
}

/// The fields a payment request signs, in the order PayU hashes them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Request {
    pub txnid: String,
    /// Rupees with two decimals.
    pub amount: String,
    pub productinfo: String,
    pub firstname: String,
    pub email: String,
    pub udf1: String,
}

impl Request {
    /// The lower case SHA-512 of
    /// `key|txnid|amount|productinfo|firstname|email|udf1|udf2|udf3|udf4|udf5||||||salt`, with
    /// `udf2` to `udf5` empty, the hash the core's `generateHash` computed.
    pub fn hash(&self, credentials: &Credentials) -> String {
        sha512_hex(&format!(
            "{}|{}|{}|{}|{}|{}|{}||||||||||{}",
            credentials.key,
            self.txnid,
            self.amount,
            self.productinfo,
            self.firstname,
            self.email,
            self.udf1,
            credentials.salt,
        ))
    }
}

/// The form the customer's browser posts to PayU's payment page.
#[derive(Clone, Debug)]
pub struct Form {
    pub action: String,
    pub fields: Vec<(String, String)>,
}

/// Where PayU sends the customer back to.
pub struct ReturnUrls {
    pub success: String,
    pub failure: String,
    pub cancel: String,
}

/// The form of a payment request, hash included.
pub fn form(settings: &Settings, credentials: &Credentials, request: &Request, phone: &str, urls: &ReturnUrls) -> Form {
    let hash = request.hash(credentials);

    Form {
        action: settings.payment_url.clone(),
        fields: [
            ("key", credentials.key.as_str()),
            ("txnid", &request.txnid),
            ("amount", &request.amount),
            ("productinfo", &request.productinfo),
            ("firstname", &request.firstname),
            ("email", &request.email),
            ("phone", phone),
            ("surl", &urls.success),
            ("furl", &urls.failure),
            ("curl", &urls.cancel),
            ("hash", &hash),
            ("udf1", &request.udf1),
        ]
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect(),
    }
}

/// A response PayU posted, to the customer's return URLs or to the webhook.
#[derive(Clone, Debug, Default)]
pub struct Response {
    fields: BTreeMap<String, String>,
}

impl Response {
    /// The response from the request's input. Values are read as PHP prints them.
    pub fn from_input(input: &Value) -> Self {
        let fields = input
            .as_object()
            .map(|map| {
                map.iter()
                    .filter_map(|(key, value)| {
                        let text = match value {
                            Value::Null => String::new(),
                            Value::String(text) => text.clone(),
                            Value::Bool(flag) => if *flag { "1" } else { "" }.to_owned(),
                            Value::Number(number) => number.to_string(),
                            _ => return None,
                        };
                        Some((key.clone(), text))
                    })
                    .collect()
            })
            .unwrap_or_default();

        Self { fields }
    }

    /// The field as PayU sent it, empty when missing.
    pub fn field(&self, name: &str) -> &str {
        self.fields.get(name).map_or("", String::as_str)
    }

    pub fn txnid(&self) -> &str {
        self.field("txnid").trim()
    }

    pub fn key(&self) -> &str {
        self.field("key").trim()
    }

    /// PayU's status, lower case: `success`, `failure` or `pending`.
    pub fn status(&self) -> String {
        self.field("status").trim().to_ascii_lowercase()
    }

    pub fn mihpayid(&self) -> Option<&str> {
        Some(self.field("mihpayid").trim()).filter(|id| !id.is_empty())
    }

    /// Charges PayU added on top of the amount, which then lead the response hash.
    fn additional_charges(&self) -> &str {
        let charges = self.field("additionalCharges");

        if charges.is_empty() {
            self.field("additional_charges")
        } else {
            charges
        }
    }

    /// Whether `hash` is the lower case SHA-512 of
    /// `[additionalCharges|]salt|status||||||udf5|udf4|udf3|udf2|udf1|email|firstname|productinfo|amount|txnid|key`,
    /// the reverse hash the core's `verifyHash` checked.
    pub fn verify_hash(&self, credentials: &Credentials) -> bool {
        let mut hash_string = String::new();
        let charges = self.additional_charges().trim();
        if !charges.is_empty() {
            hash_string.push_str(charges);
            hash_string.push('|');
        }

        hash_string.push_str(&format!(
            "{}|{}||||||{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
            credentials.salt,
            self.field("status"),
            self.field("udf5"),
            self.field("udf4"),
            self.field("udf3"),
            self.field("udf2"),
            self.field("udf1"),
            self.field("email"),
            self.field("firstname"),
            self.field("productinfo"),
            self.field("amount"),
            self.field("txnid"),
            self.field("key"),
        ));

        let calculated = sha512_hex(&hash_string);
        let given = self.field("hash").trim().to_ascii_lowercase();

        !given.is_empty() && hash_equals(&calculated, &given)
    }

    /// The fields worth keeping with the order's transaction: what PayU reported, without the
    /// hash and the customer's card details.
    pub fn data(&self) -> Value {
        const KEPT: [&str; 16] = [
            "mihpayid",
            "txnid",
            "status",
            "unmappedstatus",
            "mode",
            "amount",
            "net_amount_debit",
            "addedon",
            "productinfo",
            "udf1",
            "bank_ref_num",
            "bankcode",
            "PG_TYPE",
            "error",
            "error_Message",
            "field9",
        ];

        Value::Object(
            KEPT.iter()
                .filter_map(|key| {
                    self.fields
                        .get(*key)
                        .map(|value| ((*key).to_owned(), Value::String(value.clone())))
                })
                .collect(),
        )
    }
}

/// PayU's own word on a transaction, from `verify_payment`.
#[derive(Clone, Debug, PartialEq)]
pub struct Verification {
    pub txnid: String,
    /// `success`, `failure`, `pending` or `not found`, lower case.
    pub status: String,
    pub unmapped_status: Option<String>,
    pub mihpayid: Option<String>,
    /// The amount PayU took, in paise; `None` when it reported none or something unreadable.
    pub amount: Option<i64>,
    pub udf1: Option<String>,
    pub mode: Option<String>,
    /// A currency, when PayU names one.
    pub currency: Option<String>,
    pub raw: Value,
}

impl Verification {
    pub fn is_success(&self) -> bool {
        self.status == "success"
    }

    pub fn is_failure(&self) -> bool {
        self.status == "failure" || self.status == "failed"
    }

    pub fn is_not_found(&self) -> bool {
        self.status == "not found"
    }
}

/// Why PayU's verification API gave no usable answer.
#[derive(Debug, thiserror::Error)]
pub enum VerifyError {
    #[error("PayU's verification API could not be reached: {0}")]
    Unreachable(String),
    #[error("PayU's verification API answered {0}")]
    Refused(String),
}

/// Asks PayU's `verify_payment` API about the transaction, signed with
/// `sha512(key|verify_payment|txnid|salt)`. Never call it inside a database transaction.
pub async fn verify(settings: &Settings, credentials: &Credentials, txnid: &str) -> Result<Verification, VerifyError> {
    const COMMAND: &str = "verify_payment";

    let hash = sha512_hex(&format!("{}|{COMMAND}|{txnid}|{}", credentials.key, credentials.salt));

    let response = client::post(&settings.verify_url)
        .timeout(settings.timeout)
        .form([
            ("key", credentials.key.as_str()),
            ("command", COMMAND),
            ("var1", txnid),
            ("hash", hash.as_str()),
        ])
        .await
        .map_err(|error| VerifyError::Unreachable(error.to_string()))?;

    if !response.successful() {
        return Err(VerifyError::Unreachable(format!("HTTP {}", response.status())));
    }

    let body: Value = response
        .json()
        .map_err(|error| VerifyError::Unreachable(format!("unreadable answer: {error}")))?;

    parse_verification(&body, txnid)
}

/// The transaction's details in a `verify_payment` answer.
pub fn parse_verification(body: &Value, txnid: &str) -> Result<Verification, VerifyError> {
    let text = |value: &Value| match value {
        Value::String(text) => Some(text.trim().to_owned()).filter(|text| !text.is_empty()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    };

    let Some(details) = body["transaction_details"].get(txnid) else {
        return Err(VerifyError::Refused(
            text(&body["msg"]).unwrap_or_else(|| "no details of the transaction".to_owned()),
        ));
    };

    let reported_txnid = text(&details["txnid"]).unwrap_or_else(|| txnid.to_owned());
    if reported_txnid != txnid {
        return Err(VerifyError::Refused("the details of another transaction".to_owned()));
    }

    let amount = text(&details["transaction_amount"])
        .or_else(|| text(&details["amt"]))
        .and_then(|amount| money::parse_paise(&amount));

    Ok(Verification {
        txnid: reported_txnid,
        status: text(&details["status"]).unwrap_or_default().to_ascii_lowercase(),
        unmapped_status: text(&details["unmappedstatus"]),
        mihpayid: text(&details["mihpayid"]).filter(|id| !id.eq_ignore_ascii_case("not found")),
        amount,
        udf1: text(&details["udf1"]),
        mode: text(&details["mode"]),
        currency: text(&details["currency"]).or_else(|| text(&details["transaction_currency"])),
        raw: details.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn credentials() -> Credentials {
        Credentials {
            key: "unit-fictional-key".to_owned(),
            salt: "unit-fictional-salt".to_owned(),
        }
    }

    #[test]
    fn signs_a_request_as_the_core_did() {
        let request = Request {
            txnid: "TXN123".to_owned(),
            amount: "100.5".to_owned(),
            productinfo: "Test Product".to_owned(),
            firstname: "John".to_owned(),
            email: "john@example.com".to_owned(),
            udf1: "456".to_owned(),
        };

        let expected = sha512_hex(
            "unit-fictional-key|TXN123|100.5|Test Product|John|john@example.com|456||||||||||unit-fictional-salt",
        );

        assert_eq!(request.hash(&credentials()), expected);
    }

    fn response() -> Value {
        json!({
            "status": "success",
            "firstname": "John",
            "amount": "100.50",
            "txnid": "TXN123",
            "key": "unit-fictional-key",
            "productinfo": "Test Product",
            "email": "john@example.com",
            "udf1": "456",
        })
    }

    #[test]
    fn verifies_the_reverse_hash_of_a_response() {
        let mut body = response();
        body["hash"] = json!(sha512_hex(
            "unit-fictional-salt|success||||||||||456|john@example.com|John|Test Product|100.50|TXN123|unit-fictional-key"
        ));

        assert!(Response::from_input(&body).verify_hash(&credentials()));

        body["hash"] = json!(body["hash"].as_str().unwrap().to_uppercase());
        assert!(
            Response::from_input(&body).verify_hash(&credentials()),
            "hex in any case"
        );
    }

    #[test]
    fn verifies_a_response_with_additional_charges() {
        let mut body = response();
        body["additionalCharges"] = json!("5.00");
        body["hash"] = json!(sha512_hex(
            "5.00|unit-fictional-salt|success||||||||||456|john@example.com|John|Test Product|100.50|TXN123|unit-fictional-key"
        ));

        assert!(Response::from_input(&body).verify_hash(&credentials()));
    }

    #[test]
    fn rejects_a_wrong_missing_or_tampered_hash() {
        let mut body = response();
        assert!(!Response::from_input(&body).verify_hash(&credentials()));

        body["hash"] = json!("invalid_hash_value");
        assert!(!Response::from_input(&body).verify_hash(&credentials()));

        body["hash"] = json!(sha512_hex(
            "unit-fictional-salt|success||||||||||456|john@example.com|John|Test Product|100.50|TXN123|unit-fictional-key"
        ));
        body["amount"] = json!("1.00");
        assert!(!Response::from_input(&body).verify_hash(&credentials()));
    }

    #[test]
    fn supports_rupees_only() {
        assert!(is_currency_supported("INR"));
        assert!(is_currency_supported("inr"));
        assert!(!is_currency_supported("USD"));
        assert!(!is_currency_supported("PLN"));
    }

    #[test]
    fn reads_the_details_of_a_verified_transaction() {
        let body = json!({
            "status": 1,
            "msg": "1 out of 1 Transactions Fetched Successfully",
            "transaction_details": {
                "TXN123": {
                    "mihpayid": "403993715521937565",
                    "txnid": "TXN123",
                    "amt": "100.50",
                    "transaction_amount": "100.50",
                    "status": "success",
                    "unmappedstatus": "captured",
                    "udf1": "456",
                    "mode": "UPI",
                }
            }
        });

        let verification = parse_verification(&body, "TXN123").unwrap();
        assert!(verification.is_success());
        assert_eq!(verification.amount, Some(10050));
        assert_eq!(verification.mihpayid.as_deref(), Some("403993715521937565"));
        assert_eq!(verification.udf1.as_deref(), Some("456"));

        let missing = json!({
            "status": 0,
            "msg": "0 out of 1 Transactions Fetched Successfully",
            "transaction_details": { "TXN9": { "mihpayid": "Not Found", "status": "Not Found" } }
        });
        let verification = parse_verification(&missing, "TXN9").unwrap();
        assert!(verification.is_not_found());
        assert_eq!(verification.mihpayid, None);

        assert!(parse_verification(&json!({ "status": 0, "msg": "Invalid Hash." }), "TXN123").is_err());
    }
}
