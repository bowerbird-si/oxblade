#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)] // Test, bench and example code may unwrap.
use oxblade::encode::{
    ArrayKey, Entries, JsonFlags, JsonKind, JsonValue, e, e_with_double_encode, escape_html_bytes,
    js, json,
};
use serde_json::{Value, json as value};

enum Datum {
    Scalar(Value),
    Float(f64),
    Bytes(Vec<u8>),
    Array(Vec<(Key, Datum)>),
    Object(Vec<(Key, Datum)>),
    RecursiveArray,
    RecursiveObject,
}

enum Key {
    Integer(i64),
    String(Vec<u8>),
}

impl Key {
    fn from_fixture(value: &Value) -> Self {
        match value {
            Value::Number(number) => Self::Integer(number.as_i64().unwrap()),
            Value::String(text) => Self::String(text.as_bytes().to_owned()),
            bytes => Self::String(from_hex(bytes["bytes"].as_str().unwrap())),
        }
    }

    fn key(&self) -> ArrayKey<'_> {
        match self {
            Self::Integer(index) => ArrayKey::Integer(*index),
            Self::String(text) => ArrayKey::String(text),
        }
    }
}

impl Datum {
    fn from_fixture(value: &Value) -> Self {
        match value {
            Value::Object(object) => {
                let (kind, raw) = object.iter().next().unwrap();
                match kind.as_str() {
                    "float" => Self::Float(f64::from_bits(
                        u64::from_str_radix(raw.as_str().unwrap(), 16).unwrap(),
                    )),
                    "bytes" => Self::Bytes(from_hex(raw.as_str().unwrap())),
                    "array" => Self::Array(Self::entries(raw)),
                    "object" => Self::Object(
                        Self::entries(raw)
                            .into_iter()
                            .filter(|(key, _)| !matches!(key, Key::String(bytes) if bytes.starts_with(&[0])))
                            .collect(),
                    ),
                    "recursive" if raw == "object" => Self::RecursiveObject,
                    "recursive" => Self::RecursiveArray,
                    "nested_depth" => (0..raw.as_u64().unwrap() - 1)
                        .fold(Self::Array(vec![]), |node, _| {
                            Self::Array(vec![(Key::Integer(0), node)])
                        }),
                    _ => panic!("unknown oracle fixture: {value}"),
                }
            }
            scalar => Self::Scalar(scalar.clone()),
        }
    }

    fn entries(raw: &Value) -> Vec<(Key, Self)> {
        raw.as_array()
            .unwrap()
            .iter()
            .map(|pair| (Key::from_fixture(&pair[0]), Self::from_fixture(&pair[1])))
            .collect()
    }
}

impl JsonValue for Datum {
    fn json_kind(&self) -> JsonKind<'_> {
        match self {
            Self::Scalar(value) => value.json_kind(),
            Self::Float(value) => JsonKind::Float(*value),
            Self::Bytes(value) => JsonKind::String(value),
            Self::Array(value) => JsonKind::Array(borrow_entries(value)),
            Self::Object(value) => JsonKind::Object(borrow_entries(value)),
            Self::RecursiveArray => JsonKind::Array(Box::new(std::iter::once((
                ArrayKey::Integer(0),
                self as &dyn JsonValue,
            )))),
            Self::RecursiveObject => JsonKind::Object(Box::new(std::iter::once((
                ArrayKey::from("self"),
                self as &dyn JsonValue,
            )))),
        }
    }
}

fn borrow_entries(values: &[(Key, Datum)]) -> Entries<'_> {
    Box::new(
        values
            .iter()
            .map(|(key, value)| (key.key(), value as &dyn JsonValue)),
    )
}

fn from_hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
        .collect()
}

#[test]
fn escapes_match_laravel_e_byte_for_byte() {
    for line in include_str!("../../../conformance/encode/escape.jsonl").lines() {
        let case: Value = serde_json::from_str(line).unwrap();
        let data = from_hex(case["hex"].as_str().unwrap());
        let double = case["double"].as_bool().unwrap();
        let output = case["output"].as_str().unwrap().as_bytes();
        assert_eq!(
            escape_html_bytes(&data, double).as_bytes(),
            output,
            "{line}"
        );
        if let Ok(text) = std::str::from_utf8(&data) {
            assert_eq!(
                e_with_double_encode(text, double).as_bytes(),
                output,
                "{line}"
            );
            if double {
                assert_eq!(e(text).as_bytes(), output, "{line}");
            }
        }
    }
}

#[test]
fn encoders_match_php_85_and_laravel_13_byte_for_byte() {
    let mut failures = Vec::new();
    for line in include_str!("../../../conformance/encode/json-js.jsonl").lines() {
        let case: Value = serde_json::from_str(line).unwrap();
        let input = Datum::from_fixture(&case["value"]);
        let flags = case["flags"].as_array().map(|names| {
            JsonFlags::from_names(names.iter().map(|name| name.as_str().unwrap())).unwrap()
        });
        let depth = case["depth"]
            .as_i64()
            .map(|depth| i32::try_from(depth).unwrap());
        for (oracle, actual) in [
            ("json", json(&input, flags, depth)),
            ("js", js(&input, flags.unwrap_or_default(), depth)),
        ] {
            let actual = match actual {
                Ok(output) => value!({"output": output}),
                Err(error) => value!({"error": error.to_string()}),
            };
            if actual != case[oracle] {
                failures.push(format!(
                    "{} {oracle} with {}: expected {}, got {actual}",
                    case["name"], case["flags"], case[oracle],
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// A small deterministic generator keeps the properties reproducible without a fuzzing dependency.
struct Samples(u64);

impl Samples {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn bytes(&mut self) -> Vec<u8> {
        (0..self.next() % 80).map(|_| self.next() as u8).collect()
    }

    fn text(&mut self) -> String {
        (0..self.next() % 12)
            .map(|_| match self.next() % 3 {
                0 => ['<', '>', '\'', '"', '&', '/', '\\', '\n', '\0'][(self.next() % 9) as usize],
                1 => char::from(self.next() as u8),
                _ => char::from_u32((self.next() % 0x110000) as u32).unwrap_or('\u{fffd}'),
            })
            .collect()
    }

    fn value(&mut self, depth: u8) -> Value {
        match self.next() % if depth == 0 { 5 } else { 7 } {
            0 => Value::Null,
            1 => value!(self.next().is_multiple_of(2)),
            2 => value!(self.next() as i64),
            3 => value!(f64::from(self.next() as i32) / 16.0),
            4 => value!(self.text()),
            5 => Value::Array(
                (0..self.next() % 5)
                    .map(|_| self.value(depth - 1))
                    .collect(),
            ),
            _ => Value::Object(
                (0..self.next() % 5)
                    .map(|_| (self.text(), self.value(depth - 1)))
                    .collect(),
            ),
        }
    }
}

#[test]
fn escaping_handles_generated_arbitrary_bytes_and_unicode_without_panicking() {
    let mut samples = Samples(0xa6c2_d245_1cab_a2e7);
    for _ in 0..4096 {
        let text = samples.text();
        let arbitrary = samples.bytes();
        for double in [false, true] {
            let escaped = escape_html_bytes(&arbitrary, double);
            assert!(!escaped.contains(['<', '>', '"', '\'']));
            assert_eq!(
                escape_html_bytes(text.as_bytes(), double),
                e_with_double_encode(&text, double)
            );
        }
    }
}

#[test]
fn json_round_trips_generated_serde_values() {
    let mut samples = Samples(0x54f3_2dba_76af_7019);
    for _ in 0..4096 {
        let original = samples.value(5);
        let flags = JsonFlags::BLADE_DEFAULT | JsonFlags::PRESERVE_ZERO_FRACTION;
        let output = json(&original, Some(flags), None).unwrap();
        assert_eq!(serde_json::from_str::<Value>(&output).unwrap(), original);
    }
}
