# rusty-register-payu

The PayU India ([payu.in](https://payu.in)) payment method for
[Rusty Register](https://github.com/cieplik206/rusty-register) stores, as one installable Rust
package with its own migrations, configuration, routes, views, translations and assets. It takes
payments in Indian rupees (INR) through PayU's hosted checkout and is **off until switched on**.

This is PayU India only. PayU's other regional platforms (for example PayU in Poland) use a
different API and are not supported.

Requires `rusty-register` from its `main` branch (with the payment gateway registry,
`rusty_register::payment::gateways`), Laravel for Rust 0.3 and PostgreSQL.

## What it does

- **Checkout.** The package registers the method code `payu` in core's payment gateway registry.
  Checkout lists the method only while it is switched on, both credentials are set and the
  store's base currency is INR. Otherwise it is not listed, and choosing it anyway is refused.
- **One order.** When the customer places the order, core creates the order once (also under a
  double submit) and asks the package where to send the customer, inside the same database
  transaction. The package gives the order one payment with a random reference, sets the order to
  `pending_payment` and answers with a stable local address, `/payu/pay/{reference}`. Asking
  again for the same order gives the same address. Nothing is sent over the network inside that
  transaction. Cart and "buy now" carts both work.
- **Payment page.** `/payu/pay/{reference}` renders the form that posts the customer to PayU
  (`_payment`), signed with the merchant salt. A refresh reuses the open attempt and its `txnid`.
  After a failed or cancelled attempt the page opens a new attempt with a new `txnid`; one order
  never gets two attempts open at once.
- **Coming back.** PayU sends the customer back to `/payu/success`, `/payu/failure` or
  `/payu/cancel`. The package checks the response hash, the merchant key, that the `txnid` belongs
  to one of its attempts, and for a success the amount (in paise), the currency (INR) and the
  order's cart (`udf1`). A successful browser return **settles nothing by itself**: the package then
  asks PayU's `verify_payment` API, outside any database transaction, and settles only when PayU
  confirms the same transaction, amount and status. While PayU has not confirmed, the customer
  sees a page that checks again.
- **Webhook.** `POST /payu/webhook` takes PayU's server-to-server notification. It is checked in
  the same way (hash, key, transaction, amount, currency, cart) and a confirmed success is settled
  without a browser.
- **Settlement.** In one database transaction, with the payment, the attempt and the order locked:
  the payment is marked paid, the order's invoice is created, one `order_transactions` row is
  recorded with the PayU `txnid`, the order moves to `processing`, and PayU's details are kept on
  the order payment (`payu_txnid`, `payu_mihpayid`, `payu_mode`, `payu_status`, as the built-in
  method kept them). Repeated and concurrent notifications and returns change nothing. A second
  successful payment for an already paid order, or a payment for a cancelled order, is recorded
  as an order comment for reconciliation, and the order is left as it is.
- **Records.** Every attempt and every response or notification received, accepted or not, is
  kept, with the reason it was accepted or refused.

## Install

The store adds one dependency and registers one provider. Nothing in core is edited.

1. Add the package to the store's `Cargo.toml`:

   ```toml
   [dependencies]
   rusty-register = { git = "https://github.com/cieplik206/rusty-register.git", branch = "main" }
   rusty-register-payu = { git = "https://github.com/cieplik206/rusty-register-payu.git", branch = "main" }
   ```

2. Register the provider next to core's. It registers the payment gateway, its routes, views and
   assets itself:

   ```rust
   use rusty_register::RustyRegisterServiceProvider;
   use rusty_register_payu::PayUServiceProvider;

   Application::configure().with_providers(|providers| {
       providers.add(RustyRegisterServiceProvider);
       providers.add(PayUServiceProvider);
   })
   ```

3. Create the package's tables:

   ```bash
   cargo run -- migrate
   ```

   The migration adds `payu_payments`, `payu_attempts` and `payu_notifications`. It changes no
   table of core's. Laravel for Rust migrations are forward-only: a store that removes the
   package later drops the three tables with a migration of its own.

4. Copy the variables from [`examples/payu.env.example`](examples/payu.env.example) into the
   store's `.env`, with the merchant key and salt from the PayU dashboard. The values there are
   placeholders. Then switch the method on with `PAYU_ENABLED=true`. Until then checkout does not
   offer it. Setting `PAYU_ENABLED=false`, or removing a credential, takes it off again.

5. In the PayU dashboard, set the webhook URL for successful payments to
   `{APP_URL}/payu/webhook`. PayU must be able to reach the store's `APP_URL`.

`host/` is a minimal store set up exactly this way. `tools/install-check.sh` installs it outside
this repository and buys a product with it (see [Tests](#tests)).

### Coming from the built-in method

Older Rusty Register versions shipped PayU India in core. This package uses the same method code
(`payu`), the same paths for PayU's responses and webhook (`/payu/success`, `/payu/failure`,
`/payu/cancel`, `/payu/webhook`), the old `/payu/redirect` for checkout pages opened before the
move, and the same translation keys, so orders, reports and the PayU dashboard's settings keep
working. Core must no longer register its own `/payu/*` routes: a store installs this package
together with a core version without the built-in method.

The settings the built-in method kept in the admin configuration stay where they were and stay
editable (see [Admin panel](#admin-panel)), so a store that moves keeps its key, salt and title.

### Admin panel

The package adds its own section, **Configuration → Sales → Payment Methods → PayU**, to the
panel when the application boots. The section has the fields, codes
(`sales.payment_methods.payu.{active,title,description,image,merchant_key,merchant_salt,sandbox,sort}`),
channel and locale scopes and validation the built-in method had. The values a store saved with
the built-in method therefore load into the form and are saved back to the same `core_config`
rows. The section replaces a section of the same key the core may still declare, and is added
once, after the other payment methods, whatever else is registered. Booting again adds nothing.

- The merchant key and salt are password fields with no default. The form shows only what was
  saved in the panel, never the `PAYU_*` environment.
- Every `PAYU_*` variable that is set wins over the panel. The panel's value is used for a
  variable left unset.
- `PAYU_ENABLED=true` is required in every case. Saving the form does not switch the method on.
  Switching it off in the form takes it out of checkout even when `PAYU_ENABLED=true`.
- Labels use the core's translations while the core still ships them, in every admin's language.
  A label the core no longer ships comes from this package's translations, in the store's
  `APP_LOCALE`: the core's panel reads only its own translation files.

Payments started with the built-in method before the move (`txnid` starting with `PAYU_`) are
not known to the package: their returns are logged as unknown and settle nothing. Settle them
by hand from the PayU dashboard.

## Configuration

| Variable | Default | |
| --- | --- | --- |
| `PAYU_ENABLED` | `false` | The switch. Off: checkout neither lists nor accepts the method. |
| `PAYU_MERCHANT_KEY`, `PAYU_MERCHANT_SALT` | admin configuration | Both are required. If either is missing, the method is off even when switched on. |
| `PAYU_SANDBOX` | admin configuration, else `true` | `true`: test.payu.in. `false`: live payments (secure.payu.in, info.payu.in). |
| `PAYU_TITLE`, `PAYU_DESCRIPTION`, `PAYU_SORT` | admin configuration, else the translations and `3` | How checkout lists the method. |
| `PAYU_TIMEOUT` | `15` | Seconds to wait for PayU's verification API. |
| `PAYU_PAYMENT_URL`, `PAYU_VERIFY_URL` | | A local stand-in of PayU instead of PayU. Only for tests and the install check. |

The store's base currency (`APP_CURRENCY`) must be `INR`. Carts in any other currency do not see
the method, and the package refuses to open a payment for an order that is not in rupees.

The merchant salt is never logged, rendered or included in `Debug` output.

## Routes

| Route | |
| --- | --- |
| `GET /payu/pay/{reference}` | The payment page: the form that posts the customer to PayU. |
| `GET /payu/return/{reference}` | Where the customer lands after PayU: shows where the payment stands and checks again with PayU. |
| `POST /payu/success`, `/payu/failure`, `/payu/cancel` | PayU's `surl`, `furl` and `curl`. |
| `POST /payu/webhook` | PayU's server-to-server notification. Answers 200 when handled, 400 for a bad hash or another merchant's key, 503 while the method has no credentials. |
| `GET /payu/unmatched` | Where a response that matches no payment ends up. |
| `GET /payu/redirect` | The built-in method's old redirect: places nothing and sends the customer back to checkout. |
| `GET /vendor/payu/images/payu.png` | The method's logo. |

The four `POST` routes accept PayU's requests without a CSRF token and without a session: the
response hash protects them.

## Data

PostgreSQL. Amounts are stored in paise. The order's state stays in core.

| Table | Holds | Enforced in the database |
| --- | --- | --- |
| `payu_payments` | one payment per order, its reference, amount, state and the `txnid` that paid it | unique order, reference and paying `txnid`; currency `INR` |
| `payu_attempts` | every attempt sent to PayU, its `txnid` and state | unique `txnid`, unique number per payment |
| `payu_notifications` | every response and notification received, accepted or not, and why | |

## Tests

```bash
TEST_DATABASE_URL=postgres://user:password@127.0.0.1:5432/payu_testing cargo test --locked
```

The tests need an empty PostgreSQL database the user may create copies of. Each test runs on its
own copy. PayU is never called: a stand-in answers the verification API, and every other outgoing
request fails the test. They cover the method staying off until enabled, listing and choosing it,
cart and "buy now" checkout, accepted, failed, cancelled, forged, altered, duplicate and concurrent
responses and notifications, and the transaction, invoice and order state left in the database.

```bash
DATABASE_URL=postgres://user:password@127.0.0.1:5432/empty_db \
TEST_DATABASE_URL=postgres://user:password@127.0.0.1:5432/host_testing \
tools/install-check.sh
```

installs the package into a fresh store outside this checkout, migrates and seeds an empty
database and buys a simple product through the stand-in.

## License

MIT, see [LICENSE](LICENSE). The translations, the payment form view, the logo and the hash
rules are derived from Bagisto (MIT); see [NOTICE.md](NOTICE.md) and
[LICENSE-BAGISTO.md](LICENSE-BAGISTO.md). PayU is a trademark of its owner. This package is not
affiliated with or endorsed by PayU.
