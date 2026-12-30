//! Scripts that are saved while the game runs.
//!
//! To compile them takes many frames in a large project. So a thread does it, with a copy of all it needs to know, and
//! the game goes on meanwhile. What the thread made takes the place of the scripts that run between two ticks, which
//! is short.
//!
//! What is saved while the thread is busy waits for it, however many times that is, and is compiled at once then.
//! Scripts that are refused are not forgotten: the next that are saved go on top of them, as they do in the files of
//! the project. So a function that moves from one file to another arrives when both are saved. If they don't compile
//! together, the new ones are tried without them. A file with a mistake may be gone by now, or its change thrown away,
//! and then it stops no other.
use super::*;
use crate::assets2d::Assets2D;
use crate::gameplay::project::Documents;
use hidl_compiler::phases::timed;
use hidl_runtime::vm::reload::{Prepared, Replacing};
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};

/// All that is needed to compile the next scripts.
pub(super) struct Order {
    sources: Vec<ScriptSource>,
    /// What to compile if `sources` is refused.
    or_else: Option<Vec<ScriptSource>>,
    rules: Rules,
    replacing: Replacing,
    assets: Option<Assets2D>,
}

/// Scripts that can take the place of those that run.
pub(super) struct Made {
    pub prepared: Prepared,
    pub sources: Vec<ScriptSource>,
    pub noted: Noted,
    /// The scripts that were refused before are not in it.
    without_older: bool,
    /// The scenes there are now, by name and file. Some may be newer than the game.
    pub scenes: Vec<(String, String)>,
    pub prefabs: Vec<(String, String)>,
    /// The presets for the environment.
    pub environments: Vec<(String, String)>,
    pub materials: Vec<(String, String)>,
    pub garments: Vec<(String, String)>,
}

impl Order {
    pub fn make(mut self) -> Result<Made, GameplayError> {
        let documents = self.assets.as_ref().map(|assets| crate::gameplay::project::documents_in(assets.store()));
        let Documents { scenes, prefabs, environments, materials, garments } = documents.unwrap_or_default();
        add_named(&mut self.rules.scenes, scenes);
        let sources = std::mem::take(&mut self.sources);
        let (prepared, sources, without_older) = match self.prepare(&sources) {
            Ok(prepared) => (prepared, sources, false),
            Err(why) => {
                // What is wrong is told for all of them, as they are in the files of the project.
                let newer = self.or_else.take().and_then(|newer| Some((self.prepare(&newer).ok()?, newer)));
                let (prepared, newer) = newer.ok_or(why)?;
                (prepared, newer, true)
            }
        };
        let noted = timed("note", || Noted::of(&sources, prepared.program(), self.rules.is_3d));
        Ok(Made { prepared, sources, noted, without_older, scenes: self.rules.scenes, prefabs, environments, materials, garments })
    }

    fn prepare(&self, sources: &[ScriptSource]) -> Result<Prepared, GameplayError> {
        let texts = timed("texts", || transform_sources(sources, &self.rules))?;
        let modules: Vec<Module<'_>> = texts.iter().map(|(path, source)| Module { path, source }).collect();
        let resolution = timed("resolve", || hidl_compiler::resolve_with_effects(&modules, &host_names(self.rules.is_3d, self.rules.may_connect)));
        if !resolution.errors.is_empty() {
            return Err(GameplayError::Compile(CompileError::Type(resolution.errors.clone()).lines(&resolution)));
        }
        timed("compile", || self.replacing.changes(&resolution)).map_err(|e| match e {
            Refused::Compile(e) => GameplayError::Compile(e.lines(&resolution)),
            e => GameplayError::Reload(hidl_debug::describe_reload_error(&e)),
        })
    }

    /// Makes it on threads of its own. The others may belong to the game, whose frame must not wait for a piece of
    /// this. They take half of the cores, so that the game keeps some.
    #[cfg(not(target_arch = "wasm32"))]
    fn make_beside(self) -> Receiver<Result<Made, GameplayError>> {
        /// Scripts may be nested deeply.
        const STACK: usize = 16 << 20;
        let (send, made) = sync_channel(1);
        let work = move || {
            let cores = std::thread::available_parallelism().map_or(1, |cores| cores.get().div_ceil(2));
            let threads = rayon::ThreadPoolBuilder::new().num_threads(cores).stack_size(STACK);
            let done = match threads.thread_name(|at| format!("Scripts {at}")).build() {
                Ok(threads) => threads.install(|| timed("scripts", || self.make())),
                Err(why) => Err(GameplayError::Reload(format!("no thread to compile on: {why}"))),
            };
            // Nobody listens any more when the game has ended.
            let _ = send.send(done);
        };
        // Without a thread the sender is gone, which `finish_reloads` sees.
        drop(std::thread::Builder::new().name("Scripts".into()).spawn(work));
        made
    }

    #[cfg(target_arch = "wasm32")]
    fn make_beside(self) -> Receiver<Result<Made, GameplayError>> {
        let (send, made) = sync_channel(1);
        let _ = send.send(self.make());
        made
    }
}

/// How it went with scripts that were saved, see [`GameplayHost::save_scripts`].
#[derive(Debug)]
pub struct Reloaded {
    pub save: u64,
    /// Whether no later save was compiled together with it. So of saves that went the same way one answer is the last.
    pub is_last: bool,
    /// The scripts that were compiled with it, those saved last first.
    pub paths: Vec<String>,
    /// Whether the game runs them now. It does so too when an `on reload(old)` failed, which `result` says then.
    pub is_taken: bool,
    pub result: Result<ReloadReport, GameplayError>,
}

/// Scripts that are compiled together, and the saves that brought them.
#[derive(Default)]
struct Batch {
    edits: Vec<ScriptSource>,
    /// Scripts that were refused before, and that none of `edits` replaces.
    older: Vec<ScriptSource>,
    saves: Vec<u64>,
}

enum Progress {
    Compiles(Receiver<Result<Made, GameplayError>>),
    /// The game can't take it yet.
    Ready(Box<Made>),
}

#[derive(Default)]
pub(super) struct Reloads {
    runs: Option<(Batch, Progress)>,
    waits: Batch,
    /// What was refused last.
    refused: Vec<ScriptSource>,
    done: Vec<Reloaded>,
    last: u64,
    /// The programs that ran before. The history may still have them.
    pub replaced: Vec<Arc<Program>>,
    /// What the scripts that were saved last were compiled to, and whether the game runs others, because it went back to
    /// when they weren't there yet.
    newest: Option<Arc<Program>>,
    is_behind: bool,
}

impl Reloads {
    pub fn of(program: Arc<Program>) -> Self {
        Self { newest: Some(program), ..Self::default() }
    }

    /// Gives back the programs that nobody has any more. In a large game that takes a while, so the game doesn't do it.
    fn give_back(&mut self) {
        let gone: Vec<_> = self.replaced.extract_if(.., |program| Arc::strong_count(program) == 1).collect();
        if !gone.is_empty() {
            #[cfg(not(target_arch = "wasm32"))]
            drop(std::thread::Builder::new().name("Old scripts".into()).spawn(move || drop(gone)));
        }
    }
}

/// Whether both were made of the same texts. One of them may have debug symbols.
fn are_same(a: &Program, b: &Program) -> bool {
    let (a, b) = (&a.mir().files, &b.mir().files);
    a.len() == b.len() && a.values().zip(b.values()).all(|(a, b)| a.path == b.path && a.text == b.text)
}

/// Puts `edits` in the place of the files with the same paths.
fn join(sources: &mut Vec<ScriptSource>, edits: &[ScriptSource]) {
    for edit in edits {
        match sources.iter_mut().find(|source| source.path == edit.path) {
            Some(source) => source.text.clone_from(&edit.text),
            None => sources.push(edit.clone()),
        }
    }
}

impl GameplayHost {
    /// Compiles scripts that were saved while the game goes on, and then lets them take the place of those that run,
    /// as [`reload_scripts`](Self::reload_scripts) does. [`take_reloaded`](Self::take_reloaded) says how that went,
    /// with the number that this gives.
    ///
    /// The game takes them before a tick. One that is paused has none, so who shows it calls
    /// [`finish_reloads`](Self::finish_reloads) as long as [`is_reloading`](Self::is_reloading).
    pub fn save_scripts(&mut self, edits: &[ScriptSource]) -> Result<u64, GameplayError> {
        self.reloadable()?;
        self.reloads.last += 1;
        join(&mut self.reloads.waits.edits, edits);
        self.reloads.waits.saves.push(self.reloads.last);
        if self.reloads.runs.is_none() {
            self.compile_waiting();
        }
        Ok(self.reloads.last)
    }

    /// Whether [`finish_reloads`](Self::finish_reloads) will soon have something to do. Scripts that wait for one that
    /// a debugger has stopped arrive with the next tick.
    pub fn is_reloading(&self) -> bool {
        self.reloads.runs.as_ref().is_some_and(|(_, progress)| match progress {
            Progress::Compiles(_) => true,
            Progress::Ready(_) => self.may_swap(),
        })
    }

    /// How it went with the scripts that were saved, since this was asked last.
    pub fn take_reloaded(&mut self) -> Vec<Reloaded> {
        std::mem::take(&mut self.reloads.done)
    }

    /// Between two ticks: lets scripts that have been compiled take the place of those that run. Never waits.
    pub fn finish_reloads(&mut self, world: &mut World) {
        self.reloads.give_back();
        let Some((mut batch, progress)) = self.reloads.runs.take() else { return };
        let made = match progress {
            Progress::Ready(made) => Ok(*made),
            Progress::Compiles(made) => match made.try_recv() {
                Ok(made) => made,
                Err(TryRecvError::Empty) => {
                    self.reloads.runs = Some((batch, Progress::Compiles(made)));
                    return;
                }
                Err(TryRecvError::Disconnected) => {
                    Err(GameplayError::Reload("the compiler exited without a result".into()))
                }
            },
        };
        let result = match made {
            Ok(made) if !self.may_swap() => {
                self.reloads.runs = Some((batch, Progress::Ready(Box::new(made))));
                return;
            }
            // Other scripts run by now, because a debugger came or the game went back. At a fault it goes back first.
            Ok(made) if self.fault.is_none() && !made.prepared.follows(&self.vm) => return self.compile(batch),
            Ok(made) => {
                if made.without_older {
                    self.reloads.refused = std::mem::take(&mut batch.older);
                }
                batch.edits.append(&mut batch.older);
                timed("exchange", || self.reload_with(world, &batch.edits, Some(made)))
            }
            Err(why) => {
                batch.edits.append(&mut batch.older);
                Err(why)
            }
        };
        let paths: Vec<_> = batch.edits.iter().map(|edit| edit.path.clone()).collect();
        let runs = |edit: &ScriptSource| self.sources.iter().any(|source| source.path == edit.path && source.text == edit.text);
        let is_taken = result.is_ok() || batch.edits.iter().all(runs);
        if !is_taken {
            self.reloads.refused.append(&mut batch.edits);
        }
        let last = batch.saves.last().copied();
        let said = |save| Reloaded { save, is_last: Some(save) == last, paths: paths.clone(), is_taken, result: result.clone() };
        let said = batch.saves.into_iter().map(said);
        self.reloads.done.extend(said);
        self.compile_waiting();
    }

    /// The scripts that run now are those that were saved last.
    pub(super) fn runs_newest(&mut self) {
        self.reloads.newest = Some(self.vm.shared_program().clone());
        self.reloads.is_behind = false;
        // A line that failed may be right now, and is told again if it isn't.
        self.said.clear();
    }

    /// After going back: finds out whether these are the scripts that were saved last.
    pub(super) fn look_at_program(&mut self) {
        let now = self.vm.shared_program();
        self.reloads.is_behind =
            self.reloads.newest.as_ref().is_some_and(|newest| !Arc::ptr_eq(newest, now) && !are_same(newest, now));
    }

    /// Lets the scripts that were saved last take the place of older ones that came back with an older tick. Whoever goes on
    /// from there wants what is in the files, not what was in them then.
    pub(in crate::gameplay) fn run_newest(&mut self, world: &mut World) -> Result<(), GameplayError> {
        match std::mem::take(&mut self.reloads.is_behind) {
            true => self.reload_scripts(world, &[]).map(drop),
            false => Ok(()),
        }
    }

    /// Which scripts count as those that were saved last, for [`count_as_newest`](Self::count_as_newest).
    pub(in crate::gameplay) fn newest(&self) -> (Option<Arc<Program>>, bool) {
        (self.reloads.newest.clone(), self.reloads.is_behind)
    }

    pub(in crate::gameplay) fn count_as_newest(&mut self, newest: (Option<Arc<Program>>, bool)) {
        (self.reloads.newest, self.reloads.is_behind) = newest;
    }

    /// Scripts that come another way are newer than those that were saved.
    pub(crate) fn forget_saved(&mut self, newer: &[ScriptSource]) {
        let is_old = |edit: &ScriptSource| newer.iter().any(|newer| newer.path == edit.path);
        let Reloads { runs, waits, refused, .. } = &mut self.reloads;
        let runs = runs.iter_mut().flat_map(|(batch, _)| [&mut batch.edits, &mut batch.older]);
        for edits in runs.chain([&mut waits.edits, refused]) {
            edits.retain(|edit| !is_old(edit));
        }
    }

    /// All that compiling `edits` on top of the scripts of now needs to know.
    pub(super) fn order(&self, edits: &[ScriptSource]) -> Order {
        let mut sources = self.sources.clone();
        join(&mut sources, edits);
        Order {
            sources,
            or_else: None,
            rules: self.rules.clone(),
            replacing: self.vm.replacing(),
            assets: self.assets.as_ref().map(|assets| assets.assets().clone()),
        }
    }

    fn compile_waiting(&mut self) {
        let mut batch = std::mem::take(&mut self.reloads.waits);
        if !batch.saves.is_empty() {
            batch.older = std::mem::take(&mut self.reloads.refused);
            batch.older.retain(|old| batch.edits.iter().all(|edit| edit.path != old.path));
            self.compile(batch);
        }
    }

    fn compile(&mut self, batch: Batch) {
        let mut order = timed("order", || self.order(&batch.edits));
        if !batch.older.is_empty() {
            let newer = order.sources.clone();
            join(&mut order.sources, &batch.older);
            order.or_else = Some(newer);
        }
        self.reloads.runs = Some((batch, Progress::Compiles(order.make_beside())));
    }
}
