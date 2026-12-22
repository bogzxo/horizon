//! What the regression sources share: running a bit of source and looking at what comes out. They are the
//! `Horizon.Tests/Scripting/Hidl*Tests.cs` of the C# runtime, source by source, see `docs/coverage/hidl-compat.md`.
#![allow(dead_code)]

use horizon_hidl::{Error, Runtime, Value};

pub fn run(source: &str) -> Result<Value, Error> {
    Runtime::new().run(source, |name, _| Err(format!("no host for '{name}'")))
}

pub fn ok(source: &str) -> Value {
    match run(source) {
        Ok(value) => value,
        Err(error) => panic!("{source:?} failed: {error}"),
    }
}

pub fn number(source: &str) -> f64 {
    match ok(source) {
        Value::Number(n) => n,
        other => panic!("{source:?} came to {other:?}, not a number"),
    }
}

pub fn text(source: &str) -> String {
    match ok(source) {
        Value::String(s) => s,
        other => panic!("{source:?} came to {other:?}, not a text"),
    }
}

pub fn boolean(source: &str) -> bool {
    match ok(source) {
        Value::Bool(b) => b,
        other => panic!("{source:?} came to {other:?}, not a boolean"),
    }
}

/// The message of the error a program ends with, a failure of the test when it doesn't.
pub fn error_of(source: &str) -> Error {
    match run(source) {
        Ok(value) => panic!("{source:?} should have failed, it came to {value:?}"),
        Err(error) => error,
    }
}

pub fn approx(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-5
}

#[track_caller]
pub fn assert_number(source: &str, expected: f64) {
    let got = number(source);
    assert!(
        approx(got, expected),
        "{source:?} came to {got}, expected {expected}"
    );
}
