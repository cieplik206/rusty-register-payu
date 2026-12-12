//! The plugin's records: the PayU payment of an order, each form posted to PayU for it, and what
//! PayU and the customer's browser reported.
//!
//! Three states stay apart: the order's status belongs to the core (`pending_payment`, then
//! `processing`), the payment's state says whether the order is paid, and each attempt keeps what
//! PayU last said about its own `txnid`.

use laravel::model::model;
use laravel::time::Timestamp;

/// The payment of one order through PayU India.
#[model(table = "payu_payments")]
pub struct PayUPayment {
    pub id: i64,
    pub order_id: i32,
    /// The cart the order was placed from, sent to PayU as `udf1` as the core always did.
    pub cart_id: Option<i32>,
    /// The random reference in the customer's payment links.
    pub reference: String,
    /// The order's base grand total in paise.
    pub amount: i64,
    pub currency: String,
    #[default]
    pub state: String,
    pub paid_txnid: Option<String>,
    pub mihpayid: Option<String>,
    pub paid_at: Option<Timestamp>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

impl PayUPayment {
    pub const AWAITING: &str = "awaiting";
    pub const PAID: &str = "paid";

    pub fn is_paid(&self) -> bool {
        self.state == Self::PAID
    }

    /// The order's id as the core's models hold it.
    pub fn order_key(&self) -> u32 {
        u32::try_from(self.order_id).unwrap_or_default()
    }
}

/// One form posted to PayU for the payment, under its own `txnid`.
#[model(table = "payu_attempts")]
pub struct PayUAttempt {
    pub id: i64,
    pub payment_id: i64,
    pub order_id: i32,
    pub number: i32,
    pub txnid: String,
    pub status: String,
    pub mihpayid: Option<String>,
    /// PayU's own word for the transaction (`success`, `failure`, `pending`, `userCancelled`...).
    pub operator_status: Option<String>,
    /// When PayU's verification API was last asked about the attempt.
    pub checked_at: Option<Timestamp>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

/// Where an attempt stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttemptStatus {
    /// The form was shown; PayU has not answered.
    Opened,
    /// PayU, or a browser that came back, reported a payment that is not confirmed yet.
    Pending,
    /// PayU confirmed the payment and the order is paid by it.
    Success,
    /// PayU reported the payment failed.
    Failure,
    /// The customer cancelled on PayU's page.
    Cancelled,
    /// PayU confirmed a payment that does not match the order (amount, account or currency).
    Rejected,
}

impl AttemptStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Opened => "opened",
            Self::Pending => "pending",
            Self::Success => "success",
            Self::Failure => "failure",
            Self::Cancelled => "cancelled",
            Self::Rejected => "rejected",
        }
    }

    pub fn parse(status: &str) -> Option<Self> {
        Some(match status {
            "opened" => Self::Opened,
            "pending" => Self::Pending,
            "success" => Self::Success,
            "failure" => Self::Failure,
            "cancelled" => Self::Cancelled,
            "rejected" => Self::Rejected,
            _ => return None,
        })
    }

    /// PayU may still settle the attempt: it is worth asking about.
    pub fn is_open(self) -> bool {
        matches!(self, Self::Opened | Self::Pending)
    }
}

impl PayUAttempt {
    pub fn state(&self) -> AttemptStatus {
        AttemptStatus::parse(&self.status).unwrap_or(AttemptStatus::Pending)
    }
}

/// A report about a transaction, from PayU's webhook, the customer's browser or the verification
/// API, and what the plugin did with it.
#[model(table = "payu_notifications")]
pub struct PayUNotification {
    pub id: i64,
    pub attempt_id: Option<i64>,
    pub order_id: Option<i32>,
    pub source: String,
    pub txnid: Option<String>,
    pub mihpayid: Option<String>,
    pub status: Option<String>,
    pub hash_valid: bool,
    pub outcome: String,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}
