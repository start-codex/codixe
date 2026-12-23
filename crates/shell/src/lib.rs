//! Shared surface of the office suite: theme colors and the language the apps
//! start in. Ribbon, documents, and each app's own copy stay in that app.

mod locale;
pub mod theme;

pub use locale::{initial_locale, locale_from_preferences, Locale};
