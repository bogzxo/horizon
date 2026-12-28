//! NativeAOT images of a game's scripts: an `HZNI0001` file that carries the compiled program
//! and machine code for the functions Cranelift could take, so a game starts without compiling
//! its sources.
//!
//! The image has to hold the very program the host runs, which is not what `hidl build
//! --emit-hni` makes of a project folder: the host adds a prelude, imports and component
//! factories to the sources, and native code only runs in a Release program. [`build_native_image`] compiles
//! what the host compiles. What a [`Program`] read back from an image no longer knows, the
//! `behaviour` and `component` declarations and where the prelude's globals are, travels as a
//! comment behind the prelude, so an image is one file and its digest covers all of it.
//!
//! An image is machine code and is trusted like the executable it ships with.

use std::{collections::BTreeMap, sync::Arc};

use hidl_compiler::{
    Profile, Program, Site,
    gameplay::{AuthoredField, Behaviour, Lifecycle},
    mir::{self, FnId, Global},
};
use serde::{Deserialize, Serialize};

use super::host::{
    BehaviourDef, Catalog, ComponentDef, GameplayError, PRELUDE_PATH, Rules, ScriptSource, catalog_of,
    compile_texts, prelude, prelude_globals, transform_sources,
};
use super::project::{META, ProjectFiles, ScriptProject, safe_name};

/// Starts the comment with the declarations. The number is the version of what follows.
const DECLARATIONS: &str = "// horizon-gameplay 1 ";

/// Where a pack or a project folder keeps the image for this computer's processor.
pub fn native_entry() -> String {
    format!("{META}native/{}.hni", std::env::consts::ARCH)
}

/// The image `files` has for this computer's processor. `None` when there is none, or when the
/// cook's manifest says that the scripts are bytecode or that the image is for another processor.
pub fn native_image(files: &dyn ProjectFiles) -> Option<Vec<u8>> {
    let script = files
        .read(&format!("{META}manifest.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|mut manifest| manifest.get_mut("script").map(serde_json::Value::take));
    let entry = match script {
        None => native_entry(),
        Some(script) => {
            let text = |key: &str| script.get(key).and_then(serde_json::Value::as_str);
            if text("generator") != Some("aot-image")
                || text("arch").is_some_and(|arch| arch != std::env::consts::ARCH)
            {
                return None;
            }
            text("hni_entry").map_or_else(native_entry, str::to_owned)
        }
    };
    (entry.starts_with(META) && safe_name(&entry))
        .then(|| files.read(&entry).ok())
        .flatten()
}

/// What runs a host's scripts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScriptTier {
    /// From the sources. The bytecode VM starts, and on a desktop machine code for them is made while
    /// they run.
    Vm,
    /// A precompiled image: `native` of its `functions` are machine code, the VM runs the rest.
    Native { native: usize, functions: usize },
    /// The bytecode VM, from the sources, because the image could not be used.
    Declined(String),
}

impl std::fmt::Display for ScriptTier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Vm => write!(f, "bytecode VM"),
            Self::Native { native, functions } => {
                write!(f, "NativeAOT image, {native} of {functions} functions native")
            }
            Self::Declined(why) => write!(f, "bytecode VM, NativeAOT image not used: {why}"),
        }
    }
}

/// One function of a [`NativeBuild`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeFunction {
    pub path: String,
    pub name: String,
    /// Why the VM runs it, `None` when it is machine code.
    pub fallback: Option<String>,
}

/// What [`build_native_image`] made.
#[derive(Clone, Debug)]
pub struct NativeBuild {
    pub image: Vec<u8>,
    /// Every function of the program, by its number in it.
    pub functions: Vec<NativeFunction>,
}

impl NativeBuild {
    pub fn native_count(&self) -> usize {
        self.functions.iter().filter(|f| f.fallback.is_none()).count()
    }
}

#[derive(Serialize, Deserialize)]
struct Declarations {
    behaviours: Vec<DeclaredBehaviour>,
    components: Vec<DeclaredComponent>,
    globals: BTreeMap<String, u32>,
}

#[derive(Serialize, Deserialize)]
struct DeclaredBehaviour {
    name: String,
    constructor: u32,
    hooks: [Option<u32>; Lifecycle::COUNT],
    parameters: Vec<DeclaredField>,
    target: Option<String>,
    expects: Vec<DeclaredField>,
}

#[derive(Serialize, Deserialize)]
struct DeclaredComponent {
    name: String,
    factory: u32,
    fields: Vec<(String, Option<String>)>,
}

#[derive(Serialize, Deserialize)]
struct DeclaredField {
    name: String,
    ty: Option<String>,
    default: Option<String>,
}

impl DeclaredField {
    fn of(field: &AuthoredField) -> Self {
        Self {
            name: field.name.clone(),
            ty: field.ty.clone(),
            default: field.default.clone(),
        }
    }

    fn restore(self) -> AuthoredField {
        AuthoredField {
            name: self.name,
            ty: self.ty,
            default: self.default,
            annotations: Vec::new(),
        }
    }
}

impl Declarations {
    fn of(program: &Program) -> Self {
        let catalog = catalog_of(program);
        Self {
            behaviours: catalog
                .behaviours
                .iter()
                .map(|b| DeclaredBehaviour {
                    name: b.name.clone(),
                    constructor: b.def.constructor.0,
                    hooks: b.def.hooks.map(|hook| hook.map(|id| id.0)),
                    parameters: b.def.parameters.iter().map(DeclaredField::of).collect(),
                    target: b.def.target.clone(),
                    expects: b.def.expects.iter().map(DeclaredField::of).collect(),
                })
                .collect(),
            components: catalog
                .components
                .into_iter()
                .map(|c| DeclaredComponent {
                    name: c.name,
                    factory: c.factory.0,
                    fields: c.fields,
                })
                .collect(),
            globals: prelude_globals(program).into_iter().map(|(name, id)| (name, id.0)).collect(),
        }
    }

    fn restore(self, program: &Program) -> Result<(Catalog, BTreeMap<String, Global>), String> {
        let mir = program.mir();
        let function = |id: u32| {
            ((id as usize) < mir.functions.len())
                .then_some(FnId(id))
                .ok_or_else(|| format!("the declarations refer to function {id}, which is missing"))
        };
        let mut catalog = Catalog {
            behaviours: Vec::with_capacity(self.behaviours.len()),
            components: Vec::with_capacity(self.components.len()),
        };
        for b in self.behaviours {
            let mut hooks = [None; Lifecycle::COUNT];
            for (hook, id) in hooks.iter_mut().zip(b.hooks) {
                *hook = id.map(function).transpose()?;
            }
            catalog.behaviours.push(BehaviourDef {
                name: b.name.clone(),
                def: Behaviour {
                    name: b.name,
                    site: Site { file: 0, span: Default::default() },
                    parameters: b.parameters.into_iter().map(DeclaredField::restore).collect(),
                    target: b.target,
                    expects: b.expects.into_iter().map(DeclaredField::restore).collect(),
                    constructor: function(b.constructor)?,
                    hooks,
                    // Tests run from the scripts and never from an image.
                    test: None,
                },
            });
        }
        for c in self.components {
            catalog.components.push(ComponentDef {
                name: c.name,
                factory: function(c.factory)?,
                fields: c.fields,
            });
        }
        let mut globals = BTreeMap::new();
        for (name, id) in self.globals {
            if id as usize >= mir.globals.len() {
                return Err(format!("the declarations refer to global {id}, which is missing"));
            }
            globals.insert(name, Global(id));
        }
        Ok((catalog, globals))
    }
}

/// Compiles `sources` to an image for this computer's processor, for
/// [`GameplayHost::with_native_image`](super::GameplayHost::with_native_image). It belongs in a
/// pack or project folder at [`native_entry`].
pub fn build_native_image(sources: &[ScriptSource]) -> Result<NativeBuild, GameplayError> {
    platform::build(&image_program(sources, &Rules::default())?)
}

/// [`build_native_image`] of the scripts of `project`, for
/// [`GameplayHost::for_project_with_image`](super::GameplayHost::for_project_with_image).
pub fn build_native_image_for(project: &ScriptProject) -> Result<NativeBuild, GameplayError> {
    platform::build(&image_program(&project.scripts, &Rules::of(project)?)?)
}

/// An image of `project` in the place of `bytes`, which could not be used, and its own bytes.
pub(super) fn rebuild(bytes: &[u8], project: &ScriptProject) -> Result<(NativeImage, Vec<u8>), String> {
    let program = Rules::of(project).and_then(|rules| image_program(&project.scripts, &rules)).map_err(|e| e.to_string())?;
    let bytes = platform::rebuild(bytes, &program)?;
    Ok((NativeImage::load(&bytes, project)?, bytes))
}

fn image_program(sources: &[ScriptSource], rules: &Rules) -> Result<Program, GameplayError> {
    let program = compile_for_image(transform_sources(sources, rules)?, rules)?;
    if !reads_back(&program) {
        return Err(GameplayError::Native(
            "can't rebuild the program from its MIR".into(),
        ));
    }
    Ok(program)
}

/// Whether the text of a program's MIR, which is how an image carries it, is that program.
fn reads_back(program: &Program) -> bool {
    let read = mir::print(program.mir()).ok().and_then(|text| mir::parse(&text).ok());
    read.is_some_and(|read| read == *program.mir())
}

fn compile_for_image(mut texts: Vec<(String, String)>, rules: &Rules) -> Result<Program, GameplayError> {
    // Only the Dev profile keeps the names of globals. Functions and globals are numbered before
    // the profile matters, and a comment at the end of a file moves nothing.
    let named = compile_texts(&texts, Profile::Dev, rules)?;
    let declarations = serde_json::to_string(&Declarations::of(&named))
        .map_err(|e| GameplayError::Native(e.to_string()))?;
    texts[0].1.push_str(DECLARATIONS);
    texts[0].1.push_str(&declarations);
    texts[0].1.push('\n');
    let program = compile_texts(&texts, Profile::Release, rules)?;
    if program.gameplay() != named.gameplay() {
        return Err(GameplayError::Native("the Dev and Release programs differ".into()));
    }
    Ok(program)
}

/// An image that was read, checked against the sources and mapped.
pub(super) struct NativeImage {
    pub program: Arc<Program>,
    pub catalog: Catalog,
    pub globals: BTreeMap<String, Global>,
    pub code: platform::Code,
}

impl NativeImage {
    /// Reads an image of the scripts of `project`, or says why it cannot be used.
    pub fn load(bytes: &[u8], project: &ScriptProject) -> Result<Self, String> {
        let (program, code) = platform::load(bytes)?;
        let files = &program.mir().files;
        let own = files
            .values()
            .find(|file| file.path == PRELUDE_PATH)
            .ok_or("the gameplay prelude is missing (create the image with horizon-player --emit-hni)")?;
        if !own.text.starts_with(prelude(project.is_3d)) {
            return Err("built by a different version of the engine".into());
        }
        // The sources are what the game is and what the VM would run. An image of others is stale.
        let texts = Rules::of(project).and_then(|rules| transform_sources(&project.scripts, &rules)).map_err(|e| e.to_string())?;
        let declarations = own.text.strip_prefix(&texts[0].1).and_then(|rest| rest.strip_prefix(DECLARATIONS));
        let declarations = declarations.ok_or("built from different scenes")?;
        let same = files.len() == texts.len()
            && texts[1..]
                .iter()
                .all(|(path, text)| files.values().any(|file| file.path == *path && file.text == *text));
        if !same {
            return Err("built from different sources".into());
        }
        let declarations: Declarations = serde_json::from_str(declarations.trim_end())
            .map_err(|e| format!("its declarations are damaged: {e}"))?;
        let (catalog, globals) = declarations.restore(&program)?;
        Ok(Self { program, catalog, globals, code })
    }
}

/// Has the processor bring the memory at an address, without waiting for it.
#[inline(always)]
pub(super) fn fetch<T>(at: *const T) {
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    hidl_native::rt::fetch(at);
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    let _ = at;
}

/// Makes machine code for the scripts of `vm` on a thread of its own, also after every reload. They run
/// on the VM until it is there, and nobody can tell from what they do.
pub(super) fn compile_meanwhile(vm: &mut hidl_runtime::Vm) {
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    {
        vm.compile_with(Arc::new(hidl_native::Compiler));
        // Starts it now, so that most is there when the scene is loaded.
        vm.await_native(std::time::Duration::ZERO);
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    let _ = vm;
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
mod platform {
    use super::*;
    use hidl_aot::{LoadedAotImage, compile_aot_image};
    use hidl_runtime::Vm;

    pub struct Code(LoadedAotImage);

    impl Code {
        /// Lets `vm` run the machine code. Returns how many functions have any.
        pub fn install(&self, vm: &mut Vm) -> usize {
            if self.0.install(vm) { self.0.native_function_count() } else { 0 }
        }
    }

    pub fn build(program: &Program) -> Result<NativeBuild, GameplayError> {
        let report = compile_aot_image(program).map_err(GameplayError::Native)?;
        let functions = report
            .functions
            .into_iter()
            .zip(program.bytecode())
            .map(|(function, entry)| NativeFunction {
                path: entry.path.clone(),
                name: entry.name.clone(),
                fallback: (!function.native)
                    .then(|| function.fallback_reason.unwrap_or_else(|| "not compiled".into())),
            })
            .collect();
        Ok(NativeBuild { image: report.image_bytes, functions })
    }

    /// The bytes of an image of `program`: `bytes` if they are one, and new ones otherwise.
    pub fn rebuild(bytes: &[u8], program: &Program) -> Result<Vec<u8>, String> {
        let (_, report) = LoadedAotImage::open_or_rebuild(bytes, program)?;
        Ok(report.map_or_else(|| bytes.to_vec(), |report| report.image_bytes))
    }

    pub fn load(bytes: &[u8]) -> Result<(Arc<Program>, Code), String> {
        let image = LoadedAotImage::from_bytes(bytes)?;
        if let Some(why) = image.fallback() {
            return Err(why.to_owned());
        }
        Ok((image.program().clone(), Code(image)))
    }
}

/// A phone does not let a program load machine code.
#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
mod platform {
    use super::*;
    use hidl_runtime::Vm;

    pub enum Code {}

    impl Code {
        pub fn install(&self, _: &mut Vm) -> usize {
            match *self {}
        }
    }

    fn unsupported() -> String {
        format!("NativeAOT images aren't supported on {}", std::env::consts::OS)
    }

    pub fn build(_: &Program) -> Result<NativeBuild, GameplayError> {
        Err(GameplayError::Native(unsupported()))
    }

    pub fn rebuild(_: &[u8], _: &Program) -> Result<Vec<u8>, String> {
        Err(unsupported())
    }

    pub fn load(_: &[u8]) -> Result<(Arc<Program>, Code), String> {
        Err(unsupported())
    }
}
