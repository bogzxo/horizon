//! What somebody outside the scripts asks of a running game: the value of an expression between two ticks, and a line of HIDL that
//! runs in the scene.
//!
//! The first is only read. It calls nothing and makes nothing, so a game that is looked at goes on exactly as one that isn't.
//! The second is compiled like a test in the scene, `@scene(scenes.Yard) test "…"`, so it has all that a script has, with the
//! same words for what is wrong with it. It is gone again when it is over.

use hidl_compiler::mir::Binary;
use hidl_runtime::Value as Vm;
use hidl_syntax::{Ast, NodeId, NodeKind as N, ParseOptions};

use super::*;

/// The script that a line from outside stands in. No project has a file with such a name.
const PATH: &str = "outside/Outside.hor";
const TEST: &str = "a line from outside";
/// The same as the name of its entity.
const ENTITY: &str = "\"a line from outside\"";
/// The line of the script on which the code begins.
const FIRST: usize = 3;
/// Stands before the value in what the line prints.
const MARK: char = '\u{2}';
/// How deep an expression may be, and how long.
const DEEPEST: usize = 32;
const LONGEST: usize = 2048;
/// Characters of a value, if nobody asks for more.
const WIDTH: usize = 400;

/// An expression that was read once, to be asked again and again.
#[derive(Debug)]
pub struct Question {
    ast: Arc<Ast>,
    root: NodeId,
    /// Characters of its value at most.
    width: usize,
}

impl Question {
    /// What is wrong with it if nobody could ever answer it.
    pub fn new(expression: &str) -> Result<Self, String> {
        if expression.len() > LONGEST {
            return Err(format!("an expression has at most {LONGEST} characters"));
        }
        let source = format!("let asked = {expression};");
        let parsed = hidl_syntax::parse(&source, ParseOptions::default());
        if let Some(error) = parsed.errors.first() {
            return Err(format!("`{expression}` can't be read: {}", error.message));
        }
        let ast = parsed.ast;
        let only = match ast.nodes[ast.root].children[..] {
            [only] => ast.nodes[only].children.last().copied(),
            _ => None,
        };
        let root = only.ok_or_else(|| format!("`{expression}` isn't one expression"))?;
        Ok(Self { ast, root, width: WIDTH })
    }

    /// The same question for somebody who reads a value of up to `width` characters.
    pub fn at_length(self, width: usize) -> Self {
        Self { width, ..self }
    }

    fn text(&self, node: NodeId) -> &str {
        self.ast.nodes[node].span.text(self.ast.source()).unwrap_or_default()
    }
}

/// The value an expression has now.
#[derive(Clone, Debug, PartialEq)]
pub struct Answered {
    /// On one line, as the debugger shows it.
    pub text: String,
    /// Whether it is `true`. `None` for what is neither true nor false.
    pub holds: Option<bool>,
}

/// Where the names of a question begin, in the heap of the scripts.
#[derive(Clone, Copy)]
pub(in crate::gameplay) struct NamesBegin {
    anchor: Handle<Object>,
    world: Handle<Object>,
    input: Handle<Object>,
}

impl NamesBegin {
    /// As [`GameplayHost::ask`], also while the scripts run.
    pub(in crate::gameplay) fn ask(self, vm: &hidl_runtime::Vm, question: &Question) -> Result<Answered, String> {
        let reader = Reader { vm, names: self };
        let asked = &question.ast.nodes[question.root];
        if asked.kind == N::List {
            // Nothing is made in the heap for it, so each value stands for itself.
            let value = |node: &NodeId| Ok(vm.heap().show_line(&reader.inside(reader.answer(question, *node, 1)?), question.width));
            let values = asked.children.iter().map(value).collect::<Result<Vec<_>, String>>()?;
            return Ok(Answered { text: format!("[{}]", values.join(", ")), holds: None });
        }
        let value = reader.answer(question, question.root, 0)?;
        let value = reader.inside(value);
        let holds = match value {
            Vm::Bool(value) => Some(value),
            _ => None,
        };
        Ok(Answered { text: vm.heap().show_line(&value, question.width), holds })
    }
}

struct Reader<'a> {
    vm: &'a hidl_runtime::Vm,
    names: NamesBegin,
}

impl Reader<'_> {
    /// A variable that another function has too is in a cell.
    fn inside(&self, mut value: Vm) -> Vm {
        while let Vm::Cell(cell) = value {
            match self.vm.heap().cell(cell) {
                Ok(inner) => value = inner.clone(),
                Err(_) => break,
            }
        }
        value
    }

    fn answer(&self, question: &Question, node: NodeId, depth: usize) -> Result<Vm, String> {
        if depth > DEEPEST {
            return Err("the expression is too deep".into());
        }
        let ast = &question.ast;
        let here = &ast.nodes[node];
        let part = |at: usize| {
            let child = *here.children.get(at).ok_or("something is missing in the expression")?;
            self.answer(question, child, depth + 1).map(|value| self.inside(value))
        };
        let operator = here.operator.and_then(|span| span.text(ast.source())).unwrap_or_default();
        match here.kind {
            N::Literal => literal(question.text(node)),
            N::Name => self.named(question.text(node)),
            N::Group => part(0),
            N::Member => {
                let name = here.name.and_then(|span| span.text(ast.source())).ok_or("a name is missing after the dot")?;
                let of = part(0)?;
                self.member(&of, name).ok_or_else(|| self.lacks(question.text(here.children[0]), &of, name))
            }
            N::Index => self.vm.debug_index(&part(0)?, &part(1)?).map_err(|trap| trap.to_string()),
            N::Unary => match (operator, part(0)?) {
                ("!", Vm::Bool(value)) => Ok(Vm::Bool(!value)),
                ("-", Vm::Int(value)) => Ok(Vm::Int(value.wrapping_neg())),
                ("-", Vm::F64(value)) => Ok(Vm::F64(-value)),
                ("-", Vm::F32(value)) => Ok(Vm::F32(-value)),
                _ => Err(format!("`{operator}` can't stand before `{}`", question.text(here.children[0]))),
            },
            N::Binary => {
                let left = part(0)?;
                match (operator, &left) {
                    ("&&", Vm::Bool(false)) | ("||", Vm::Bool(true)) => Ok(left),
                    ("&&" | "||", Vm::Bool(_)) => part(1),
                    ("??", Vm::Null) => part(1),
                    ("??", _) => Ok(left),
                    _ => self.compute(operator, &left, &part(1)?),
                }
            }
            N::CompareChain => {
                let mut left = part(0)?;
                for (at, span) in ast.operators(node).enumerate() {
                    let right = part(at + 1)?;
                    if self.compute(span.text(ast.source()).unwrap_or_default(), &left, &right)? != Vm::Bool(true) {
                        return Ok(Vm::Bool(false));
                    }
                    left = right;
                }
                Ok(Vm::Bool(true))
            }
            N::Conditional => match part(0)? {
                Vm::Bool(true) => part(1),
                Vm::Bool(false) => part(2),
                _ => Err("what stands before the `?` is neither true nor false".into()),
            },
            _ => Err(format!("`{}` would run something, and values are only read here", question.text(node))),
        }
    }

    fn compute(&self, operator: &str, left: &Vm, right: &Vm) -> Result<Vm, String> {
        let known = match operator {
            "+" => Binary::Add,
            "-" => Binary::Sub,
            "*" => Binary::Mul,
            "/" => Binary::Div,
            "%" => Binary::Rem,
            "==" => Binary::Eq,
            "!=" => Binary::Ne,
            "<" => Binary::Lt,
            "<=" => Binary::Le,
            ">" => Binary::Gt,
            ">=" => Binary::Ge,
            _ => return Err(format!("`{operator}` isn't known here")),
        };
        self.vm.debug_binary(known, left, right).map_err(|trap| trap.to_string())
    }

    /// `scene`, `world`, `input` and the others that a script has, or else an entity.
    fn named(&self, name: &str) -> Result<Vm, String> {
        let heap = self.vm.heap();
        let anchor = heap.object(self.names.anchor).map_err(|trap| trap.to_string())?;
        if let Some(value) = anchor.get(name).filter(|_| !name.starts_with('$')) {
            return Ok(value.clone());
        }
        match name {
            "world" => return Ok(Vm::Object(self.names.world)),
            "input" => return Ok(Vm::Object(self.names.input)),
            _ => {}
        }
        let scene = anchor.get("scene").cloned().unwrap_or(Vm::Null);
        self.member(&scene, name).ok_or_else(|| format!("there is no `{name}`, neither as an entity of the scene nor as something that scripts know"))
    }

    fn member(&self, of: &Vm, name: &str) -> Option<Vm> {
        let heap = self.vm.heap();
        let held = match of {
            Vm::Object(object) => heap.object(*object).ok()?.get(name).cloned(),
            Vm::Map(map) => heap.map(*map).ok()?.get(name).cloned(),
            Vm::List(list) | Vm::Tuple(list) if name == "length" => Some(Vm::Int(heap.list(*list).ok()?.len() as i64)),
            Vm::Text(text) if name == "length" => Some(Vm::Int(text.as_str().chars().count() as i64)),
            _ => None,
        };
        let value = held.or_else(|| self.vm.debug_member(of, name).ok())?;
        // What is worked out when somebody reads it is a function here, and nothing is called.
        (!matches!(value, Vm::Closure(_))).then_some(value)
    }

    fn lacks(&self, what: &str, of: &Vm, name: &str) -> String {
        if matches!(of, Vm::Null) {
            return format!("`{what}` is null");
        }
        let Vm::Object(object) = of else { return format!("`{what}` has no `{name}`") };
        let Ok(object) = self.vm.heap().object(*object) else { return format!("`{what}` is gone") };
        let has = object.iter().filter(|(key, value)| !key.as_str().starts_with(['$', '_']) && !matches!(value, Vm::Closure(_)));
        let mut has: Vec<&str> = has.map(|(key, _)| key.as_str()).collect();
        if has.is_empty() {
            let when = if what == "scene" { ". Its entities are there after the first tick" } else { "" };
            return format!("`{what}` has nothing in it, so no `{name}` either{when}");
        }
        has.sort_unstable();
        const SHOWN: usize = 24;
        let more = if has.len() > SHOWN { format!(" and {} more", has.len() - SHOWN) } else { String::new() };
        has.truncate(SHOWN);
        format!("`{what}` has no `{name}`. It has {}{more}", has.join(", "))
    }
}

impl GameplayHost {
    /// Whether the project or the engine has an action of this name. The mouse and the pointer are some too.
    pub fn knows_action(&self, action: &str) -> bool {
        self.rebound.knows(action) || ["look_x", "look_y", "pointer_x", "pointer_y"].contains(&action)
    }

    /// What `question` comes to now. Names are those a script has, as in `scene.Gate.position.y > 3.0`, and an entity can
    /// also be called by its name alone.
    pub fn ask(&self, question: &Question) -> Result<Answered, String> {
        self.names_begin().ask(&self.vm, question)
    }

    pub(in crate::gameplay) fn names_begin(&self) -> NamesBegin {
        NamesBegin { anchor: self.globals.anchor, world: self.globals.world_view, input: self.globals.input }
    }

    /// Lets `code` run in the scene at the end of the next tick. An expression has a value, which
    /// [`outside_end`](Self::outside_end) gives. It may also be statements, and one alone needs no semicolon.
    pub fn run_outside(&mut self, world: &mut World, code: &str) -> Result<(), GameplayError> {
        if self.test.is_some() {
            return Err(GameplayError::Script("a test or another line runs already".into()));
        }
        let path = self.assets.as_ref().map(|assets| assets.name().to_owned()).unwrap_or_default();
        let scene = self.rules.scenes.iter().find(|(_, file)| *file == path).map(|(name, _)| name.clone());
        let scene = scene.ok_or_else(|| GameplayError::Script(format!("`{path}` is no scene of the project")))?;
        let code = code.trim();
        let statements = |code: &str, end: &str| format!("namespace Outside;\n@scene(scenes.{scene}) test {ENTITY} {{\n{code}{end}\n}}\n");
        let taken = match code.ends_with([';', '}']) {
            true => self.reload_scripts(world, &[ScriptSource::new(PATH, statements(code, ""))]),
            false => {
                let text = format!("namespace Outside;\n@scene(scenes.{scene}) test {ENTITY} {{ let outside_value =\n{code}\n; print($\"{MARK}{{outside_value}}\"); }}\n");
                match self.reload_scripts(world, &[ScriptSource::new(PATH, text)]) {
                    // `scene.Hero.position = (0, 20)` has no value and is right without its semicolon.
                    Err(GameplayError::Compile(first)) => {
                        let second = self.reload_scripts(world, &[ScriptSource::new(PATH, statements(code, ";"))]);
                        second.map_err(|_| GameplayError::Compile(first))
                    }
                    other => other,
                }
            }
        };
        taken.map_err(|why| in_the_line(why, code.lines().count()))?;
        self.outside = true;
        if let Err(why) = self.run_test(TEST) {
            self.stop_outside(world);
            return Err(why);
        }
        self.place_test(world);
        Ok(())
    }

    /// How a line from outside went, once it is over. `Ok` is its value, or nothing for statements.
    pub fn outside_end(&mut self, world: &mut World) -> Option<Result<Option<String>, String>> {
        let end = self.outside.then(|| self.test_end(world))??;
        self.collect_output();
        self.hear_outside();
        self.stop_outside(world);
        Some(match end {
            TestEnd::Passed => Ok(self.outside_said.take()),
            TestEnd::Failed { why, at } => Err(match at {
                Some((path, line)) if path != PATH => format!("{path}:{line}: {why}"),
                Some((_, line)) if line > FIRST => format!("line {}: {why}", line + 1 - FIRST),
                _ => why,
            }),
            TestEnd::Stopped { .. } => Err("it was stopped".into()),
        })
    }

    /// Takes the line away again, also one that still waits for something. After a fault in it the game is as it was before it.
    pub fn stop_outside(&mut self, world: &mut World) {
        if !std::mem::take(&mut self.outside) {
            return;
        }
        if let Some(entity) = self.test.take().and_then(|test| test.entity()) {
            world.destroy(entity);
        }
        // A program that runs can't lose a file, so this one stays, with nothing in it.
        if let Err(why) = self.reload_scripts(world, &[ScriptSource::new(PATH, "namespace Outside;\n")]) {
            self.say(format!("a line from outside couldn't be taken away: {why}"));
        }
        // After a fault the game went back to a tick that may have had it already.
        if let Some(entity) = world.find(ENTITY) {
            world.destroy(entity);
        }
    }

    /// Takes the value of a line from outside out of what the scripts printed.
    pub(super) fn hear_outside(&mut self) {
        if !self.outside || !self.output.contains(MARK) {
            return;
        }
        let printed = std::mem::take(&mut self.output);
        for line in printed.split_inclusive('\n') {
            match line.strip_prefix(MARK) {
                Some(value) => self.outside_said = Some(value.trim_end().to_owned()),
                None => self.output.push_str(line),
            }
        }
    }
}

/// Calls the lines of what was sent by their own number, of which it has `lines`, and not by that in the script around them.
fn in_the_line(why: GameplayError, lines: usize) -> GameplayError {
    let GameplayError::Compile(problems) = why else { return why };
    let own = |problem: &String| {
        let (line, said) = problem.strip_prefix(PATH)?.strip_prefix(':')?.split_once(": ")?;
        // The script goes on behind the code, and that is where something is missing that the code should end with.
        Some(format!("line {}: {said}", (line.parse::<usize>().ok()? + 1).saturating_sub(FIRST).clamp(1, lines.max(1))))
    };
    let said: Vec<String> = problems.iter().map(|problem| own(problem).unwrap_or_else(|| problem.clone())).collect();
    GameplayError::Script(format!("this line of HIDL isn't right. {}", said.join("\n")))
}

fn literal(text: &str) -> Result<Vm, String> {
    let wrong = || format!("`{text}` can't be read");
    let number = text.replace('_', "");
    Ok(match text {
        "true" => Vm::Bool(true),
        "false" => Vm::Bool(false),
        "null" => Vm::Null,
        _ if text.starts_with('"') && text.ends_with('"') && text.len() > 1 => {
            let inner = &text[1..text.len() - 1];
            if inner.contains(['\\', '{']) {
                return Err(format!("{text} can't be read here, only plain text"));
            }
            Vm::Text(inner.into())
        }
        _ => match number.parse::<i64>() {
            Ok(whole) => Vm::Int(whole),
            Err(_) => Vm::F64(number.parse().map_err(|_| wrong())?),
        },
    })
}
