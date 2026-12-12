//! A stand-in for PayU India: the merchant's fictional key and salt, PayU's signed responses as
//! PayU would post them, and its `verify_payment` API answered from a table the test controls
//! through the HTTP client's fake. Nothing reaches `payu.in`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use laravel::http::client::{self, HttpFake, Request};
use rusty_register_payu::pay_u::sha512_hex;
use serde_json::{Value, json};

/// Fictional credentials: they exist only in these tests.
pub const KEY: &str = "fictional-merchant-key";
pub const SALT: &str = "fictional-merchant-salt";

/// The stand-in's host: never resolved, every request to it is answered by the fake.
pub const HOST: &str = "payu.mock.test";
pub const PAYMENT_URL: &str = "https://payu.mock.test/_payment";
pub const VERIFY_URL: &str = "https://payu.mock.test/merchant/postservice.php?form=2";

/// What the stand-in's verification API knows about a transaction.
#[derive(Clone, Debug)]
pub struct Known {
    pub status: &'static str,
    pub amount: String,
    pub udf1: String,
    pub mihpayid: String,
    pub unmapped: &'static str,
}

/// PayU's side of the payments: the transactions its verification API reports.
#[derive(Clone, Default)]
pub struct PayU {
    transactions: Arc<Mutex<HashMap<String, Known>>>,
    unreachable: Arc<Mutex<bool>>,
}

impl PayU {
    /// The fake answering every request to the stand-in, and refusing any other request.
    pub fn fake(&self) -> HttpFake {
        let payu = self.clone();

        client::fake()
            .with(&format!("{HOST}/merchant/*"), move |request: &Request| {
                payu.answer(request)
            })
            .prevent_stray_requests()
    }

    /// PayU knows the transaction now.
    pub fn knows(&self, txnid: &str, known: Known) {
        self.transactions.lock().unwrap().insert(txnid.to_owned(), known);
    }

    /// The verification API cannot be reached (or answers with a server error).
    pub fn go_down(&self, down: bool) {
        *self.unreachable.lock().unwrap() = down;
    }

    fn answer(&self, request: &Request) -> client::FakeHandler {
        if *self.unreachable.lock().unwrap() {
            return client::response().status(503).body("Service Unavailable").into();
        }

        let data = request.data();
        let text = |key: &str| data[key].as_str().unwrap_or_default().to_owned();
        let (key, command, txnid, hash) = (text("key"), text("command"), text("var1"), text("hash"));

        if key != KEY || hash != sha512_hex(&format!("{key}|{command}|{txnid}|{SALT}")) {
            return json!({ "status": 0, "msg": "Invalid Hash." }).into();
        }

        let details = match self.transactions.lock().unwrap().get(&txnid) {
            Some(known) => json!({
                "mihpayid": known.mihpayid,
                "request_id": "",
                "bank_ref_num": "BANKREF-TEST",
                "amt": known.amount,
                "transaction_amount": known.amount,
                "txnid": txnid,
                "additional_charges": "0.00",
                "productinfo": "test",
                "firstname": "Asha",
                "bankcode": "UPI",
                "udf1": known.udf1,
                "error_code": "E000",
                "error_Message": "NO ERROR",
                "mode": "UPI",
                "status": known.status,
                "unmappedstatus": known.unmapped,
            }),
            None => json!({ "mihpayid": "Not Found", "status": "Not Found" }),
        };

        json!({
            "status": 1,
            "msg": "1 out of 1 Transactions Fetched Successfully",
            "transaction_details": { txnid: details },
        })
        .into()
    }
}

/// A response as PayU posts it for the form's fields, signed with the salt.
pub fn response(form: &HashMap<String, String>, status: &str, overrides: Value) -> Value {
    let mut response = json!({
        "mihpayid": format!("4039937{}", form["txnid"].len()),
        "mode": "UPI",
        "status": status,
        "unmappedstatus": if status == "success" { "captured" } else { "failed" },
        "key": form["key"],
        "txnid": form["txnid"],
        "amount": form["amount"],
        "productinfo": form["productinfo"],
        "firstname": form["firstname"],
        "email": form["email"],
        "phone": form["phone"],
        "udf1": form["udf1"],
        "udf2": "",
        "udf3": "",
        "udf4": "",
        "udf5": "",
        "field9": "Transaction Completed Successfully",
        "PG_TYPE": "UPI-PG",
        "bank_ref_num": "BANKREF-TEST",
        "bankcode": "UPI",
        "error": "E000",
        "error_Message": "No Error",
    });

    if let (Value::Object(target), Value::Object(changes)) = (&mut response, overrides) {
        target.extend(changes);
    }

    sign(response)
}

/// The response with the hash PayU computes over it with the salt.
pub fn sign(mut response: Value) -> Value {
    let field = |key: &str| response[key].as_str().unwrap_or_default().to_owned();
    let hash = sha512_hex(&format!(
        "{SALT}|{}||||||{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
        field("status"),
        field("udf5"),
        field("udf4"),
        field("udf3"),
        field("udf2"),
        field("udf1"),
        field("email"),
        field("firstname"),
        field("productinfo"),
        field("amount"),
        field("txnid"),
        field("key"),
    ));
    response["hash"] = json!(hash);
    response
}

/// How many times the verification API was asked.
pub fn verifications(http: &HttpFake) -> usize {
    http.sent()
        .iter()
        .filter(|request| request.url().contains("/merchant/postservice.php"))
        .count()
}
