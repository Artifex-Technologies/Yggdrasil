//! Yggdrasil weather: several independent forecasts combined into one answer with an
//! honest uncertainty, scored against measured temperatures over time.
//!
//! Official warnings: the National Weather Service (US), Environment Canada, Deutscher Wetterdienst and GeoSphere Austria, free
//! and without a key (`warnings`).
//!
//! Rain nowcast: Open-Meteo's 15-minute precipitation for the next two hours (`nowcast`).
//!
//! Sources: Open-Meteo (free for non-commercial use, no key): GFS, ECMWF and ICON
//! models plus a 30-member ensemble; aviationweather.gov airport reports for measured
//! truth. No AccuWeather / Weather Company / Weather Channel: they need accounts or
//! paid keys, and nothing in their free offerings would add information the open
//! models do not already carry. A `Provider` trait would be the place to add them.

/// Yggdrasil's version (VERSION at the top of the repository), read when this is built.
pub const VERSION: &str = include_str!("../../../VERSION").trim_ascii();

/// What the program calls itself to the weather and place services, with a way to reach us:
/// "yggdrasil-weather/1.0.0 (+https://github.com/Artifex-Technologies/Yggdrasil)".
pub fn user_agent() -> String {
    format!("yggdrasil-weather/{VERSION} (+https://github.com/Artifex-Technologies/Yggdrasil)")
}

pub mod ask;
pub mod card;
pub mod config;
pub mod consensus;
pub mod country;
mod europe;
pub mod kp;
pub mod locate;
pub mod nowcast;
pub mod observe;
pub mod openmeteo;
pub mod place;
pub mod report;
pub mod timeutil;
pub mod verify;
pub mod warnings;
