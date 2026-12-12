//! The storefront the tests shop in: the core and this plugin only, a channel selling in rupees,
//! a simple product created through the admin catalog, and a guest who checks out through the
//! storefront's own API.

use std::collections::HashMap;
use std::sync::Mutex;

use laravel::Application;
use laravel::db::{self, col};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use laravel::testing::{TestRequest, TestResponse};
use rusty_register::http::auth;
use rusty_register::models::core::{Channel, CoreConfig, Currency};
use rusty_register::models::product::Product;
use rusty_register::models::sales::{Invoice, Order, OrderComment, OrderTransaction};
use rusty_register::models::user::Admin;
use rusty_register::support::routes;
use rusty_register_payu::PayUServiceProvider;
use rusty_register_payu::models::{PayUAttempt, PayUPayment};
use serde_json::{Value, json};

use crate::mock::{KEY, PAYMENT_URL, SALT, VERIFY_URL};
use crate::offline::OfflineProvider;

/// The settings of a storefront paying through the stand-in, with `envs` over them.
pub fn payu_envs(envs: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut all: Vec<(String, String)> = vec![
        ("APP_CURRENCY".into(), "INR".into()),
        ("PAYU_ENABLED".into(), "true".into()),
        ("PAYU_SANDBOX".into(), "true".into()),
        ("PAYU_MERCHANT_KEY".into(), KEY.into()),
        ("PAYU_MERCHANT_SALT".into(), SALT.into()),
        ("PAYU_PAYMENT_URL".into(), PAYMENT_URL.into()),
        ("PAYU_VERIFY_URL".into(), VERIFY_URL.into()),
    ];

    for (name, value) in envs {
        all.retain(|(existing, _)| existing != name);
        all.push(((*name).into(), (*value).into()));
    }

    all
}

fn storefront(envs: &[(&str, &str)]) -> Application {
    rusty_register::testing::configure()
        .with_providers(|providers| {
            providers.add(PayUServiceProvider);
        })
        .with_envs(payu_envs(envs))
        .create()
}

/// [`storefront`] with the tests' own offline method registered beside PayU.
fn storefront_beside_offline(envs: &[(&str, &str)]) -> Application {
    rusty_register::testing::configure()
        .with_providers(|providers| {
            providers.add(PayUServiceProvider);
            providers.add(OfflineProvider);
        })
        .with_envs(payu_envs(envs))
        .create()
}

/// Enabled, with credentials.
pub fn enabled() -> Application {
    storefront(&[])
}

/// Enabled, in a store whose base currency is the US dollar.
pub fn in_dollars() -> Application {
    storefront(&[("APP_CURRENCY", "USD")])
}

/// Installed and migrated, not enabled.
pub fn disabled() -> Application {
    storefront(&[("PAYU_ENABLED", "false")])
}

/// Enabled without a merchant key and salt in the environment (nor in the admin configuration).
pub fn without_keys() -> Application {
    storefront(&[("PAYU_MERCHANT_KEY", ""), ("PAYU_MERCHANT_SALT", "")])
}

/// Installed and migrated, not enabled, beside another method.
pub fn disabled_beside_offline() -> Application {
    storefront_beside_offline(&[("PAYU_ENABLED", "false")])
}

/// Enabled beside another method, in a store whose base currency is the US dollar.
pub fn in_dollars_beside_offline() -> Application {
    storefront_beside_offline(&[("APP_CURRENCY", "USD")])
}

/// The settings the store's admin configuration leaves PayU with.
const LEFT_TO_THE_ADMIN: [(&str, &str); 5] = [
    ("PAYU_MERCHANT_KEY", ""),
    ("PAYU_MERCHANT_SALT", ""),
    ("PAYU_SANDBOX", ""),
    ("PAYU_PAYMENT_URL", ""),
    ("PAYU_VERIFY_URL", ""),
];

/// Enabled, everything else left to the store's admin configuration, as a store that ran the
/// built-in method has it.
pub fn admin_configured() -> Application {
    storefront(&LEFT_TO_THE_ADMIN)
}

/// [`admin_configured`], beside another method.
pub fn admin_configured_beside_offline() -> Application {
    storefront_beside_offline(&LEFT_TO_THE_ADMIN)
}

/// The default channel sells in Indian rupees, the currency PayU India takes.
pub async fn sell_in_inr() -> laravel::Result<()> {
    let currency = match Currency::query().filter(Currency::code.eq("INR")).first().await? {
        Some(currency) => currency,
        None => {
            create!(Currency {
                code: "INR".to_owned(),
                name: "Indian Rupee".to_owned(),
                symbol: Some("₹".to_owned()),
                currency_position: None,
            })
            .await?
        }
    };

    let mut channel = Channel::query()
        .filter(Channel::code.eq("default"))
        .first()
        .await?
        .expect("the default channel");
    let channel_id = channel.id;
    update!(channel {
        base_currency_id: currency.id
    })
    .await?;

    db::table("channel_currencies")
        .filter(col("channel_id").eq(channel_id))
        .delete()
        .await?;
    db::table("channel_currencies")
        .insert(
            db::Values::new()
                .set("channel_id", channel_id)
                .set("currency_id", currency.id),
        )
        .await?;

    Ok(())
}

/// A row of the store's admin configuration, for the default channel and locale.
pub async fn admin_setting(field: &str, value: &str) -> laravel::Result<()> {
    let code = format!("sales.payment_methods.payu.{field}");
    CoreConfig::query()
        .filter(CoreConfig::code.eq(code.as_str()))
        .delete()
        .await?;
    let locale_based = matches!(field, "title" | "description");

    create!(CoreConfig {
        code: code,
        value: value.to_owned(),
        channel_code: Some("default".to_owned()),
        locale_code: locale_based.then(|| "en".to_owned()),
    })
    .await?;

    Ok(())
}

/// A simple product priced in the channel's currency, created and filled in by an admin through
/// the catalog's endpoints, with stock in the default inventory source.
pub async fn product(app: &Application, price: &str) -> laravel::Result<Product> {
    let admin = Admin::factory().create().await?;
    let session = json!({ auth::admin::SESSION_KEY: admin.id });
    let sku = format!("payu-test-{}", laravel::str::uuid().simple());

    app.post(routes::url("admin.catalog.products.store", vec![])?)
        .with_session(session.clone())
        .header("accept", "application/json")
        .json(json!({ "type": "simple", "attribute_family_id": 1, "sku": sku }))
        .await
        .assert_successful();

    let product = Product::query()
        .filter(Product::sku.eq(sku.as_str()))
        .first()
        .await?
        .expect("the product is created");

    app.put(routes::url("admin.catalog.products.update", vec![product.id.into()])?)
        .with_session(session)
        .json(json!({
            "sku": sku,
            "url_key": sku,
            "name": "PayU test product",
            "short_description": "A product for PayU tests.",
            "description": "A product for PayU tests.",
            "price": price,
            "weight": 1,
            "channel": "default",
            "locale": "en",
            "status": 1,
            "visible_individually": 1,
            "new": 0,
            "featured": 0,
            "guest_checkout": 1,
            "inventories": { "1": 100 },
        }))
        .await
        .assert_redirect();

    Ok(product)
}

/// A guest shopping in one browser session.
pub struct Shopper<'a> {
    app: &'a Application,
    session: Mutex<Option<String>>,
    buy_now: Mutex<Option<String>>,
}

impl<'a> Shopper<'a> {
    pub fn new(app: &'a Application) -> Self {
        Self {
            app,
            session: Mutex::new(None),
            buy_now: Mutex::new(None),
        }
    }

    fn cookie_name(&self) -> String {
        self.app.config().session.cookie.clone()
    }

    pub async fn send(&self, request: TestRequest) -> TestResponse {
        let request = match self.session.lock().unwrap().clone() {
            Some(session) => request.cookie(&self.cookie_name(), session),
            None => request,
        };
        let response = request.await;
        if let Some(session) = response.cookie(&self.cookie_name()) {
            *self.session.lock().unwrap() = Some(session);
        }
        response
    }

    /// The URL, on the buy now cart once one was started.
    fn on_cart(&self, url: &str) -> String {
        match self.buy_now.lock().unwrap().clone() {
            Some(token) => {
                let separator = if url.contains('?') { '&' } else { '?' };
                format!("{url}{separator}buy_now={}", urlencode(&token))
            }
            None => url.to_owned(),
        }
    }

    pub async fn get(&self, url: &str) -> TestResponse {
        self.send(self.app.get(url)).await
    }

    pub async fn post_json(&self, url: &str, body: Value) -> TestResponse {
        let url = self.on_cart(url);
        self.send(self.app.post(&url).header("accept", "application/json").json(body))
            .await
    }

    /// The product in the cart (or bought now), the address and free shipping. Returns the codes
    /// checkout lists and the cart.
    pub async fn prepare(&self, product: &Product, buy_now: bool) -> laravel::Result<(Vec<String>, u32)> {
        let added = self
            .post_json(
                &routes::url("shop.api.checkout.cart.store", vec![])?,
                json!({ "product_id": product.id, "quantity": 1, "is_buy_now": i32::from(buy_now) }),
            )
            .await;
        added.assert_ok();
        let cart_id = added.json()["data"]["id"]
            .as_u64()
            .expect("the cart response names its cart") as u32;

        if buy_now {
            *self.buy_now.lock().unwrap() = Some(rusty_register::checkout::cart::buy_now_token(cart_id)?);
        }

        let address = json!({
            "first_name": "Asha",
            "last_name": "Tester",
            "email": "shopper@example.test",
            "address": ["1 Test Street"],
            "city": "Testpur",
            "postcode": "000000",
            "phone": "9000000000",
            "country": "IN",
            "state": "KA",
        });
        let mut billing = address.clone();
        billing["use_for_shipping"] = json!(true);

        self.post_json(
            &routes::url("shop.checkout.onepage.addresses.store", vec![])?,
            json!({ "billing": billing, "shipping": address }),
        )
        .await
        .assert_ok();

        let methods = self
            .post_json(
                &routes::url("shop.checkout.onepage.shipping_methods.store", vec![])?,
                json!({ "shipping_method": "free_free" }),
            )
            .await;
        methods.assert_ok();

        let listed = methods.json()["payment_methods"]
            .as_array()
            .map(|methods| {
                methods
                    .iter()
                    .filter_map(|method| method["method"].as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();

        Ok((listed, cart_id))
    }

    pub async fn choose(&self, method: &str) -> TestResponse {
        let url = routes::url("shop.checkout.onepage.payment_methods.store", vec![]).unwrap();
        self.post_json(&url, json!({ "payment": { "method": method } })).await
    }

    /// Submits the order of a cart checkout refuses to place: no order is created from it.
    pub async fn place_order_refused(&self, cart_id: u32) -> laravel::Result<()> {
        let response = self
            .post_json(&routes::url("shop.checkout.onepage.orders.store", vec![])?, json!({}))
            .await;
        assert!(
            !response.status().is_success() || response.json()["data"]["redirect_url"].is_null(),
            "checkout placed the order: {}",
            response.text()
        );
        let orders = Order::query().filter(Order::cart_id.eq(cart_id as i32)).count().await?;
        assert_eq!(orders, 0, "no order is placed from the cart");

        Ok(())
    }

    /// Places the order; returns where checkout sends the shopper.
    pub async fn place_order(&self) -> laravel::Result<String> {
        let response = self
            .post_json(&routes::url("shop.checkout.onepage.orders.store", vec![])?, json!({}))
            .await;
        response.assert_ok();

        Ok(response.json()["data"]["redirect_url"]
            .as_str()
            .unwrap_or_default()
            .to_owned())
    }

    /// The payment page and the form it posts to PayU.
    pub async fn payment_form(&self, page: &str) -> (TestResponse, HashMap<String, String>) {
        let response = self.get(page).await;
        response.assert_ok();
        let fields = form_fields(&response.text());
        (response, fields)
    }

    /// What PayU's page posts back to the store, as the customer's browser carries it.
    pub async fn come_back(&self, path: &str, body: Value) -> TestResponse {
        self.send(self.app.post(path).form(body)).await
    }
}

/// A product bought with PayU up to the payment page: the shopper, the page, the order and its
/// payment.
pub async fn order_with_payu<'a>(
    app: &'a Application,
    product: &Product,
) -> laravel::Result<(Shopper<'a>, String, Order, PayUPayment)> {
    let shopper = Shopper::new(app);
    let (listed, cart_id) = shopper.prepare(product, false).await?;
    assert!(listed.iter().any(|code| code == "payu"), "PayU is listed: {listed:?}");
    shopper.choose("payu").await.assert_ok();

    let page = shopper.place_order().await?;
    assert!(page.contains("/payu/pay/"), "checkout goes to the payment page: {page}");

    let order = Order::query()
        .filter(Order::cart_id.eq(cart_id as i32))
        .first()
        .await?
        .expect("the order is placed");
    let payment = payment_of(&order).await?;

    Ok((shopper, path_of(&page), order, payment))
}

/// The path of a URL of the application.
pub fn path_of(url: &str) -> String {
    match url.split_once("://") {
        Some((_, rest)) => rest.find('/').map_or("/".to_owned(), |slash| rest[slash..].to_owned()),
        None => url.to_owned(),
    }
}

/// The hidden inputs of the page's PayU form, by name.
pub fn form_fields(html: &str) -> HashMap<String, String> {
    let mut fields = HashMap::new();
    let mut rest = html;
    while let Some(start) = rest.find("<input type=\"hidden\" name=\"") {
        rest = &rest[start + "<input type=\"hidden\" name=\"".len()..];
        let Some(name_end) = rest.find('"') else { break };
        let name = rest[..name_end].to_owned();
        let Some(value_start) = rest.find("value=\"") else {
            break;
        };
        let after = &rest[value_start + "value=\"".len()..];
        let Some(value_end) = after.find('"') else { break };
        fields.insert(name, unescape(&after[..value_end]));
        rest = &after[value_end..];
    }
    fields
}

fn unescape(text: &str) -> String {
    text.replace("&#x2f;", "/")
        .replace("&#47;", "/")
        .replace("&quot;", "\"")
        .replace("&#x27;", "'")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

pub fn urlencode(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (byte as char).to_string(),
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

pub async fn payment_of(order: &Order) -> laravel::Result<PayUPayment> {
    Ok(PayUPayment::query()
        .filter(PayUPayment::order_id.eq(order.id as i32))
        .first()
        .await?
        .expect("the order's PayU payment"))
}

pub async fn fresh_payment(payment: &PayUPayment) -> laravel::Result<PayUPayment> {
    PayUPayment::find_or_fail(payment.id).await
}

pub async fn fresh_order(order: &Order) -> laravel::Result<Order> {
    Order::find_or_fail(order.id).await
}

pub async fn attempts_of(payment: &PayUPayment) -> laravel::Result<Vec<PayUAttempt>> {
    PayUAttempt::query()
        .filter(PayUAttempt::payment_id.eq(payment.id))
        .order_by(PayUAttempt::number.asc())
        .get()
        .await
}

pub async fn transactions_of(order: &Order) -> laravel::Result<Vec<OrderTransaction>> {
    OrderTransaction::query()
        .filter(OrderTransaction::order_id.eq(order.id))
        .get()
        .await
}

pub async fn invoices_of(order: &Order) -> laravel::Result<Vec<Invoice>> {
    Invoice::query().filter(Invoice::order_id.eq(order.id)).get().await
}

pub async fn comments_of(order: &Order) -> laravel::Result<Vec<String>> {
    Ok(OrderComment::query()
        .filter(OrderComment::order_id.eq(order.id))
        .get()
        .await?
        .into_iter()
        .map(|comment| comment.comment)
        .collect())
}

/// Posts a report to the webhook as PayU's server does: a form, without a session or a token.
pub async fn webhook(app: &Application, body: Value) -> TestResponse {
    app.post("/payu/webhook").form(body).await
}

/// The order is paid once, by the attempt's `txnid`: the payment, the order, one invoice and one
/// transaction in the database.
pub async fn assert_settled(order: &Order, payment: &PayUPayment, txnid: &str) -> laravel::Result<()> {
    let payment = fresh_payment(payment).await?;
    assert!(payment.is_paid(), "the payment is paid");
    assert_eq!(payment.paid_txnid.as_deref(), Some(txnid));

    let order = fresh_order(order).await?;
    assert_eq!(order.status.as_deref(), Some(Order::STATUS_PROCESSING));

    let invoices = invoices_of(&order).await?;
    assert_eq!(invoices.len(), 1, "one invoice");
    assert_eq!(invoices[0].state.as_deref(), Some("paid"));

    let transactions = transactions_of(&order).await?;
    assert_eq!(transactions.len(), 1, "one transaction");
    let transaction = &transactions[0];
    assert_eq!(transaction.transaction_id, txnid);
    assert_eq!(transaction.status.as_deref(), Some("success"));
    assert_eq!(transaction.payment_method.as_deref(), Some("payu"));
    assert_eq!(transaction.invoice_id, invoices[0].id);
    assert_eq!(transaction.amount, order.base_grand_total);

    let additional = order.payment().first().await?.expect("the order's payment").additional;
    assert_eq!(
        additional.as_ref().and_then(|value| value["payu_txnid"].as_str()),
        Some(txnid)
    );
    assert_eq!(
        additional.as_ref().and_then(|value| value["payu_status"].as_str()),
        Some("success")
    );

    Ok(())
}

/// Nothing is paid: the order waits for its payment, without invoice or transaction.
pub async fn assert_unpaid(order: &Order, payment: &PayUPayment) -> laravel::Result<()> {
    assert!(!fresh_payment(payment).await?.is_paid(), "the payment is not paid");
    assert_eq!(
        fresh_order(order).await?.status.as_deref(),
        Some(Order::STATUS_PENDING_PAYMENT)
    );
    assert!(invoices_of(order).await?.is_empty(), "no invoice");
    assert!(transactions_of(order).await?.is_empty(), "no transaction");
    Ok(())
}
