//! The life of an order's PayU payment: opened when checkout places the order, posted to PayU
//! under one `txnid` per attempt, and settled once, whichever of PayU's webhook or the
//! verification API asked on the customer's return first confirms a matching payment.
//!
//! A customer's return alone never settles anything: the browser's word is checked with PayU's
//! verification API, outside any database transaction. Every write that decides an outcome runs
//! in a transaction under a lock of the payment row, taken before the attempt's and the order's,
//! so concurrent and repeated reports line up and settle the order once.

use laravel::db;
use laravel::model::{create, update};
use laravel::prelude::*;
use rusty_register::models::sales::{Invoice, Order, OrderComment, OrderItem, OrderTransaction};
use rusty_register::sales::invoices::{self, NewInvoice, NewInvoiceItems};
use serde_json::{Value, json};

use crate::http::pay;
use crate::lang;
use crate::models::{AttemptStatus, PayUAttempt, PayUNotification, PayUPayment};
use crate::money::{self, CURRENCY};
use crate::pay_u::{self, Response, Verification};
use crate::settings::Settings;

/// The order's PayU payment, opened in the transaction that placed the order: its amount in paise
/// and the order awaiting it. Opening the same order again gives the same payment. Returns the
/// stable local page the customer pays from.
pub async fn open(order: &Order) -> laravel::Result<String> {
    let order_id = order_key(order.id)?;
    let existing = PayUPayment::query()
        .filter(PayUPayment::order_id.eq(order_id))
        .first()
        .await?;

    let payment = match existing {
        Some(payment) => payment,
        None => {
            if !Settings::load().await?.is_available() {
                return Err(laravel::Error::msg(
                    "PayU is not enabled or its merchant key and salt are not set.",
                ));
            }

            let currency = order.base_currency_code.as_deref().unwrap_or_default();
            if !pay_u::is_currency_supported(currency) {
                return Err(laravel::Error::msg(lang::get_with(
                    "app.response.supported-currency-error",
                    &[
                        ("currency", currency),
                        ("supportedCurrencies", &pay_u::SUPPORTED_CURRENCIES.join(", ")),
                    ],
                )));
            }

            let amount = order
                .base_grand_total
                .as_ref()
                .and_then(money::to_paise)
                .filter(|amount| *amount >= 1)
                .ok_or_else(|| laravel::Error::msg("The order has no amount to pay."))?;

            let payment = create!(PayUPayment {
                order_id,
                cart_id: order.cart_id,
                reference: laravel::str::uuid().simple().to_string(),
                amount,
                currency: CURRENCY.to_owned(),
                state: PayUPayment::AWAITING.to_owned(),
            })
            .await?;

            update!(Order::query().filter(Order::id.eq(order.id)) {
                status: Order::STATUS_PENDING_PAYMENT.to_owned(),
            })
            .await?;

            tracing::info!(
                order_id = order.id,
                payment = payment.id,
                amount,
                "payu: payment opened"
            );

            payment
        }
    };

    route!(pay::show, payment.reference.as_str())
}

/// The payment a customer's link names.
pub async fn by_reference(reference: &str) -> laravel::Result<Option<PayUPayment>> {
    PayUPayment::query()
        .filter(PayUPayment::reference.eq(reference))
        .first()
        .await
}

/// The payment's latest attempt.
pub async fn latest_attempt(payment_id: i64) -> laravel::Result<Option<PayUAttempt>> {
    PayUAttempt::query()
        .filter(PayUAttempt::payment_id.eq(payment_id))
        .order_by(PayUAttempt::number.desc())
        .first()
        .await
}

/// What the payment page shows.
#[derive(Debug)]
pub enum Next {
    /// The order is paid.
    Paid,
    /// PayU has a payment of the order it has not confirmed yet: no second form is offered.
    Waiting,
    /// The form of this attempt.
    Pay(Box<PayUAttempt>),
}

/// The attempt the payment page posts, under the payment's lock: the open one again (a refreshed
/// or concurrent page shows the same `txnid`), else a new one once PayU ended the last.
pub async fn next(payment_id: i64) -> laravel::Result<Next> {
    db::transaction(async |_| {
        let payment = lock_payment(payment_id).await?;

        if payment.is_paid() {
            return Ok(Next::Paid);
        }

        let latest = latest_attempt(payment.id).await?;
        let number = match &latest {
            Some(attempt) if attempt.state() == AttemptStatus::Opened => {
                return Ok(Next::Pay(Box::new(attempt.clone())));
            }
            Some(attempt) if attempt.state() == AttemptStatus::Pending => return Ok(Next::Waiting),
            Some(attempt) => attempt.number + 1,
            None => 1,
        };

        let attempt = create!(PayUAttempt {
            payment_id: payment.id,
            order_id: payment.order_id,
            number,
            txnid: txnid_for(&payment, number),
            status: AttemptStatus::Opened.as_str().to_owned(),
        })
        .await?;

        tracing::info!(
            order_id = payment.order_id,
            attempt = attempt.id,
            txnid = %attempt.txnid,
            "payu: payment form opened"
        );

        Ok(Next::Pay(Box::new(attempt)))
    })
    .await
}

/// `RR{order}T{attempt}{random}`: alphanumeric, unique, at most 25 characters as PayU allows.
fn txnid_for(payment: &PayUPayment, number: i32) -> String {
    let random: String = laravel::str::random(16)
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(6)
        .collect::<String>()
        .to_uppercase();

    format!("RR{}T{number}{random}", payment.order_id)
}

/// Who reported on a transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The customer's browser, back from PayU's page on `surl`.
    Success,
    /// The customer's browser on `furl`.
    Failure,
    /// The customer's browser on `curl`.
    Cancel,
    /// PayU's server-to-server webhook.
    Webhook,
    /// PayU's verification API, asked by the plugin.
    Verify,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failure => "failure",
            Self::Cancel => "cancel",
            Self::Webhook => "webhook",
            Self::Verify => "verify",
        }
    }
}

/// What a report came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The order is paid by this report's payment.
    Settled,
    /// The order was already paid by the same payment.
    AlreadyPaid,
    /// PayU confirmed a second payment of a paid order; it is left for a refund.
    SecondPayment,
    /// The attempt took the status; nothing is paid.
    Recorded,
    /// The customer's return was taken note of; PayU has not confirmed the payment yet.
    Unverified,
    /// PayU confirmed a payment that does not match the order.
    Rejected,
    /// No attempt has the `txnid`.
    Unknown,
    /// The hash is not PayU's.
    InvalidHash,
    /// The response is signed for another merchant key.
    InvalidAccount,
    /// PayU is not configured, so nothing PayU says can be checked.
    NotConfigured,
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Settled => "settled",
            Self::AlreadyPaid => "already_paid",
            Self::SecondPayment => "second_payment",
            Self::Recorded => "recorded",
            Self::Unverified => "unverified",
            Self::Rejected => "rejected",
            Self::Unknown => "unknown_transaction",
            Self::InvalidHash => "invalid_hash",
            Self::InvalidAccount => "invalid_account",
            Self::NotConfigured => "not_configured",
        }
    }

    /// The order is paid.
    pub fn is_paid(self) -> bool {
        matches!(self, Self::Settled | Self::AlreadyPaid | Self::SecondPayment)
    }
}

/// A report and the payment it is about, when one matches.
#[derive(Debug)]
pub struct Received {
    pub outcome: Outcome,
    pub payment: Option<PayUPayment>,
}

/// A response PayU posted, to the customer's return URLs or to the webhook. Only a response
/// whose hash is PayU's, for the store's merchant key and a known `txnid`, changes anything. A
/// webhook reporting a matching success settles the order; a browser's success is confirmed with
/// PayU's verification API first.
pub async fn receive(source: Source, response: &Response) -> laravel::Result<Received> {
    let settings = Settings::load().await?;
    let attempt = match response.txnid() {
        "" => None,
        txnid => {
            PayUAttempt::query()
                .filter(PayUAttempt::txnid.eq(txnid))
                .first()
                .await?
        }
    };
    let payment = match &attempt {
        Some(attempt) => PayUPayment::find(attempt.payment_id).await?,
        None => None,
    };

    let Some(credentials) = settings.credentials.clone() else {
        record(source, attempt.as_ref(), response, false, Outcome::NotConfigured).await?;
        return Ok(Received {
            outcome: Outcome::NotConfigured,
            payment,
        });
    };

    let hash_valid = response.verify_hash(&credentials);
    let outcome = if !hash_valid {
        Outcome::InvalidHash
    } else if response.key() != credentials.key {
        Outcome::InvalidAccount
    } else if attempt.is_none() {
        Outcome::Unknown
    } else {
        Outcome::Recorded
    };

    let (Some(attempt), Some(found), Outcome::Recorded) = (attempt.as_ref(), payment.as_ref(), outcome) else {
        if outcome == Outcome::Unknown {
            tracing::error!(
                txnid = response.txnid(),
                udf1 = response.field("udf1"),
                source = source.as_str(),
                "payu: a signed report names no payment of this store; it may predate the plugin"
            );
        } else {
            tracing::warn!(
                txnid = response.txnid(),
                source = source.as_str(),
                outcome = outcome.as_str(),
                "payu: report refused"
            );
        }
        record(source, attempt.as_ref(), response, hash_valid, outcome).await?;
        return Ok(Received { outcome, payment });
    };

    let status = response.status();
    let outcome = match status.as_str() {
        "success" => match mismatch(
            found,
            response.field("amount"),
            Some(response.field("udf1")),
            response_currency(response),
        ) {
            Some(reason) => {
                reject(found, attempt, reason, response.mihpayid(), &status).await?;
                Outcome::Rejected
            }
            None if source == Source::Webhook => {
                let confirmation = Confirmation {
                    mihpayid: response.mihpayid().map(str::to_owned),
                    status: status.clone(),
                    mode: Some(response.field("mode").to_owned()).filter(|mode| !mode.is_empty()),
                    data: response.data(),
                };
                settle(found.id, attempt.id, &confirmation).await?
            }
            None => {
                move_attempt(attempt.id, AttemptStatus::Pending, response.mihpayid(), &status).await?;
                Outcome::Unverified
            }
        },
        "failure" | "failed" => {
            let cancelled =
                source == Source::Cancel || response.field("unmappedstatus").eq_ignore_ascii_case("userCancelled");
            let to = if cancelled {
                AttemptStatus::Cancelled
            } else {
                AttemptStatus::Failure
            };
            move_attempt(attempt.id, to, response.mihpayid(), &status).await?;
            Outcome::Recorded
        }
        "pending" => {
            move_attempt(attempt.id, AttemptStatus::Pending, response.mihpayid(), &status).await?;
            Outcome::Recorded
        }
        _ => Outcome::Recorded,
    };

    record(source, Some(attempt), response, true, outcome).await?;

    let outcome = if outcome == Outcome::Unverified {
        confirm(found.id, attempt.id).await?
    } else {
        outcome
    };

    Ok(Received {
        outcome,
        payment: PayUPayment::find(found.id).await?,
    })
}

/// A currency the response names, when it names one.
fn response_currency(response: &Response) -> Option<&str> {
    Some(response.field("currency").trim()).filter(|currency| !currency.is_empty())
}

/// Why a payment PayU reported does not pay the order: another amount, another cart, another
/// currency. `None` when it matches.
fn mismatch(payment: &PayUPayment, amount: &str, udf1: Option<&str>, currency: Option<&str>) -> Option<&'static str> {
    if payment.currency != CURRENCY {
        return Some("currency");
    }
    if currency.is_some_and(|currency| !currency.eq_ignore_ascii_case(CURRENCY)) {
        return Some("currency");
    }
    if money::parse_paise(amount) != Some(payment.amount) {
        return Some("amount");
    }

    let expected = payment.cart_id.map(|cart| cart.to_string()).unwrap_or_default();
    if let Some(udf1) = udf1
        && udf1.trim() != expected
    {
        return Some("order");
    }

    None
}

/// Asks PayU's verification API about the attempt, outside any transaction, and takes its answer.
/// When PayU cannot be reached the attempt stays as it is and the outcome is `Unverified`.
pub async fn confirm(payment_id: i64, attempt_id: i64) -> laravel::Result<Outcome> {
    let settings = Settings::load().await?;
    let Some(credentials) = settings.credentials.clone() else {
        return Ok(Outcome::NotConfigured);
    };
    let Some(attempt) = PayUAttempt::find(attempt_id).await? else {
        return Ok(Outcome::Unknown);
    };
    let payment = PayUPayment::find_or_fail(payment_id).await?;

    if payment.is_paid() && payment.paid_txnid.as_deref() == Some(attempt.txnid.as_str()) {
        return Ok(Outcome::AlreadyPaid);
    }

    update!(PayUAttempt::query().filter(PayUAttempt::id.eq(attempt.id)) {
        checked_at: Some(laravel::now()),
    })
    .await?;

    let verification = match pay_u::verify(&settings, &credentials, &attempt.txnid).await {
        Ok(verification) => verification,
        Err(error) => {
            tracing::warn!(attempt = attempt.id, txnid = %attempt.txnid, %error, "payu: verification unavailable");
            record_verification(&attempt, None, Outcome::Unverified).await?;
            return Ok(Outcome::Unverified);
        }
    };

    let outcome = apply_verification(&payment, &attempt, &verification).await?;
    record_verification(&attempt, Some(&verification), outcome).await?;

    Ok(outcome)
}

/// PayU's verified word on the attempt: a matching success settles the order.
async fn apply_verification(
    payment: &PayUPayment,
    attempt: &PayUAttempt,
    verification: &Verification,
) -> laravel::Result<Outcome> {
    let status = verification.status.as_str();

    if verification.is_success() {
        let amount = verification.amount.map(money::format).unwrap_or_default();
        if let Some(reason) = mismatch(
            payment,
            &amount,
            verification.udf1.as_deref(),
            verification.currency.as_deref(),
        ) {
            reject(payment, attempt, reason, verification.mihpayid.as_deref(), status).await?;
            return Ok(Outcome::Rejected);
        }

        let confirmation = Confirmation {
            mihpayid: verification.mihpayid.clone(),
            status: verification.status.clone(),
            mode: verification.mode.clone(),
            data: verification.raw.clone(),
        };

        return settle(payment.id, attempt.id, &confirmation).await;
    }

    if verification.is_failure() {
        let cancelled = verification
            .unmapped_status
            .as_deref()
            .is_some_and(|unmapped| unmapped.eq_ignore_ascii_case("userCancelled"));
        let to = if cancelled {
            AttemptStatus::Cancelled
        } else {
            AttemptStatus::Failure
        };
        move_attempt(attempt.id, to, verification.mihpayid.as_deref(), status).await?;
        return Ok(Outcome::Recorded);
    }

    if status == "pending" {
        move_attempt(
            attempt.id,
            AttemptStatus::Pending,
            verification.mihpayid.as_deref(),
            status,
        )
        .await?;
        return Ok(Outcome::Unverified);
    }

    // `not found`: the customer never reached a payment on PayU's page.
    Ok(Outcome::Unverified)
}

/// What confirms a payment, kept with the order's transaction.
struct Confirmation {
    mihpayid: Option<String>,
    status: String,
    mode: Option<String>,
    data: Value,
}

/// Marks the order paid by the attempt, once: the invoice of what is left to invoice, the order's
/// transaction under the attempt's `txnid`, PayU's details on the order's payment as the core kept
/// them, and the order on to processing. A second confirmed attempt of a paid order is left for a
/// refund, with a comment on the order.
async fn settle(payment_id: i64, attempt_id: i64, confirmation: &Confirmation) -> laravel::Result<Outcome> {
    db::transaction(async |_| {
        let mut payment = lock_payment(payment_id).await?;
        let mut attempt = lock_attempt(attempt_id).await?;
        let mihpayid = confirmation.mihpayid.clone().or_else(|| attempt.mihpayid.clone());

        if attempt.state() != AttemptStatus::Success {
            update!(attempt {
                status: AttemptStatus::Success.as_str().to_owned(),
                mihpayid: mihpayid.clone(),
                operator_status: Some(confirmation.status.clone()),
            })
            .await?;
        }

        let order = Order::query()
            .filter(Order::id.eq(payment.order_key()))
            .lock_for_update()
            .first()
            .await?
            .ok_or_else(|| laravel::Error::msg("The order of the payment is gone."))?;

        if payment.is_paid() {
            if payment.paid_txnid.as_deref() == Some(attempt.txnid.as_str()) {
                return Ok(Outcome::AlreadyPaid);
            }

            tracing::error!(
                order_id = order.id,
                txnid = %attempt.txnid,
                paid_txnid = payment.paid_txnid.as_deref().unwrap_or_default(),
                "payu: a second payment of a paid order is confirmed"
            );
            add_comment(
                &order,
                &lang::get_with("app.comment.second-payment", &[("txnid", &attempt.txnid)]),
            )
            .await?;

            return Ok(Outcome::SecondPayment);
        }

        update!(payment {
            state: PayUPayment::PAID.to_owned(),
            paid_txnid: Some(attempt.txnid.clone()),
            mihpayid: mihpayid.clone(),
            paid_at: Some(laravel::now()),
        })
        .await?;

        keep_details_on_order_payment(&order, &attempt.txnid, mihpayid.as_deref(), confirmation).await?;

        if order.status.as_deref() == Some(Order::STATUS_CANCELED) {
            tracing::error!(order_id = order.id, txnid = %attempt.txnid, "payu: a canceled order was paid");
            add_comment(
                &order,
                &lang::get_with("app.comment.canceled-paid", &[("txnid", &attempt.txnid)]),
            )
            .await?;
            return Ok(Outcome::Settled);
        }

        let invoice = if order.can_invoice().await? {
            Some(invoice(&order).await?)
        } else {
            Invoice::query()
                .filter(Invoice::order_id.eq(order.id))
                .order_by(Invoice::id.desc())
                .first()
                .await?
        };

        let mut data = confirmation.data.clone();
        if let Value::Object(map) = &mut data {
            map.insert("amount_paise".to_owned(), json!(payment.amount));
            map.insert("currency".to_owned(), json!(payment.currency));
        }

        create!(OrderTransaction {
            transaction_id: attempt.txnid.clone(),
            status: Some("success".to_owned()),
            r#type: Some(pay_u::CODE.to_owned()),
            payment_method: Some(pay_u::CODE.to_owned()),
            order_id: order.id,
            invoice_id: invoice.map_or(0, |invoice| invoice.id),
            amount: order.base_grand_total.clone(),
            data: Some(data),
        })
        .await?;

        let order = Order::find_or_fail(order.id).await?;
        if matches!(
            order.status.as_deref(),
            Some(Order::STATUS_PENDING | Order::STATUS_PENDING_PAYMENT)
        ) {
            update!(Order::query().filter(Order::id.eq(order.id)) {
                status: Order::STATUS_PROCESSING.to_owned(),
            })
            .await?;
        }

        add_comment(
            &order,
            &lang::get_with(
                "app.comment.paid",
                &[
                    ("txnid", &attempt.txnid),
                    ("mihpayid", mihpayid.as_deref().unwrap_or("-")),
                ],
            ),
        )
        .await?;

        tracing::info!(
            order_id = order.id,
            txnid = %attempt.txnid,
            amount = payment.amount,
            "payu: order paid"
        );

        Ok(Outcome::Settled)
    })
    .await
}

/// `payu_txnid`, `payu_mihpayid`, `payu_mode` and `payu_status` on the order's payment, the
/// details the built-in method stored there.
async fn keep_details_on_order_payment(
    order: &Order,
    txnid: &str,
    mihpayid: Option<&str>,
    confirmation: &Confirmation,
) -> laravel::Result<()> {
    let Some(mut order_payment) = order.payment().first().await? else {
        return Ok(());
    };

    let mut additional = match order_payment.additional.clone() {
        Some(Value::Object(map)) => map,
        _ => serde_json::Map::new(),
    };
    additional.insert("payu_txnid".to_owned(), json!(txnid));
    additional.insert("payu_mihpayid".to_owned(), json!(mihpayid.unwrap_or_default()));
    additional.insert(
        "payu_mode".to_owned(),
        json!(confirmation.mode.clone().unwrap_or_default()),
    );
    additional.insert("payu_status".to_owned(), json!(confirmation.status));

    update!(order_payment {
        additional: Some(Value::Object(additional))
    })
    .await?;

    Ok(())
}

/// Every item's quantity still to invoice, invoiced as paid.
async fn invoice(order: &Order) -> laravel::Result<Invoice> {
    let items: Vec<OrderItem> = order.items().get().await?;

    invoices::create(
        NewInvoice {
            order_id: order.id,
            invoice: NewInvoiceItems {
                items: items.iter().map(|item| (item.id, item.qty_to_invoice())).collect(),
            },
        },
        None,
        None,
    )
    .await
}

/// The comment, once.
async fn add_comment(order: &Order, comment: &str) -> laravel::Result<()> {
    let exists = OrderComment::query()
        .filter(OrderComment::order_id.eq(order.id))
        .filter(OrderComment::comment.eq(comment))
        .first()
        .await?
        .is_some();

    if !exists {
        create!(OrderComment {
            order_id: Some(order.id),
            comment: comment.to_owned(),
            customer_notified: false,
        })
        .await?;
    }

    Ok(())
}

/// A confirmed payment that does not pay the order: the attempt is rejected, the order stays
/// unpaid and the store is told on the order.
async fn reject(
    payment: &PayUPayment,
    attempt: &PayUAttempt,
    reason: &str,
    mihpayid: Option<&str>,
    status: &str,
) -> laravel::Result<()> {
    tracing::error!(
        order_id = payment.order_id,
        txnid = %attempt.txnid,
        reason,
        "payu: a reported payment does not match the order"
    );

    move_attempt(attempt.id, AttemptStatus::Rejected, mihpayid, status).await
}

/// Moves an attempt PayU may still settle to the status. A settled, failed, cancelled or rejected
/// attempt keeps its status; only a confirmed payment ([`settle`]) changes those.
async fn move_attempt(
    attempt_id: i64,
    to: AttemptStatus,
    mihpayid: Option<&str>,
    operator_status: &str,
) -> laravel::Result<()> {
    db::transaction(async |_| {
        let attempt = PayUAttempt::find_or_fail(attempt_id).await?;
        lock_payment(attempt.payment_id).await?;
        let mut attempt = lock_attempt(attempt_id).await?;
        let current = attempt.state();

        if !current.is_open() || current == to {
            return Ok(());
        }

        update!(attempt {
            status: to.as_str().to_owned(),
            mihpayid: mihpayid.map(str::to_owned).or(attempt.mihpayid.clone()),
            operator_status: Some(operator_status.to_owned()).filter(|status| !status.is_empty()),
        })
        .await?;

        tracing::info!(
            order_id = attempt.order_id,
            txnid = %attempt.txnid,
            status = to.as_str(),
            "payu: attempt status changed"
        );

        Ok(())
    })
    .await
}

async fn record(
    source: Source,
    attempt: Option<&PayUAttempt>,
    response: &Response,
    hash_valid: bool,
    outcome: Outcome,
) -> laravel::Result<()> {
    create!(PayUNotification {
        attempt_id: attempt.map(|attempt| attempt.id),
        order_id: attempt.map(|attempt| attempt.order_id),
        source: source.as_str().to_owned(),
        txnid: Some(truncate(response.txnid())).filter(|txnid| !txnid.is_empty()),
        mihpayid: response.mihpayid().map(truncate),
        status: Some(truncate(&response.status())).filter(|status| !status.is_empty()),
        hash_valid,
        outcome: outcome.as_str().to_owned(),
    })
    .await?;

    Ok(())
}

async fn record_verification(
    attempt: &PayUAttempt,
    verification: Option<&Verification>,
    outcome: Outcome,
) -> laravel::Result<()> {
    create!(PayUNotification {
        attempt_id: Some(attempt.id),
        order_id: Some(attempt.order_id),
        source: Source::Verify.as_str().to_owned(),
        txnid: Some(attempt.txnid.clone()),
        mihpayid: verification.and_then(|verification| verification.mihpayid.as_deref().map(truncate)),
        status: verification.map(|verification| truncate(&verification.status)),
        hash_valid: false,
        outcome: outcome.as_str().to_owned(),
    })
    .await?;

    Ok(())
}

/// A reported value cut to what the columns hold.
fn truncate(value: &str) -> String {
    value.chars().take(32).collect()
}

async fn lock_payment(payment_id: i64) -> laravel::Result<PayUPayment> {
    PayUPayment::query()
        .filter(PayUPayment::id.eq(payment_id))
        .lock_for_update()
        .first_or_fail()
        .await
}

async fn lock_attempt(attempt_id: i64) -> laravel::Result<PayUAttempt> {
    PayUAttempt::query()
        .filter(PayUAttempt::id.eq(attempt_id))
        .lock_for_update()
        .first_or_fail()
        .await
}

fn order_key(order_id: u32) -> laravel::Result<i32> {
    i32::try_from(order_id).map_err(|_| laravel::Error::msg("The order id is out of range."))
}
