//! A plugin of a terminal application: a folder with a `plugin.hor` in it. The file says what the plugin is
//! (`let plugin = { name, description, version, author }`), registers its commands as it runs, and has functions the
//! host calls when things happen ([`HOOKS`]), in a runtime of its own with the terminal object the only thing it is
//! handed, under the name `terminal` and any others the application keeps (Dusk's `dusk`).
//!
//! The terminal object is made of what the application lists in a [`TerminalApi`]. A member of it is a function of the
//! script that hands its arguments to the [`PluginHost`], so everything a plugin can do to the application is a call the
//! application answers, and a function the plugin hands over (a command) comes to the host as a [`Value::Function`] to
//! be run later with [`TerminalPlugin::invoke`].
//!
//! Nothing is read or run until the host calls [`TerminalPlugin::load`], and a plugin's file is the only file it reads
//! (`include` stays inside its folder). A call is stopped after a second where there are threads and a clock
//! (see [`Guard`]), and what went wrong with a plugin is kept in [`TerminalPlugin::failed`] and leaves it done for.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use horizon_hidl::{Error, Runtime, Value};

use super::guard::Guard;

/// The name of a plugin's file.
pub const FILE: &str = "plugin.hor";

/// The hooks a plugin can have, the functions the host calls by name when something happens: the name, the
/// parameters and what it is for.
pub const HOOKS: &[(&str, &str, &str)] = &[
    (
        "on_start",
        "terminal",
        "Once, when the program is up and the first tab is open.",
    ),
    (
        "on_tabs",
        "terminal",
        "A tab opened, closed, renamed or another one picked.",
    ),
    (
        "on_focus",
        "terminal",
        "The keyboard went to another terminal.",
    ),
    (
        "on_exit",
        "terminal, code",
        "A shell ended, with its exit code.",
    ),
    (
        "on_theme",
        "terminal, name",
        "The theme changed, with its name.",
    ),
    (
        "on_line",
        "terminal, line",
        "A line was run in a shell, with what was typed.",
    ),
];

/// How long a plugin's call may take.
pub const CALL_LIMIT: Duration = Duration::from_secs(1);

/// The name a member of the terminal object calls the host by, which no plugin has a reason to declare.
const HOST_NAME: &str = "__terminal";

/// The application's answers to what a plugin does with the terminal object.
pub trait PluginHost {
    /// `plugin` called `terminal.<member>(args)`, `plugin` being its folder's name. Arguments the plugin left off the
    /// end are not in `args`. What is returned is the value of the call, an error is the script's error.
    fn call(&mut self, plugin: &str, member: &str, args: &[Value]) -> Result<Value, String>;
}

/// A function of the terminal object: its name and how many arguments it takes at most.
#[derive(Clone, Debug)]
pub struct ApiMember {
    pub name: String,
    pub parameters: usize,
}

impl ApiMember {
    #[must_use]
    pub fn new(name: impl Into<String>, parameters: usize) -> Self {
        Self {
            name: name.into(),
            parameters,
        }
    }
}

/// What the terminal object is: the names it is declared under and the functions it has.
#[derive(Clone, Debug, Default)]
pub struct TerminalApi {
    pub names: Vec<String>,
    pub members: Vec<ApiMember>,
    /// Members that are text and not functions (`host`, `plugin_folder`): the name and the text.
    pub values: Vec<(String, String)>,
}

impl TerminalApi {
    #[must_use]
    pub fn new(
        names: impl IntoIterator<Item = impl Into<String>>,
        members: Vec<ApiMember>,
    ) -> Self {
        Self {
            names: names.into_iter().map(Into::into).collect(),
            members,
            values: Vec::new(),
        }
    }

    /// The object with a member that is a text, `host` or `plugin_folder`, a plugin reads and can't call.
    #[must_use]
    pub fn with_value(mut self, name: impl Into<String>, text: impl Into<String>) -> Self {
        let name = name.into();
        self.values.retain(|(existing, _)| *existing != name);
        self.values.push((name, text.into()));
        self
    }

    /// The program that makes the object, or what is wrong with the names.
    fn source(&self) -> Result<String, String> {
        let mut source = String::from("let __api = {\n");
        for member in &self.members {
            if !is_name(&member.name) {
                return Err(format!(
                    "'{}' can't be the name of a function of the terminal object",
                    member.name
                ));
            }
            let parameters: Vec<String> = (0..member.parameters).map(|i| format!("a{i}")).collect();
            let declared: Vec<String> = parameters.iter().map(|p| format!("{p} = null")).collect();
            source.push_str(&format!(
                "  {name}: func({declared}) {{ return {HOST_NAME}.{name}({passed}) }},\n",
                name = member.name,
                declared = declared.join(", "),
                passed = parameters.join(", "),
            ));
        }
        source.push_str("}\n");
        for (name, _) in &self.values {
            if !is_name(name) {
                return Err(format!(
                    "'{name}' can't be the name of a member of the terminal object"
                ));
            }
        }
        for name in &self.names {
            if !is_name(name) {
                return Err(format!("'{name}' can't be the name of the terminal object"));
            }
        }
        Ok(source)
    }
}

fn is_name(text: &str) -> bool {
    let mut chars = text.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// A plugin of a terminal application.
pub struct TerminalPlugin {
    folder: PathBuf,
    built_in: bool,
    enabled: bool,
    name: String,
    description: String,
    version: String,
    author: String,
    failed: Option<String>,
    runtime: Option<Runtime>,
    api: Option<Value>,
    loaded_from: Option<SystemTime>,
    guard: Guard,
}

impl TerminalPlugin {
    /// A plugin in a folder, not loaded. `built_in` is whether it came with the program rather than being put in the
    /// user's folder.
    #[must_use]
    pub fn new(folder: impl Into<PathBuf>, built_in: bool) -> Self {
        let folder = folder.into();
        let name = folder
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        Self {
            folder,
            built_in,
            enabled: false,
            name,
            description: String::new(),
            version: String::new(),
            author: String::new(),
            failed: None,
            runtime: None,
            api: None,
            loaded_from: None,
            guard: Guard::new(),
        }
    }

    /// The folder it is in.
    #[must_use]
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// The folder's name, which is also what the settings know it by.
    #[must_use]
    pub fn id(&self) -> String {
        self.folder
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    #[must_use]
    pub fn description(&self) -> &str {
        &self.description
    }

    #[must_use]
    pub fn version(&self) -> &str {
        &self.version
    }

    #[must_use]
    pub fn author(&self) -> &str {
        &self.author
    }

    #[must_use]
    pub fn built_in(&self) -> bool {
        self.built_in
    }

    #[must_use]
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    /// What went wrong with it, `None` while nothing has. One that went wrong is left alone until it is loaded again.
    #[must_use]
    pub fn failed(&self) -> Option<&str> {
        self.failed.as_deref()
    }

    /// Whether it has a runtime, that is, it was loaded and not unloaded.
    #[must_use]
    pub fn is_loaded(&self) -> bool {
        self.runtime.is_some()
    }

    /// The terminal object it was handed, for the host to give a command or a hook as its first argument.
    #[must_use]
    pub fn api(&self) -> Option<&Value> {
        self.api.as_ref()
    }

    fn file(&self) -> PathBuf {
        self.folder.join(FILE)
    }

    fn modified(&self) -> Option<SystemTime> {
        std::fs::metadata(self.file())
            .and_then(|m| m.modified())
            .ok()
    }

    /// Whether its file changed on disk since it was loaded.
    #[must_use]
    pub fn changed_on_disk(&self) -> bool {
        self.modified().is_some() && self.modified() != self.loaded_from
    }

    /// Lets go of its runtime, for a plugin switched off.
    pub fn unload(&mut self) {
        self.runtime = None;
        self.api = None;
        self.failed = None;
    }

    /// Reads its file and runs it with the terminal object declared under every name of `api`, then reads what it says
    /// it is. False with [`failed`](Self::failed) saying why if it didn't run. `printed` is what `print` writes.
    pub fn load(
        &mut self,
        api: &TerminalApi,
        host: &mut dyn PluginHost,
        printed: impl FnMut(&str) + 'static,
    ) -> bool {
        self.failed = None;
        self.loaded_from = self.modified();
        match std::fs::read_to_string(self.file()) {
            Ok(source) => self.load_source(&source, api, host, printed),
            Err(error) => {
                self.runtime = None;
                self.api = None;
                self.failed = Some(format!("{} can't be read, {error}", self.file().display()));
                false
            }
        }
    }

    /// [`load`](Self::load) with the text of its file given, for a host that keeps the plugins somewhere other than
    /// the disk. What it includes is still read from its folder.
    pub fn load_source(
        &mut self,
        source: &str,
        api: &TerminalApi,
        host: &mut dyn PluginHost,
        printed: impl FnMut(&str) + 'static,
    ) -> bool {
        self.failed = None;
        self.api = None;
        let made = match api.source() {
            Ok(made) => made,
            Err(message) => {
                self.runtime = None;
                self.failed = Some(message);
                return false;
            }
        };
        let file = self.file().to_string_lossy().replace('\\', "/");
        self.runtime = Some(
            Runtime::new()
                .with_output(printed)
                .with_cancel(self.guard.flag())
                .with_source_name(file),
        );
        let id = self.id();

        // The terminal object comes first, as the library's own constants do, out of the plugin's reach to change
        let object = self.guarded(host, &id, |runtime, host| {
            runtime.run(&made, host)?;
            let mut object = runtime.get("__api").unwrap_or(Value::Null);
            if let Value::Object(members) = &mut object {
                for (name, text) in &api.values {
                    members.retain(|(existing, _)| existing != name);
                    members.push((name.clone(), Value::String(text.clone())));
                }
            }
            runtime.reset();
            for name in &api.names {
                runtime.define_value(name, &object);
            }
            Ok(object)
        });
        let Some(object) = object else {
            return false;
        };

        let folder = self.folder.clone();
        if self
            .guarded(host, &id, |runtime, host| {
                runtime.run_with_resolver(source, host, |path| read_inside(&folder, path))
            })
            .is_none()
        {
            return false;
        }
        self.api = Some(object);

        if let Some(Value::Object(about)) = self.runtime.as_ref().and_then(|r| r.get("plugin")) {
            let text = |key: &str| {
                about
                    .iter()
                    .find(|(k, _)| k == key)
                    .and_then(|(_, v)| v.as_str().map(str::to_owned))
            };
            self.name = text("name").unwrap_or_else(|| self.id());
            self.description = text("description").unwrap_or_default();
            self.version = text("version").unwrap_or_default();
            self.author = text("author").unwrap_or_default();
        }
        true
    }

    /// Calls one of its functions if it has one by that name, with the terminal object before `arguments`. False if
    /// it went wrong, which leaves it done for.
    pub fn raise(&mut self, name: &str, arguments: &[Value], host: &mut dyn PluginHost) -> bool {
        if self.failed.is_some() {
            return true;
        }
        let Some(function @ Value::Function(_)) = self.runtime.as_ref().and_then(|r| r.get(name))
        else {
            return true;
        };
        let mut given = Vec::with_capacity(arguments.len() + 1);
        given.push(self.api.clone().unwrap_or(Value::Null));
        given.extend_from_slice(arguments);
        let id = self.id();
        self.guarded(host, &id, |runtime, host| {
            runtime.call(&function, &given, host)
        })
        .is_some()
    }

    /// Calls a function it handed over (a command), with what it handed back. `None` if it went wrong, which
    /// leaves it done for.
    pub fn invoke(
        &mut self,
        function: &Value,
        arguments: &[Value],
        host: &mut dyn PluginHost,
    ) -> Option<Value> {
        if self.failed.is_some() {
            return None;
        }
        let id = self.id();
        self.guarded(host, &id, |runtime, host| {
            runtime.call(function, arguments, host)
        })
    }

    /// Runs something of the plugin's, for a second at the most. Nothing it does gets past this, what went wrong is
    /// kept and the plugin is done for.
    fn guarded<T>(
        &mut self,
        host: &mut dyn PluginHost,
        id: &str,
        run: impl FnOnce(
            &mut Runtime,
            &mut dyn FnMut(&str, &[Value]) -> Result<Value, String>,
        ) -> Result<T, Error>,
    ) -> Option<T> {
        let runtime = self.runtime.as_mut()?;
        let mut answer = |name: &str, args: &[Value]| -> Result<Value, String> {
            let Some(member) = name
                .strip_prefix(HOST_NAME)
                .and_then(|rest| rest.strip_prefix('.'))
            else {
                return Err(format!("'{name}' is not defined"));
            };
            // Arguments left off at the end arrive as null, and are not handed on
            let mut count = args.len();
            while count > 0 && args[count - 1] == Value::Null {
                count -= 1;
            }
            host.call(id, member, &args[..count])
        };
        let (result, stopped) = self
            .guard
            .limited(Some(CALL_LIMIT), || run(runtime, &mut answer));
        match result {
            Ok(value) => Some(value),
            Err(error) => {
                self.failed = Some(if stopped {
                    "it went on for more than a second and was stopped".to_owned()
                } else {
                    error.to_string()
                });
                None
            }
        }
    }
}

/// A file a plugin includes, read when it is inside the plugin's folder.
fn read_inside(folder: &Path, path: &str) -> Result<String, String> {
    let wanted = Path::new(path);
    if !wanted.starts_with(folder) || wanted.components().any(|c| c.as_os_str() == "..") {
        return Err(format!("'{path}' is outside the plugin's folder"));
    }
    std::fs::read_to_string(wanted).map_err(|error| format!("'{path}' can't be read, {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Recorder {
        calls: Vec<(String, String, Vec<Value>)>,
        handed: Option<Value>,
    }

    impl PluginHost for Recorder {
        fn call(&mut self, plugin: &str, member: &str, args: &[Value]) -> Result<Value, String> {
            if member == "command" {
                self.handed = args.get(2).cloned();
            }
            if member == "fail" {
                return Err("no".to_owned());
            }
            self.calls
                .push((plugin.to_owned(), member.to_owned(), args.to_vec()));
            Ok(Value::Number(7.0))
        }
    }

    fn api() -> TerminalApi {
        TerminalApi::new(
            ["terminal", "dusk"],
            vec![
                ApiMember::new("log", 2),
                ApiMember::new("command", 4),
                ApiMember::new("fail", 0),
            ],
        )
    }

    const SOURCE: &str = r#"
let plugin = { name: "Demo", description: "tries things", version: "1", author: "me" }
terminal.command("hello", "Say hello", func(t) { t.log("from the command") })
func on_start(terminal) { terminal.log("started", 1) }
func on_exit(terminal, code) { dusk.log("exit", code) }
"#;

    fn loaded(host: &mut Recorder) -> TerminalPlugin {
        let mut plugin = TerminalPlugin::new("plugins/demo", false);
        assert!(
            plugin.load_source(SOURCE, &api(), host, |_| {}),
            "{:?}",
            plugin.failed()
        );
        plugin
    }

    #[test]
    fn what_the_plugin_says_it_is_is_read() {
        let mut host = Recorder::default();
        let plugin = loaded(&mut host);
        assert_eq!(plugin.name(), "Demo");
        assert_eq!(plugin.description(), "tries things");
        assert_eq!(plugin.id(), "demo");
        assert!(host.calls.iter().any(|c| c.1 == "command"));
    }

    #[test]
    fn a_hook_is_called_with_the_terminal_object() {
        let mut host = Recorder::default();
        let mut plugin = loaded(&mut host);
        host.calls.clear();
        assert!(plugin.raise("on_start", &[], &mut host));
        assert_eq!(
            host.calls,
            [(
                "demo".to_owned(),
                "log".to_owned(),
                vec![Value::String("started".into()), Value::Number(1.0)]
            )]
        );
        // Under the other name too, and a hook the plugin doesn't have is nothing
        assert!(plugin.raise("on_exit", &[Value::Number(2.0)], &mut host));
        assert!(plugin.raise("on_theme", &[], &mut host));
        assert_eq!(host.calls.len(), 2);
    }

    #[test]
    fn a_command_the_plugin_handed_over_can_be_run() {
        let mut host = Recorder::default();
        let mut plugin = loaded(&mut host);
        host.calls.clear();
        let function = host.handed.clone().expect("a function");
        let api = plugin.api().cloned().expect("the terminal object");
        assert!(plugin.invoke(&function, &[api], &mut host).is_some());
        assert_eq!(
            host.calls[0].2,
            vec![Value::String("from the command".into())]
        );
    }

    #[test]
    fn a_plugin_that_goes_wrong_is_done_for() {
        let mut host = Recorder::default();
        let mut plugin = TerminalPlugin::new("plugins/bad", false);
        let source = "func on_start(terminal) { terminal.fail() }";
        assert!(plugin.load_source(source, &api(), &mut host, |_| {}));
        assert!(!plugin.raise("on_start", &[], &mut host));
        assert!(plugin.failed().is_some());
        // Left alone from then on
        assert!(plugin.raise("on_start", &[], &mut host));
    }

    #[test]
    fn a_plugin_that_does_not_run_says_why() {
        let mut host = Recorder::default();
        let mut plugin = TerminalPlugin::new("plugins/broken", false);
        assert!(!plugin.load_source("let = ", &api(), &mut host, |_| {}));
        assert!(plugin.failed().is_some());
        assert!(!plugin.is_loaded() || plugin.api().is_none());
    }

    #[test]
    fn the_names_of_the_object_are_checked() {
        let bad = TerminalApi::new(["terminal"], vec![ApiMember::new("not a name", 0)]);
        let mut plugin = TerminalPlugin::new("plugins/x", false);
        assert!(!plugin.load_source("", &bad, &mut Recorder::default(), |_| {}));
        assert!(plugin.failed().unwrap().contains("not a name"));
    }
}
