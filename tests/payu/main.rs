//! The plugin installed in a storefront of the core, on PostgreSQL, paying through a stand-in of
//! PayU India (`mock`, answered by the HTTP client's fake). Every scenario goes through the
//! storefront's own checkout.

#![recursion_limit = "256"]

mod mock;
mod offline;
mod support;

mod admin;
mod availability;
mod checkout;
mod returns;
mod webhook;
