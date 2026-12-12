# Notices

rusty-register-payu is a package for [Rusty Register](https://github.com/cieplik206/rusty-register),
an independent Rust port of [Bagisto](https://bagisto.com) 2.5.1. It is not affiliated with or
endorsed by Webkul Software or by PayU.

## Bagisto

The following are derived from Bagisto 2.5.1 (its PayU package, as ported into Rusty Register),
© 2010–2025 Webkul Software, MIT licensed. See `LICENSE-BAGISTO.md`.

- The translations under `resources/lang` (the keys the package added are its own).
- The payment form view, `resources/views/redirect.html`, converted from Blade.
- The PayU logo as Bagisto's storefront theme ships it, `public/images/payu.png`.
- The rules for PayU's request and response hashes in `src/pay_u.rs`, and the tests of them.

## PayU

PayU and the PayU logo are trademarks of their owner, used here only to name the payment
service the package connects to.
