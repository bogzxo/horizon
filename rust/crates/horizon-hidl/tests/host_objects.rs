//! Host objects, the C# `Natives.Object(("health", Natives.Property(...)), ("hurt", Natives.Action(...)))` of
//! `HidlTests.HostObjectsThroughNatives`, and the host functions and values that go with them.

mod common;

use horizon_hidl::{HostObject, Runtime, Value};
use std::{cell::Cell, rc::Rc};

fn host(_: &str, _: &[Value]) -> Result<Value, String> {
    Ok(Value::Null)
}

fn fight(health: &Rc<Cell<f64>>) -> HostObject {
    let (read, write, hurt) = (health.clone(), health.clone(), health.clone());
    HostObject::new()
        .property_mut(
            "health",
            move || Ok(Value::Number(read.get())),
            move |value| match value {
                Value::Number(n) => {
                    write.set(*n);
                    Ok(())
                }
                _ => Err("health is a number".to_string()),
            },
        )
        .function("hurt", move |args| match args.first() {
            Some(Value::Number(n)) => {
                hurt.set(hurt.get() - n);
                Ok(Value::Null)
            }
            _ => Err("hurt takes a number".to_string()),
        })
        .value("round", Value::Number(2.0))
}

#[test]
fn host_objects_through_natives() {
    let health = Rc::new(Cell::new(100.0));
    let mut runtime = Runtime::new();
    runtime.define_object("fight", fight(&health));

    let result = runtime.run("fight.hurt(30); fight.health", host).unwrap();
    assert_eq!(result, Value::Number(70.0));
    assert_eq!(health.get(), 70.0);

    // A constant of the library, a script can't put another thing over it
    assert!(runtime.run("fight = 1", host).is_err());
}

#[test]
fn a_property_is_written_where_the_host_keeps_it() {
    let health = Rc::new(Cell::new(100.0));
    let mut runtime = Runtime::new();
    runtime.define_object("fight", fight(&health));

    runtime.run("fight.health = 40", host).unwrap();
    assert_eq!(health.get(), 40.0);
    runtime.run("fight.health -= 15", host).unwrap();
    assert_eq!(health.get(), 25.0);
    runtime.run("fight.health += fight.round", host).unwrap();
    assert_eq!(health.get(), 27.0);

    let error = runtime.run("fight.health = \"a\"", host).unwrap_err();
    assert!(
        error.message.contains("health is a number"),
        "{}",
        error.message
    );
}

#[test]
fn a_property_without_a_setter_can_be_read_but_not_changed() {
    let mut runtime = Runtime::new();
    runtime.define_object(
        "clock",
        HostObject::new().property("ticks", || Ok(Value::Number(12.0))),
    );
    assert_eq!(
        runtime.run("clock.ticks + 1", host).unwrap(),
        Value::Number(13.0)
    );
    let error = runtime.run("clock.ticks = 3", host).unwrap_err();
    assert!(
        error.message.contains("can be read but not changed"),
        "{}",
        error.message
    );
}

#[test]
fn what_a_getter_says_is_what_a_script_gets_every_time() {
    let ticks = Rc::new(Cell::new(0.0));
    let read = ticks.clone();
    let mut runtime = Runtime::new();
    runtime.define_object(
        "clock",
        HostObject::new().property("ticks", move || {
            read.set(read.get() + 1.0);
            Ok(Value::Number(read.get()))
        }),
    );
    let result = runtime
        .run("[clock.ticks, clock.ticks, clock.ticks]", host)
        .unwrap();
    assert_eq!(
        result,
        Value::Array(vec![
            Value::Number(1.0),
            Value::Number(2.0),
            Value::Number(3.0)
        ])
    );
}

#[test]
fn spreading_or_handing_over_an_object_takes_what_the_properties_are_now() {
    let health = Rc::new(Cell::new(100.0));
    let mut runtime = Runtime::new();
    runtime.define_object("fight", fight(&health));

    let copy = runtime
        .run("let copy = { ...fight }; copy.health", host)
        .unwrap();
    assert_eq!(copy, Value::Number(100.0));
    // A copy is a copy, the host's value has moved on
    health.set(1.0);
    assert_eq!(
        runtime.run("copy.health", host).unwrap(),
        Value::Number(100.0)
    );
    assert_eq!(
        runtime.run("fight.health", host).unwrap(),
        Value::Number(1.0)
    );

    let values = runtime.run("values({ a: fight.health })", host).unwrap();
    assert_eq!(values, Value::Array(vec![Value::Number(1.0)]));
    let walked = runtime
        .run(
            "let seen = []; for (k, v in fight) { if (k == \"health\") seen.push(v); } seen",
            host,
        )
        .unwrap();
    assert_eq!(walked, Value::Array(vec![Value::Number(1.0)]));
}

#[test]
fn objects_nest_and_functions_get_plain_values() {
    let mut runtime = Runtime::new();
    runtime.define_object(
        "game",
        HostObject::new().object(
            "player",
            HostObject::new()
                .value("name", Value::String("Ryu".into()))
                .function("greet", |args| match args {
                    [Value::String(who)] => Ok(Value::String(format!("hi {who}"))),
                    _ => Err("greet takes a name".to_string()),
                }),
        ),
    );
    assert_eq!(
        runtime
            .run("game.player.greet(game.player.name)", host)
            .unwrap(),
        Value::String("hi Ryu".into())
    );
    let error = runtime.run("game.player.greet(1)", host).unwrap_err();
    assert!(
        error.message.contains("greet takes a name"),
        "{}",
        error.message
    );
}

#[test]
fn a_function_defined_for_every_script_can_be_called_by_name() {
    let mut runtime = Runtime::new();
    runtime.define_function("twice", |args| match args {
        [Value::Number(n)] => Ok(Value::Number(n * 2.0)),
        _ => Err("twice takes a number".to_string()),
    });
    runtime.define_value("screen_width", &Value::Number(1280.0));
    assert_eq!(
        runtime.run("twice(screen_width / 2)", host).unwrap(),
        Value::Number(1280.0)
    );
    assert_eq!(
        runtime.run("typeof(twice)", host).unwrap(),
        Value::String("function".into())
    );
    // and the library is still there after a reset, a host's functions are part of it
    runtime.run("let mine = 1; reset()", host).unwrap();
    assert_eq!(runtime.run("twice(1)", host).unwrap(), Value::Number(2.0));
    assert!(runtime.globals().is_empty());
}

#[test]
fn a_top_level_property_reads_and_writes_the_hosts_value() {
    let volume = Rc::new(Cell::new(0.5));
    let (read, write) = (volume.clone(), volume.clone());
    let mut runtime = Runtime::new();
    runtime.define_property(
        "volume",
        move || Ok(Value::Number(read.get())),
        move |v| match v {
            Value::Number(n) => {
                write.set(*n);
                Ok(())
            }
            _ => Err("volume is a number".to_string()),
        },
    );
    assert_eq!(runtime.run("volume * 2", host).unwrap(), Value::Number(1.0));
    runtime.run("volume = 0.25", host).unwrap();
    assert_eq!(volume.get(), 0.25);
    runtime.run("volume += 0.25", host).unwrap();
    assert_eq!(volume.get(), 0.5);
}

#[test]
fn what_a_run_handed_the_host_has_the_properties_read() {
    let health = Rc::new(Cell::new(9.0));
    let mut runtime = Runtime::new();
    runtime.define_object("fight", fight(&health));
    let value = runtime
        .run("let seen = { now: fight.health, all: fight }; seen", host)
        .unwrap();
    let Value::Object(entries) = value else {
        panic!("an object")
    };
    assert_eq!(entries[0], ("now".to_string(), Value::Number(9.0)));
    let Value::Object(all) = &entries[1].1 else {
        panic!("an object")
    };
    assert!(
        all.iter()
            .any(|(k, v)| k == "health" && *v == Value::Number(9.0))
    );
}
