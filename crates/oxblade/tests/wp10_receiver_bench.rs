#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)] // Test, bench and example code may unwrap.
use std::{hint::black_box, time::Instant};

use oxblade::{
    render::components::{MethodCache, call_method},
    value::Value,
};
use serde::Deserialize;

#[derive(Deserialize)]
struct Destination {
    city: String,
    country: String,
    currency: String,
    language: String,
    time_zone: String,
    population: u64,
    coastal: bool,
    capitals: bool,
}

#[oxblade::methods]
impl Destination {
    pub fn matches(&self) -> bool {
        matches_destination(
            [
                &self.city,
                &self.country,
                &self.currency,
                &self.language,
                &self.time_zone,
            ],
            self.population,
            self.coastal,
            self.capitals,
        )
    }
}

fn matches_destination(
    location: [&str; 5],
    population: u64,
    coastal: bool,
    capitals: bool,
) -> bool {
    location == ["Lisbon", "Portugal", "EUR", "Portuguese", "Europe/Lisbon"]
        && population >= 500_000
        && coastal
        && capitals
}

macro_rules! borrowed_fields {
    ($value:ident, $getter:ident, $($field:ident),* $(,)?) => {
        [$($value.get(stringify!($field)).and_then(serde_json::Value::$getter).unwrap()),*]
    };
}

fn borrowed_receiver(value: &serde_json::Value) -> bool {
    let text = borrowed_fields!(value, as_str, city, country, currency, language, time_zone);
    let [population] = borrowed_fields!(value, as_u64, population);
    let [coastal, capitals] = borrowed_fields!(value, as_bool, coastal, capitals);
    matches_destination(text, population, coastal, capitals)
}

fn cached<'a>(cache: &MethodCache<'a>, value: &Value<'a>) {
    let result = call_method::<Destination>(cache, black_box(value), "matches", &[]).unwrap();
    assert!(matches!(result, Value::Bool(true)));
}

#[test]
#[ignore = "manual receiver microbenchmark"]
fn receiver_strategies() {
    let json = serde_json::json!({
        "city": "Lisbon", "country": "Portugal", "currency": "EUR",
        "language": "Portuguese", "time_zone": "Europe/Lisbon", "population": 545_000,
        "coastal": true, "capitals": true,
    });
    let value = Value::Json(&json);
    let warm = MethodCache::default();
    cached(&warm, &value);
    assert!(borrowed_receiver(&json));
    for (name, calls_per_receiver) in [("cold", 1), ("four calls", 4), ("warm", 100)] {
        let rounds = 10_000;
        let start = Instant::now();
        for _ in 0..rounds {
            let cache = MethodCache::default();
            for _ in 0..calls_per_receiver {
                cached(black_box(&cache), &value);
            }
        }
        let cached_time = start.elapsed().as_nanos() / (rounds * calls_per_receiver);
        let start = Instant::now();
        for _ in 0..rounds * calls_per_receiver {
            assert!(black_box(borrowed_receiver(black_box(&json))));
        }
        let borrowed_time = start.elapsed().as_nanos() / (rounds * calls_per_receiver);
        eprintln!("{name}: cached {cached_time} ns/call, borrowed {borrowed_time} ns/call");
    }
}
