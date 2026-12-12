//! `GET /payu/pay/{reference}`: the payment page of a placed order, the stable local address
//! checkout sends the customer to. It posts the order's form to PayU's payment page, the same
//! form for every visit until PayU ends that attempt.

use laravel::prelude::*;
use rusty_register::models::sales::{Order, OrderAddress};
use serde_json::{Value, json};

use super::{responses, returns, to_success};
use crate::models::PayUPayment;
use crate::pay_u::{self, ReturnUrls};
use crate::payments::{self, Next};
use crate::settings::Settings;
use crate::{lang, money};

pub async fn show(Params(reference): Params<String>, session: Session) -> laravel::Result<Response> {
    let payment = payments::by_reference(&reference).await?.or_abort(404)?;

    if payment.is_paid() {
        return to_success(&session, &payment);
    }

    let order = Order::find_or_fail(payment.order_key()).await?;
    let message = session
        .get::<String>("payu_message")
        .map(|key| lang::get(&format!("app.response.{key}")));
    let settings = Settings::load().await?;

    let Some(credentials) = settings.credentials.clone().filter(|_| settings.enabled) else {
        tracing::warn!(
            order_id = order.id,
            "payu: the payment page was opened while PayU is off"
        );
        return page(&order, &payment, None, Some(lang::get("app.pay.unavailable")));
    };

    let attempt = match payments::next(payment.id).await? {
        Next::Paid => return to_success(&session, &payment),
        Next::Waiting => return Ok(Redirect::to(route!(returns::show, reference.as_str())?).into_response()),
        Next::Pay(attempt) => attempt,
    };

    let request = pay_u::Request {
        txnid: attempt.txnid.clone(),
        amount: money::format(payment.amount),
        productinfo: format!("Order #{}", order.increment_id),
        firstname: order.customer_first_name.clone().unwrap_or_default(),
        email: order.customer_email.clone().unwrap_or_default(),
        udf1: payment.cart_id.map(|cart| cart.to_string()).unwrap_or_default(),
    };
    let urls = ReturnUrls {
        success: route!(responses::success)?,
        failure: route!(responses::failure)?,
        cancel: route!(responses::cancel)?,
    };
    let form = pay_u::form(&settings, &credentials, &request, &billing_phone(&order).await?, &urls);

    page(&order, &payment, Some(form), message)
}

/// The page: the form posted at once, or with a button when there is something to read first.
fn page(
    order: &Order,
    payment: &PayUPayment,
    form: Option<pay_u::Form>,
    message: Option<String>,
) -> laravel::Result<Response> {
    let fields: Vec<Value> = form
        .as_ref()
        .map(|form| {
            form.fields
                .iter()
                .map(|(name, value)| json!({ "name": name, "value": value }))
                .collect()
        })
        .unwrap_or_default();

    Ok(view(
        "payu::redirect",
        json!({
            "lang": lang::all(),
            "title": lang::get_with("app.pay.title", &[("order", &order.increment_id)]),
            "amount": format!("₹{}", money::format(payment.amount)),
            "paymentUrl": form.as_ref().map(|form| form.action.clone()),
            "fields": fields,
            "auto_submit": form.is_some() && message.is_none(),
            "message": message,
            "store_url": rusty_register::support::routes::url("shop.home.index", vec![])?,
        }),
    )
    .into_response())
}

/// The phone of the order's billing address, which PayU asks for.
async fn billing_phone(order: &Order) -> laravel::Result<String> {
    Ok(OrderAddress::query()
        .filter(OrderAddress::order_id.eq(Some(order.id)))
        .filter(OrderAddress::address_type.eq(OrderAddress::ADDRESS_TYPE_BILLING))
        .first()
        .await?
        .and_then(|address| address.phone)
        .unwrap_or_default())
}
