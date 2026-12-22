//! Typed host values, the C# `IHostValue` of `Horizon.UI`'s `UISprite`, `UISpriteMask` and `UIScriptedLayout`: a thing
//! of the host's that answers for its own members, a function of it handed out as a member, another host value
//! handed out by one of those (`sprite.mask(...)`) and a script's function stored on it to be called later.

use std::{cell::RefCell, rc::Rc};

use horizon_hidl::{HostData, HostMember, HostRef, HostValue, Runtime, Value, host_ref};

fn host(_: &str, _: &[Value]) -> Result<Value, String> {
    Ok(Value::Null)
}

fn function(call: impl Fn(&[Value]) -> Result<HostData, String> + 'static) -> HostMember {
    HostMember::Function(Rc::new(call))
}

fn number(args: &[Value], at: usize) -> Result<usize, String> {
    match args.get(at) {
        Some(Value::Number(n)) => Ok(*n as usize),
        _ => Err(format!("argument {at} is a number")),
    }
}

/// What is drawn on a frame, as `UISpriteMask`: rows of solid pixels.
struct Mask {
    rows: Vec<Vec<bool>>,
}

impl Mask {
    fn width(&self) -> usize {
        self.rows.first().map_or(0, Vec::len)
    }
}

impl HostValue for Mask {
    fn type_name(&self) -> String {
        "mask".into()
    }

    fn get(&mut self, member: &str) -> HostMember {
        match member {
            "width" => Value::Number(self.width() as f64).into(),
            "height" => Value::Number(self.rows.len() as f64).into(),
            "solid" => {
                let rows = self.rows.clone();
                function(move |args| {
                    let (x, y) = (number(args, 0)?, number(args, 1)?);
                    Ok(
                        Value::Bool(rows.get(y).and_then(|r| r.get(x)).copied().unwrap_or(false))
                            .into(),
                    )
                })
            }
            "columns" => {
                let counts: Vec<Value> = (0..self.width())
                    .map(|x| Value::Number(self.rows.iter().filter(|r| r[x]).count() as f64))
                    .collect();
                function(move |_| Ok(Value::Array(counts.clone()).into()))
            }
            _ => HostMember::Missing,
        }
    }
}

/// As `UISprite`: values, functions, a host value out of a function, and nothing to change.
struct Sprite {
    masks: Rc<RefCell<Vec<HostRef>>>,
}

impl HostValue for Sprite {
    fn type_name(&self) -> String {
        "sprite".into()
    }

    fn get(&mut self, member: &str) -> HostMember {
        match member {
            "width" => Value::Number(32.0).into(),
            "height" => Value::Number(48.0).into(),
            "path" => Value::String("art/hero.json".into()).into(),
            "animations" => Value::Object(vec![
                ("idle".to_string(), Value::Number(4.0)),
                ("walk".to_string(), Value::Number(6.0)),
            ])
            .into(),
            "frames" => function(|args| match args {
                [Value::String(name)] => Ok(Value::Number(match name.as_str() {
                    "idle" => 4.0,
                    "walk" => 6.0,
                    _ => 0.0,
                })
                .into()),
                _ => Err("frames takes a name".to_string()),
            }),
            "mask" => {
                let masks = self.masks.clone();
                function(move |_| {
                    let mask = host_ref(Mask {
                        rows: vec![
                            vec![false, true, true],
                            vec![false, true, false],
                            vec![false, false, false],
                        ],
                    });
                    masks.borrow_mut().push(mask.clone());
                    Ok(HostData::Host(mask))
                })
            }
            _ => HostMember::Missing,
        }
    }

    fn set(&mut self, _: &str, _: &Value) -> Result<(), String> {
        Err("A sprite can't be changed.".to_string())
    }

    fn describe(&self) -> String {
        "sprite hero.json".to_string()
    }
}

/// As `UIScriptedLayout`: a function of the script stored to be called by the host later, and a title set on it.
struct Layout {
    title: Rc<RefCell<String>>,
    on_tick: Rc<RefCell<Option<Value>>>,
}

impl HostValue for Layout {
    fn type_name(&self) -> String {
        "panel of hero".into()
    }

    fn get(&mut self, member: &str) -> HostMember {
        match member {
            "title" => Value::String(self.title.borrow().clone()).into(),
            "on_tick" => self
                .on_tick
                .borrow()
                .clone()
                .map_or(HostMember::Missing, HostMember::from),
            _ => HostMember::Missing,
        }
    }

    fn set(&mut self, member: &str, value: &Value) -> Result<(), String> {
        match (member, value) {
            ("title", Value::String(text)) => {
                *self.title.borrow_mut() = text.clone();
                Ok(())
            }
            ("on_tick", Value::Function(_)) => {
                *self.on_tick.borrow_mut() = Some(value.clone());
                Ok(())
            }
            ("title" | "on_tick", _) => Err(format!("{member} is not set to that")),
            _ => Err(format!("A panel has no '{member}' to set.")),
        }
    }
}

fn sprite_runtime() -> (Runtime, Rc<RefCell<Vec<HostRef>>>) {
    let masks = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::new();
    runtime.define_host(
        "sprite",
        host_ref(Sprite {
            masks: masks.clone(),
        }),
    );
    (runtime, masks)
}

#[test]
fn members_functions_and_nested_host_values() {
    let (mut runtime, masks) = sprite_runtime();
    let got = runtime
        .run(
            r#"
            let mask = sprite.mask("walk", 0);
            [sprite.width, sprite.path, sprite.animations.walk, sprite.frames("idle"), sprite.frames("none"),
             typeof(sprite), typeof(mask), mask.width, mask.height, mask.solid(1, 0), mask.solid(0, 0), mask.solid(9, 9),
             mask.columns(), sprite.nothing, mask.nothing]
            "#,
            host,
        )
        .unwrap();
    let Value::Array(items) = got else {
        panic!("a list")
    };
    assert_eq!(
        items,
        vec![
            Value::Number(32.0),
            Value::String("art/hero.json".into()),
            Value::Number(6.0),
            Value::Number(4.0),
            Value::Number(0.0),
            Value::String("sprite".into()),
            Value::String("mask".into()),
            Value::Number(3.0),
            Value::Number(3.0),
            Value::Bool(true),
            Value::Bool(false),
            Value::Bool(false),
            Value::Array(vec![
                Value::Number(0.0),
                Value::Number(2.0),
                Value::Number(1.0)
            ]),
            Value::Null,
            Value::Null,
        ]
    );
    assert_eq!(masks.borrow().len(), 1);
}

#[test]
fn in_has_and_destructuring_ask_the_host() {
    let (mut runtime, _) = sprite_runtime();
    let got = runtime
        .run(
            r#"
            let { width, height, nothing } = sprite;
            [("width" in sprite), ("nothing" in sprite), has(sprite, "path"), has(sprite, "paths"), width, height, nothing]
            "#,
            host,
        )
        .unwrap();
    assert_eq!(
        got,
        Value::Array(vec![
            Value::Bool(true),
            Value::Bool(false),
            Value::Bool(true),
            Value::Bool(false),
            Value::Number(32.0),
            Value::Number(48.0),
            Value::Null,
        ])
    );
}

#[test]
fn setting_what_the_host_will_not_have_is_a_script_error() {
    let (mut runtime, _) = sprite_runtime();
    let error = runtime.run("sprite.width = 5", host).unwrap_err();
    assert!(
        error.message.contains("A sprite can't be changed."),
        "{}",
        error.message
    );
}

#[test]
fn host_values_are_the_same_thing_when_they_are_the_same_value() {
    let (mut runtime, masks) = sprite_runtime();
    let got = runtime
        .run(
            "let a = sprite.mask(\"x\"); let b = sprite.mask(\"x\"); let c = a; [a == c, a == b, sprite == sprite, text(sprite)]",
            host,
        )
        .unwrap();
    assert_eq!(
        got,
        Value::Array(vec![
            Value::Bool(true),
            Value::Bool(false),
            Value::Bool(true),
            Value::String("sprite hero.json".into()),
        ])
    );
    assert_eq!(masks.borrow().len(), 2);
}

#[test]
fn a_function_of_the_script_stored_on_a_host_value_is_called_later() {
    let title = Rc::new(RefCell::new(String::from("none")));
    let on_tick = Rc::new(RefCell::new(None));
    let mut runtime = Runtime::new();
    runtime.define_host(
        "panel",
        host_ref(Layout {
            title: title.clone(),
            on_tick: on_tick.clone(),
        }),
    );

    runtime
        .run(
            r#"
            let ticks = 0;
            panel.title = "Hero";
            panel.on_tick = func(dt) { ticks += dt; return ticks; };
            "#,
            host,
        )
        .unwrap();
    assert_eq!(*title.borrow(), "Hero");

    let function = on_tick
        .borrow()
        .clone()
        .expect("the host kept the function");
    assert_eq!(
        runtime
            .call(&function, &[Value::Number(2.0)], host)
            .unwrap(),
        Value::Number(2.0)
    );
    assert_eq!(
        runtime
            .call(&function, &[Value::Number(3.0)], host)
            .unwrap(),
        Value::Number(5.0)
    );
    assert_eq!(runtime.get("ticks"), Some(Value::Number(5.0)));

    assert_eq!(
        runtime.run("typeof(panel)", host).unwrap(),
        Value::String("panel of hero".into())
    );
    let refused = runtime.run("panel.colour = 1", host).unwrap_err();
    assert!(refused.message.contains("A panel has no 'colour' to set."));
    let wrong = runtime.run("panel.on_tick = 4", host).unwrap_err();
    assert!(wrong.message.contains("on_tick is not set to that"));
}

#[test]
fn a_host_callback_is_handed_the_text_of_a_host_value() {
    let (mut runtime, _) = sprite_runtime();
    // What a host callback is handed of one is its text, a plain `Value` can't carry the thing itself
    let mut seen = Vec::new();
    runtime
        .run("probe(sprite)", |name, args| {
            seen.push((name.to_string(), args.to_vec()));
            Ok(Value::Null)
        })
        .unwrap();
    assert_eq!(seen[0].1, vec![Value::String("sprite hero.json".into())]);
}
