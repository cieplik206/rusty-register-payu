use laravel::db::{Transaction, col};

/// The plugin's own records. The orders, invoices and order transactions stay in the core's tables.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    // One payment per order: the amount PayU must report, in paise, and whether it is paid.
    tx.schema()
        .create("payu_payments", |table| {
            table.id();
            table.integer("order_id").unique();
            table.foreign(["order_id"]).references("orders", ["id"]).cascade_on_delete();
            table.integer("cart_id").nullable().index();
            table.string("reference").length(64).unique();
            table.big_integer("amount");
            table.string("currency").length(3);
            table.string("state").length(16).default("awaiting");
            table.string("paid_txnid").length(64).nullable().unique();
            table.string("mihpayid").length(64).nullable();
            table.timestamp("paid_at").nullable();
            table.timestamps();
            table.check("payu_payments_state_check", col("state").is_in(["awaiting", "paid"]));
            table.check("payu_payments_amount_check", col("amount").ge(1));
            table.check("payu_payments_currency_check", col("currency").is_in(["INR"]));
        })
        .await?;

    // Each form posted to PayU, under its own `txnid`; the payment is settled by one of them.
    tx.schema()
        .create("payu_attempts", |table| {
            table.id();
            table.foreign_id("payment_id").references("payu_payments").cascade_on_delete();
            table.integer("order_id").index();
            table.integer("number");
            table.string("txnid").length(64).unique();
            table.string("status").length(16);
            table.string("mihpayid").length(64).nullable();
            table.string("operator_status").length(32).nullable();
            table.timestamp("checked_at").nullable();
            table.timestamps();
            table.unique(["payment_id", "number"]);
            table.check(
                "payu_attempts_status_check",
                col("status").is_in(["opened", "pending", "success", "failure", "cancelled", "rejected"]),
            );
        })
        .await?;

    // What PayU and the customer's browser reported, and what the plugin did with it.
    tx.schema()
        .create("payu_notifications", |table| {
            table.id();
            table.big_integer("attempt_id").nullable().index();
            table.integer("order_id").nullable().index();
            table.string("source").length(16);
            table.string("txnid").length(64).nullable().index();
            table.string("mihpayid").length(64).nullable();
            table.string("status").length(32).nullable();
            table.boolean("hash_valid").default(false);
            table.string("outcome").length(32);
            table.timestamps();
        })
        .await
}
