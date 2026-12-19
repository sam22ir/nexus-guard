//! Tests that need no window: the model's rules, the model against the real backend (over a
//! temporary folder, the in-memory keychain and a pretend provider), and the widgets through
//! `iced_test`'s headless simulator.

mod connect;
mod flows;
mod harness;
mod logic;
mod revoke;
mod service;
mod services;
mod update;
mod widgets;
