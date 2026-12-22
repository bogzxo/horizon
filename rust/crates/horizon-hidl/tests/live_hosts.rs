//! Host values that cross the boundary as the things they are, the C# `IHostValue` handed to a native
//! (`args.Host<UISprite>(0)`) and returned from one: identity, nested in a list or an object, stored by a host
//! value's `Set`, and the plain callbacks that go on getting plain values.

use std::{cell::RefCell, rc::Rc};

use horizon_hidl::{
    HostData, HostMember, HostRef, HostValue, Runtime, Value, host_ref, host_with, same_host,
};

struct Part {
    name: String,
    size: f64,
}

impl HostValue for Part {
    fn type_name(&self) -> String {
        "part".into()
    }

    fn get(&mut self, member: &str) -> HostMember {
        match member {
            "name" => Value::String(self.name.clone()).into(),
            "size" => Value::Number(self.size).into(),
            _ => HostMember::Missing,
        }
    }

    fn data(&self) -> Option<Value> {
        Some(Value::Object(vec![
            ("name".to_string(), Value::String(self.name.clone())),
            ("size".to_string(), Value::Number(self.size)),
        ]))
    }
}

/// Takes parts with a live function, keeps the one a script sets as its root.
struct Panel {
    root: Rc<RefCell<Option<HostRef>>>,
    adopted: Rc<RefCell<Vec<HostRef>>>,
}

impl HostValue for Panel {
    fn type_name(&self) -> String {
        "panel".into()
    }

    fn get(&mut self, member: &str) -> HostMember {
        match member {
            "adopt" => {
                let adopted = self.adopted.clone();
                HostMember::Live(Rc::new(move |args| {
                    for arg in args {
                        match arg {
                            HostData::Host(part) => adopted.borrow_mut().push(part.clone()),
                            _ => return Err("adopt takes parts".to_string()),
                        }
                    }
                    Ok(HostData::Value(Value::Number(args.len() as f64)))
                }))
            }
            "root" => match &*self.root.borrow() {
                Some(part) => HostMember::Host(part.clone()),
                None => HostMember::Missing,
            },
            _ => HostMember::Missing,
        }
    }

    fn set_live(&mut self, member: &str, value: &HostData) -> Result<(), String> {
        match (member, value) {
            ("root", HostData::Host(part)) => {
                *self.root.borrow_mut() = Some(part.clone());
                Ok(())
            }
            _ => Err(format!("{member} takes a part")),
        }
    }
}

fn part(name: &str, size: f64) -> HostRef {
    host_ref(Part {
        name: name.into(),
        size,
    })
}

fn plain(_: &str, _: &[Value]) -> Result<Value, String> {
    Ok(Value::Null)
}

#[test]
fn a_live_callback_is_handed_the_host_values_as_they_are() {
    let (arm, other) = (part("arm", 2.0), part("leg", 3.0));
    let mut runtime = Runtime::new();
    runtime.define_host("arm", arm.clone());

    let mut seen: Vec<(String, Vec<HostData>)> = Vec::new();
    let result = runtime
        .run_live(
            r#"let got = register(arm, [1, arm], { a: arm, n: 5 }, [1, 2], "x"); typeof(got)"#,
            |name, args| {
                seen.push((name.to_string(), args.to_vec()));
                Ok(HostData::Host(other.clone()))
            },
        )
        .unwrap();
    // What the callback returned is a host value in the script again
    assert_eq!(result.as_value(), Some(&Value::String("part".into())));

    let (name, args) = &seen[0];
    assert_eq!(name, "register");
    assert!(same_host(args[0].as_host().unwrap(), &arm));
    let HostData::List(items) = &args[1] else {
        panic!("a list with a host value in it")
    };
    assert_eq!(items[0].as_value(), Some(&Value::Number(1.0)));
    assert!(same_host(items[1].as_host().unwrap(), &arm));
    let HostData::Object(entries) = &args[2] else {
        panic!("an object with a host value in it")
    };
    assert_eq!(entries[0].0, "a");
    assert!(same_host(entries[0].1.as_host().unwrap(), &arm));
    assert_eq!(entries[1].1.as_value(), Some(&Value::Number(5.0)));
    // Nothing of the host's in it, so it is the plain value it always was
    assert_eq!(
        args[3].as_value(),
        Some(&Value::Array(vec![Value::Number(1.0), Value::Number(2.0)]))
    );
    assert_eq!(args[4].as_value(), Some(&Value::String("x".into())));
    assert!(!same_host(args[0].as_host().unwrap(), &other));
}

#[test]
fn a_plain_callback_still_gets_plain_values_with_the_data_of_a_host_value() {
    let mut runtime = Runtime::new();
    runtime.define_host("arm", part("arm", 2.0));
    let mut seen = Vec::new();
    runtime
        .run("register(arm, [1, arm]); 1", |name, args| {
            seen.push((name.to_string(), args.to_vec()));
            Ok(Value::Null)
        })
        .unwrap();
    let data = Value::Object(vec![
        ("name".to_string(), Value::String("arm".into())),
        ("size".to_string(), Value::Number(2.0)),
    ]);
    assert_eq!(
        seen[0].1,
        vec![data.clone(), Value::Array(vec![Value::Number(1.0), data])]
    );
    // And a value that says nothing of its own is its description
    struct Bare;
    impl HostValue for Bare {
        fn type_name(&self) -> String {
            "bare".into()
        }
        fn get(&mut self, _: &str) -> HostMember {
            HostMember::Missing
        }
    }
    runtime.define_host("bare", host_ref(Bare));
    assert_eq!(
        runtime.run("[bare]", plain).unwrap(),
        Value::Array(vec![Value::String("bare".into())])
    );
}

#[test]
fn live_functions_take_and_return_host_values_nested_too() {
    let (arm, leg) = (part("arm", 2.0), part("leg", 3.0));
    let mut runtime = Runtime::new();
    runtime.define_host("arm", arm.clone());
    runtime.define_host("leg", leg.clone());
    runtime.define_live_function("pair", |args| Ok(HostData::List(args.to_vec())));
    runtime.define_live_function("first", |args| match args.first() {
        Some(HostData::List(items)) => Ok(items[0].clone()),
        _ => Err("first takes a list with a host value in it".to_string()),
    });

    let got = runtime
        .run(
            "let p = pair(arm, 5, leg); [typeof(p[0]), p[0].name, p[1], p[2].size, first([leg, arm]).name]",
            plain,
        )
        .unwrap();
    assert_eq!(
        got,
        Value::Array(vec![
            Value::String("part".into()),
            Value::String("arm".into()),
            Value::Number(5.0),
            Value::Number(3.0),
            Value::String("leg".into()),
        ])
    );
    let error = runtime.run("first([1])", plain).unwrap_err();
    assert!(
        error.message.contains("first takes a list"),
        "{}",
        error.message
    );
}

#[test]
fn what_a_script_holds_comes_back_as_the_host_value() {
    let arm = part("arm", 2.0);
    let mut runtime = Runtime::new();
    runtime.define_host("arm", arm.clone());
    let ended = runtime
        .run_live("let held = arm; held", |_, _| {
            Ok(HostData::Value(Value::Null))
        })
        .unwrap();
    assert!(same_host(ended.as_host().unwrap(), &arm));
    assert!(same_host(
        runtime.get_live("held").unwrap().as_host().unwrap(),
        &arm
    ));
    // For a plain reader it is its data
    assert_eq!(
        runtime.get("held"),
        Some(Value::Object(vec![
            ("name".to_string(), Value::String("arm".into())),
            ("size".to_string(), Value::Number(2.0)),
        ]))
    );
}

#[test]
fn a_function_the_host_stored_is_called_later_with_a_host_value() {
    let arm = part("arm", 2.0);
    let mut runtime = Runtime::new();
    let function = runtime
        .run_live("let f = func(p) { return p.size * 2; }; f", |_, _| {
            Ok(HostData::Value(Value::Null))
        })
        .unwrap();
    let HostData::Value(function) = function else {
        panic!("a function is a value")
    };
    let mut asked = Vec::new();
    let result = runtime
        .call_live(&function, &[HostData::Host(arm.clone())], |name, _| {
            asked.push(name.to_string());
            Ok(HostData::Value(Value::Null))
        })
        .unwrap();
    assert_eq!(result.as_value(), Some(&Value::Number(4.0)));
    assert!(asked.is_empty());
}

#[test]
fn a_host_value_takes_host_values_by_set_and_by_live_functions() {
    let (arm, leg) = (part("arm", 2.0), part("leg", 3.0));
    let (root, adopted) = (
        Rc::new(RefCell::new(None)),
        Rc::new(RefCell::new(Vec::new())),
    );
    let mut runtime = Runtime::new();
    runtime.define_host("arm", arm.clone());
    runtime.define_host("leg", leg.clone());
    runtime.define_host(
        "panel",
        host_ref(Panel {
            root: root.clone(),
            adopted: adopted.clone(),
        }),
    );

    let got = runtime
        .run(
            "panel.root = arm; [panel.adopt(leg, arm), panel.root.name]",
            plain,
        )
        .unwrap();
    assert_eq!(
        got,
        Value::Array(vec![Value::Number(2.0), Value::String("arm".into())])
    );
    assert!(same_host(root.borrow().as_ref().unwrap(), &arm));
    assert!(same_host(&adopted.borrow()[0], &leg));
    assert!(same_host(&adopted.borrow()[1], &arm));

    let error = runtime.run("panel.root = 5", plain).unwrap_err();
    assert!(
        error.message.contains("root takes a part"),
        "{}",
        error.message
    );
    let error = runtime.run("panel.adopt(1)", plain).unwrap_err();
    assert!(
        error.message.contains("adopt takes parts"),
        "{}",
        error.message
    );
}

#[test]
fn the_host_gets_its_own_type_back_from_a_handle() {
    let arm = part("arm", 2.0);
    assert_eq!(host_with::<Part, _>(&arm, |p| p.size), Some(2.0));
    assert_eq!(host_with::<Part, _>(&arm, |p| p.size = 9.0), Some(()));
    let mut runtime = Runtime::new();
    runtime.define_host("arm", arm.clone());
    assert_eq!(runtime.run("arm.size", plain).unwrap(), Value::Number(9.0));
    // Not a panel, and not while it is borrowed
    assert!(host_with::<Panel, _>(&arm, |_| ()).is_none());
    let held = arm.borrow();
    assert!(host_with::<Part, _>(&arm, |_| ()).is_none());
    drop(held);
}
