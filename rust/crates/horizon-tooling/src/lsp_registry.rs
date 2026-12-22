//! The language servers a host knows of, by the files they lint: the data of
//! `Horizon.Tooling`'s `LanguageServers` registry (a name, a command line, a language id, the
//! extensions, settings) without anything that starts a process or reads the disk. A host registers
//! what it has a configuration for, asks which registration a file wants
//! ([`ServerRegistry::registration_for`]) and decides itself whether, when and where to start it.
//! Nothing here launches anything. Project configuration (which folders, which solution, which
//! interpreter) stays with the host: it fills `{solution}` and `{root}` with
//! [`ServerRegistration::arguments_in`] and [`ServerRegistration::settings_in`].

use serde_json::Value;

/// A server a host can run, as a configuration names it.
#[derive(Debug, Clone, PartialEq)]
pub struct ServerRegistration {
    /// What it is called, a status bar says it.
    pub name: String,
    /// The program, on the PATH or a full path. Not looked up here.
    pub command: String,
    /// What the program is started with. `{solution}` in one is the solution of the folder it is
    /// started in (see [`ServerRegistration::arguments_in`]).
    pub arguments: Vec<String>,
    /// The language id of the protocol, `csharp`, `python`.
    pub language_id: String,
    /// The files it lints, `.cs` and the like, compared ignoring case.
    pub extensions: Vec<String>,
    /// What it is told to be, `{root}` in a text is the folder it is started in.
    pub settings: Option<Value>,
    /// What it is told as it is initialized, before any settings.
    pub initialization_options: Option<Value>,
    /// The language id of a file by its extension where it is not [`ServerRegistration::language_id`].
    pub language_ids: Vec<(String, String)>,
    /// Whether the editor asks what is wrong rather than being told.
    pub pull_diagnostics: bool,
}

impl ServerRegistration {
    pub fn new(
        name: impl Into<String>,
        command: impl Into<String>,
        language_id: impl Into<String>,
        extensions: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            name: name.into(),
            command: command.into(),
            arguments: Vec::new(),
            language_id: language_id.into(),
            extensions: extensions.into_iter().map(Into::into).collect(),
            settings: None,
            initialization_options: None,
            language_ids: Vec::new(),
            pull_diagnostics: false,
        }
    }

    pub fn with_arguments(
        mut self,
        arguments: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        self.arguments = arguments.into_iter().map(Into::into).collect();
        self
    }

    pub fn with_settings(mut self, settings: Value) -> Self {
        self.settings = Some(settings);
        self
    }

    pub fn with_initialization_options(mut self, options: Value) -> Self {
        self.initialization_options = Some(options);
        self
    }

    pub fn with_language_ids(
        mut self,
        ids: impl IntoIterator<Item = (impl Into<String>, impl Into<String>)>,
    ) -> Self {
        self.language_ids = ids
            .into_iter()
            .map(|(extension, id)| (extension.into(), id.into()))
            .collect();
        self
    }

    pub fn with_pull_diagnostics(mut self, pull: bool) -> Self {
        self.pull_diagnostics = pull;
        self
    }

    /// Whether the file's extension is one of the registration's.
    pub fn handles(&self, path: &str) -> bool {
        extension_listed(&self.extensions, path)
    }

    /// The language id a file is opened with: the one of its extension where the registration
    /// gives one, otherwise the registration's.
    pub fn language_id_for(&self, path: &str) -> &str {
        extension_of(path)
            .and_then(|extension| {
                self.language_ids
                    .iter()
                    .find(|(known, _)| known.eq_ignore_ascii_case(extension))
            })
            .map_or(self.language_id.as_str(), |(_, id)| id.as_str())
    }

    /// The arguments for a server started in a folder, `{solution}` the solution the host found
    /// there. An argument for a solution there is none of is left out with the flag before it, as
    /// the C# does.
    pub fn arguments_in(&self, solution: Option<&str>) -> Vec<String> {
        let mut filled: Vec<String> = Vec::with_capacity(self.arguments.len());
        for argument in &self.arguments {
            if !argument.contains("{solution}") {
                filled.push(argument.clone());
            } else if let Some(solution) = solution {
                filled.push(argument.replace("{solution}", solution));
            } else if filled.last().is_some_and(|last| last.starts_with('-')) {
                filled.pop();
            }
        }
        filled
    }

    /// The settings for a server started in a folder, every `{root}` in them that folder.
    pub fn settings_in(&self, root: &str) -> Option<Value> {
        self.settings
            .as_ref()
            .map(|settings| fill_root(settings, root))
    }

    /// The initialization options for a server started in a folder.
    pub fn initialization_options_in(&self, root: &str) -> Option<Value> {
        self.initialization_options
            .as_ref()
            .map(|options| fill_root(options, root))
    }
}

/// Whether a file's extension is one of these (with their dots), ignoring case.
pub fn extension_listed(extensions: &[String], path: &str) -> bool {
    extension_of(path).is_some_and(|extension| {
        extensions
            .iter()
            .any(|known| known.eq_ignore_ascii_case(extension))
    })
}

/// The extension of a file name with its dot, `None` for none.
pub fn extension_of(path: &str) -> Option<&str> {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let dot = name.rfind('.')?;
    (dot + 1 < name.len()).then(|| &name[dot..])
}

fn fill_root(value: &Value, root: &str) -> Value {
    let root = root.trim_end_matches(['/', '\\']);
    match value {
        Value::String(text) if text.contains("{root}") => {
            Value::String(text.replace("{root}", root))
        }
        Value::Array(list) => Value::Array(list.iter().map(|item| fill_root(item, root)).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, item)| (key.clone(), fill_root(item, root)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// What a running server is known by: its registration's name, the folder, the solution, the
/// extra arguments and the settings it was started with. Two files that want the same key share
/// a server, and one that differs in any of them gets its own.
pub fn server_key(
    name: &str,
    root: &str,
    solution: Option<&str>,
    additional_arguments: &[String],
    settings_override: Option<&Value>,
) -> String {
    format!(
        "{name}\n{}\n{}\n{}\n{}",
        root.trim_end_matches(['/', '\\']),
        solution.unwrap_or(""),
        additional_arguments.join("\0"),
        settings_override.map(Value::to_string).unwrap_or_default()
    )
}

/// The registrations of a host, in the order they were made.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ServerRegistry {
    registrations: Vec<ServerRegistration>,
}

impl ServerRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Says that files with these extensions are linted by this server. A name registered before is
    /// replaced, and handed back for the host to stop what it started from it.
    pub fn register(&mut self, registration: ServerRegistration) -> Option<ServerRegistration> {
        let replaced = self
            .registrations
            .iter()
            .position(|known| known.name == registration.name)
            .map(|at| self.registrations.remove(at));
        self.registrations.push(registration);
        replaced
    }

    /// Takes a registration back, handed to the host to stop what it started from it.
    pub fn unregister(&mut self, name: &str) -> Option<ServerRegistration> {
        let at = self
            .registrations
            .iter()
            .position(|known| known.name == name)?;
        Some(self.registrations.remove(at))
    }

    /// What a registration's servers are told from now on, without stopping the ones running.
    /// False for a name nobody registered.
    pub fn update_settings(&mut self, name: &str, settings: Option<Value>) -> bool {
        match self
            .registrations
            .iter_mut()
            .find(|known| known.name == name)
        {
            Some(known) => {
                known.settings = settings;
                true
            }
            None => false,
        }
    }

    pub fn get(&self, name: &str) -> Option<&ServerRegistration> {
        self.registrations.iter().find(|known| known.name == name)
    }

    pub fn registered(&self) -> &[ServerRegistration] {
        &self.registrations
    }

    /// The first registration that lints a file, by its extension, `None` for none.
    pub fn registration_for(&self, path: &str) -> Option<&ServerRegistration> {
        self.registrations.iter().find(|known| known.handles(path))
    }
}
