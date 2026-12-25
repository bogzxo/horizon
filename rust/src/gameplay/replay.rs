//! Questions asked of the recorded history: where an entity went, where it would have gone with another
//! script or another number, and which script line moves it.
//!
//! A counterfactual run rewinds to a recorded tick, makes the change, and feeds the run the inputs it had.
//! [`GameplayHost::preview_replay`] then puts everything back; [`GameplayHost::replay_from_tick`] keeps the
//! new run as the history.

use glam::Vec2;
use hidl_compiler::gameplay::Lifecycle;
use hidl_runtime::vm::LineCount;
use horizon_hidl::Value as Doc;
use horizon_scene::{EntityId, Transform3D, World};

use crate::scene2d::EditedByHand;

use super::{
    host::{GameplayError, GameplayHost, ScriptFault, ScriptSource, TickInput, Voices},
    ring::RingEntry,
};

/// The most poses a trail holds; a longer history gives the newest.
pub const TRAIL_LIMIT: usize = 256;

/// Where an entity was at the end of one tick, in world space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrailPose {
    pub tick: u64,
    pub position: Vec2,
    pub rotation: f32,
    /// Of an entity in 3D, which has no `at` and `rotation` in 2D.
    pub space: Option<Transform3D>,
}

/// A number or value to put in one field of a behaviour or component before a replay.
#[derive(Clone, Debug, PartialEq)]
pub struct FieldOverride {
    /// The instance name on the entity, such as `controller` or `health`.
    pub instance: String,
    pub field: String,
    pub value: Doc,
}

/// What differs in a counterfactual run.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReplayChange {
    /// Edited script files, swapped in as a hot reload does.
    pub scripts: Vec<ScriptSource>,
    pub fields: Vec<FieldOverride>,
}

/// The two paths of one entity from the same starting tick under the same inputs.
#[derive(Clone, Debug, PartialEq)]
pub struct Counterfactual {
    pub from_tick: u64,
    pub to_tick: u64,
    /// The recorded path.
    pub before: Vec<TrailPose>,
    /// The path with the change. It ends early when the changed run faults.
    pub after: Vec<TrailPose>,
    pub fault: Option<ScriptFault>,
}

/// The script line that last moved an entity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PoseWriter {
    pub path: String,
    /// Counted from 1.
    pub line: usize,
    pub hook: &'static str,
    pub tick: u64,
}

fn history(message: impl Into<String>) -> GameplayError {
    GameplayError::Snapshot(message.into())
}

fn pose_of(world: &World, entity: EntityId, tick: u64) -> Option<TrailPose> {
    let transform = world.transform(entity)?;
    Some(TrailPose {
        tick,
        position: transform.position,
        rotation: transform.rotation,
        space: world.world_matrix(entity).and_then(Transform3D::from_matrix),
    })
}

impl GameplayHost {
    /// Where `entity` was at the end of each recorded tick up to the current one, oldest first, at most
    /// [`TRAIL_LIMIT`] poses. Empty without [`record_history`](Self::record_history).
    pub fn entity_trail(&self, entity: EntityId) -> Vec<TrailPose> {
        self.trail_between(entity, 0, self.tick())
    }

    fn trail_between(&self, entity: EntityId, from: u64, to: u64) -> Vec<TrailPose> {
        let mut trail: Vec<TrailPose> = self
            .ring()
            .entries()
            .filter(|entry| entry.tick >= from && entry.tick <= to)
            .filter_map(|entry| {
                let &(_, position, rotation, space) =
                    entry.poses.iter().flat_map(|piece| &**piece).find(|(id, ..)| *id == entity)?;
                Some(TrailPose {
                    tick: entry.tick,
                    position,
                    rotation,
                    space,
                })
            })
            .collect();
        let excess = trail.len().saturating_sub(TRAIL_LIMIT);
        trail.drain(..excess);
        trail
    }

    /// The inputs that ran the recorded ticks after `from`, up to the current one.
    fn inputs_after(&self, from: u64) -> Result<Vec<TickInput>, GameplayError> {
        if self.ring().get(from).is_none() {
            return Err(history(format!(
                "tick {from} is not in the history {:?}",
                self.ring().range()
            )));
        }
        (from + 1..=self.tick())
            .map(|tick| {
                self.ring()
                    .get(tick)
                    .map(|entry| entry.input.clone())
                    .ok_or_else(|| history(format!("tick {tick} was not recorded")))
            })
            .collect()
    }

    fn apply_change(
        &mut self,
        world: &mut World,
        entity: EntityId,
        change: &ReplayChange,
    ) -> Result<(), GameplayError> {
        if !change.scripts.is_empty() {
            self.reload_scripts(world, &change.scripts)?;
        }
        for field in &change.fields {
            self.set_script_field(entity, &field.instance, &field.field, &field.value)?;
        }
        Ok(())
    }

    /// Runs `inputs` one tick each, noting where `entity` ends up, until they run out or a script faults.
    fn run_inputs(
        &mut self,
        world: &mut World,
        dt: f32,
        entity: EntityId,
        inputs: &[TickInput],
        poses: &mut Vec<TrailPose>,
    ) -> Option<ScriptFault> {
        for input in inputs {
            if let Err(fault) = self.step(world, dt, input) {
                return Some(fault);
            }
            poses.extend(pose_of(world, entity, self.tick()));
        }
        None
    }

    /// The path `entity` took from `from_tick` and the one it would have taken with `change`, leaving the
    /// world, the scripts and the history exactly as they are.
    pub fn preview_replay(
        &mut self,
        world: &mut World,
        dt: f32,
        entity: EntityId,
        from_tick: u64,
        change: &ReplayChange,
    ) -> Result<Counterfactual, GameplayError> {
        let inputs = self.inputs_after(from_tick)?;
        let to_tick = self.tick();
        let before = self.trail_between(entity, from_tick, to_tick);
        let mut after = Vec::with_capacity(inputs.len() + 1);
        let new_fault = self.aside(world, |host, world| {
            host.rewind_to_tick(world, from_tick)?;
            after.extend(pose_of(world, entity, from_tick));
            host.apply_change(world, entity, change)?;
            Ok(host.run_inputs(world, dt, entity, &inputs, &mut after))
        })?;

        let excess = after.len().saturating_sub(TRAIL_LIMIT);
        after.drain(..excess);
        Ok(Counterfactual {
            from_tick,
            to_tick,
            before,
            after,
            fault: new_fault,
        })
    }

    /// Does `run`, which may go anywhere in the history, and puts the world, the scripts and the history
    /// back exactly as they were, whatever happened.
    fn aside<T>(
        &mut self,
        world: &mut World,
        run: impl FnOnce(&mut Self, &mut World) -> Result<T, GameplayError>,
    ) -> Result<T, GameplayError> {
        let input = self.last_input().clone();
        let saved = self.capture_entry(world, &input)?;
        let sources = self.sources().to_vec();
        let fault = self.fault().cloned();
        let output = self.take_output();
        let wishes = self.take_wishes();
        let (sounds, rumble) = (self.take_sounds(), self.take_rumble());
        #[cfg(feature = "nanite")]
        let capture = self.take_mouse_capture();
        let drawings = self.take_drawings(world);
        let voices = Voices::take(world);
        #[cfg(feature = "audio")]
        let mixer = world.resources.remove::<std::sync::Arc<horizon_audio::AudioMixer>>();
        let recording = std::mem::replace(&mut self.recording, false);
        // Going back takes the mark away with the change. Both are there again afterwards.
        let edited = world.resources.remove::<EditedByHand>();

        let (done, restored) = self.quietly(|host| {
            let done = run(host, world);
            host.recording = recording;
            (done, host.restore_after_preview(world, &saved, sources))
        });
        // Other scripts that ran in between have left one, and it is no part of what was restored.
        world.resources.remove::<EditedByHand>();
        if let Some(edited) = edited {
            world.resources.insert(edited);
        }
        self.set_fault(fault);
        self.set_output(output);
        self.set_wishes(wishes);
        self.set_sounds(sounds);
        self.set_rumble(rumble);
        #[cfg(feature = "nanite")]
        self.set_mouse_capture(capture);
        self.put_drawings(world, drawings);
        voices.give_back(world);
        // Without it nothing that starts in there is heard.
        #[cfg(feature = "audio")]
        if let Some(mixer) = mixer {
            world.resources.insert(mixer);
        }
        restored?;
        done
    }

    /// The lines that ran in one recorded tick, which runs again for it. If lines are counted anyway,
    /// all that ran so far.
    fn lines_of_tick(
        &mut self,
        world: &mut World,
        dt: f32,
        tick: u64,
    ) -> Result<Vec<LineCount>, GameplayError> {
        if self.vm().counters_enabled() {
            return Ok(self.line_counts());
        }
        let from = tick.saturating_sub(1);
        let input = self.ring().get(tick).map(|entry| entry.input.clone());
        let input = input.ok_or_else(|| history(format!("tick {tick} was not recorded")))?;
        let lines = self.aside(world, |host, world| {
            host.rewind_to_tick(world, from)?;
            host.enable_counters();
            // A tick that faults moved it before that.
            let _ = host.step(world, dt, &input);
            Ok(host.line_counts())
        });
        self.vm_mut().disable_counters();
        lines
    }

    fn restore_after_preview(
        &mut self,
        world: &mut World,
        saved: &RingEntry,
        sources: Vec<ScriptSource>,
    ) -> Result<(), GameplayError> {
        self.restore_entry(world, saved)?;
        self.set_sources(sources);
        self.set_last_input(saved.input.clone());
        Ok(())
    }

    /// Rewinds to `from_tick`, makes `change` and runs the recorded inputs forward again, which replaces the
    /// history after that tick. The world is left at the tick it was at, unless the new run faults.
    pub fn replay_from_tick(
        &mut self,
        world: &mut World,
        dt: f32,
        entity: EntityId,
        from_tick: u64,
        change: &ReplayChange,
    ) -> Result<Counterfactual, GameplayError> {
        let inputs = self.inputs_after(from_tick)?;
        let to_tick = self.tick();
        let before = self.trail_between(entity, from_tick, to_tick);
        self.rewind_to_tick(world, from_tick)?;
        let mut after = Vec::with_capacity(inputs.len() + 1);
        let sounds = self.take_sounds();
        let fault = self.quietly(|host| {
            host.apply_change(world, entity, change)?;
            host.ring_mut().truncate_after(from_tick);
            after.extend(pose_of(world, entity, from_tick));
            Ok::<_, GameplayError>(host.run_inputs(world, dt, entity, &inputs, &mut after))
        });
        self.catch_up_sounds(world, sounds);
        let fault = fault?;
        // Whoever looks at what was doesn't want the game to end or go elsewhere over it.
        self.take_wishes();
        let excess = after.len().saturating_sub(TRAIL_LIMIT);
        after.drain(..excess);
        Ok(Counterfactual {
            from_tick,
            to_tick,
            before,
            after,
            fault,
        })
    }

    /// The prefab a behaviour on `entity` says it drives (`for prefabs.player`), when one says so.
    pub fn declared_prefab(&self, entity: EntityId) -> Option<String> {
        for type_name in self.behaviour_names(entity) {
            for source in self.sources() {
                let lines: Vec<&str> = source.text.lines().collect();
                let Some(start) = lines.iter().position(|l| declares(l, "behaviour", type_name)) else {
                    continue;
                };
                // A header may run over several lines, up to the one that opens the body.
                let end = (start..lines.len())
                    .find(|&i| lines[i].contains('{'))
                    .unwrap_or(start);
                let header = lines[start..=end].join(" ");
                if let Some((_, rest)) = header.split_once("for prefabs.") {
                    let name: String = rest
                        .chars()
                        .take_while(|c| c.is_alphanumeric() || *c == '_')
                        .collect();
                    if !name.is_empty() {
                        return Some(name);
                    }
                }
            }
        }
        None
    }

    /// The script line that last turned or moved `entity`, or the nearest parent a script moved: the hook
    /// that ran, and in it the line that writes the pose (or the velocity of a character body). `None` for
    /// what no behaviour of its own has moved. Without line counts it is the first such line, whether it
    /// ran or not; [`last_pose_writer`](Self::last_pose_writer) finds out.
    pub fn pose_writer(&self, world: &World, entity: EntityId) -> Option<PoseWriter> {
        self.writer_among(world, entity, &self.line_counts())
    }

    /// [`pose_writer`](Self::pose_writer), but sure that the line ran. If lines are not counted, the tick
    /// that moved it runs again for that, and everything is put back.
    pub fn last_pose_writer(&mut self, world: &mut World, dt: f32, entity: EntityId) -> Option<PoseWriter> {
        let (_, tick, _) = self.last_move(world, entity)?;
        let counts = self.lines_of_tick(world, dt, tick).unwrap_or_default();
        self.writer_among(world, entity, &counts)
    }

    /// The entity a script moved, `entity` or the nearest parent, with the tick and the hook.
    fn last_move(&self, world: &World, entity: EntityId) -> Option<(EntityId, u64, Lifecycle)> {
        let mut at = entity;
        loop {
            if let Some((tick, hook)) = self.moved(at) {
                return Some((at, tick, hook));
            }
            at = world.parent_of(at).flatten()?;
        }
    }

    fn writer_among(&self, world: &World, entity: EntityId, counts: &[LineCount]) -> Option<PoseWriter> {
        let (at, tick, hook) = self.last_move(world, entity)?;
        for type_name in self.behaviours_with(at, hook) {
            for source in self.sources() {
                let lines: Vec<&str> = source.text.lines().collect();
                let Some(behaviour) = block_at(&lines, 0..lines.len(), |line| {
                    declares(line, "behaviour", type_name)
                }) else {
                    continue;
                };
                let keyword = match hook {
                    Lifecycle::Ready => "ready",
                    Lifecycle::Tick => "tick",
                    Lifecycle::FixedTick => "fixed_tick",
                    Lifecycle::Enable => "enable",
                    Lifecycle::Disable => "disable",
                    Lifecycle::Destroy => "destroy",
                    Lifecycle::Reload => "reload",
                    Lifecycle::Quit => "quit",
                };
                let body = block_at(&lines, behaviour.clone(), |line| declares(line, "on", keyword))
                    .unwrap_or_else(|| behaviour.clone());
                let ran = |index: usize| {
                    counts.is_empty()
                        || counts.iter().any(|count| {
                            count.path == source.path
                                && count.line as usize == index + 1
                                && count.executions > 0
                        })
                };
                // The hook itself first, then the functions of the behaviour it may call.
                let writes = |index: &usize| writes_pose(lines[*index]) && ran(*index);
                let line = body
                    .clone()
                    .find(writes)
                    .or_else(|| behaviour.clone().find(writes))
                    .unwrap_or(body.start);
                return Some(PoseWriter {
                    path: source.path.clone(),
                    line: line + 1,
                    hook: super::host::hook_name(hook),
                    tick,
                });
            }
        }
        None
    }
}

/// Whether `line` declares `name` with `keyword`: `behaviour Name`, `on fixed_tick`.
fn declares(line: &str, keyword: &str, name: &str) -> bool {
    let code = line.split("//").next().unwrap_or("");
    let mut words = code
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty());
    words.by_ref().any(|w| w == keyword) && words.next() == Some(name)
}

/// The lines of the block that the first line in `within` answering `starts` opens, braces counted.
fn block_at(
    lines: &[&str],
    within: std::ops::Range<usize>,
    starts: impl Fn(&str) -> bool,
) -> Option<std::ops::Range<usize>> {
    let start = within.clone().find(|&i| starts(lines[i]))?;
    let mut depth = 0i32;
    let mut opened = false;
    for index in start..within.end {
        for c in lines[index].split("//").next().unwrap_or("").chars() {
            match c {
                '{' => {
                    depth += 1;
                    opened = true;
                }
                '}' => depth -= 1,
                _ => {}
            }
        }
        if opened && depth <= 0 {
            return Some(start..index + 1);
        }
    }
    Some(start..within.end)
}

/// Whether `line` assigns a position, a rotation or a velocity.
fn writes_pose(line: &str) -> bool {
    let code = line.split("//").next().unwrap_or("");
    [
        ".at", ".world_position", ".rotation", ".velocity", ".orientation",
    ]
        .iter()
        .any(|member| {
            code.match_indices(member).any(|(at, _)| {
                let mut rest = &code[at + member.len()..];
                // `.velocity.x = 1` writes it too.
                if [".x", ".y", ".z"].iter().any(|lane| rest.starts_with(lane)) {
                    rest = &rest[2..];
                }
                let rest = rest.trim_start();
                (rest.starts_with('=') && !rest.starts_with("=="))
                    || ["+=", "-=", "*=", "/="].iter().any(|op| rest.starts_with(op))
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_assignments_to_the_pose_only() {
        assert!(writes_pose("me.at = me.at + (1, 0);"));
        assert!(writes_pose("    body.velocity.x += 4;"));
        assert!(writes_pose("me.pose.at = (0, 0);"));
        assert!(writes_pose("nodes.Pivot.transform.at = vec3(0.0, 1.0, 0.0);"));
        assert!(writes_pose("me.transform.orientation = turned;"));
        assert!(writes_pose("me.body.velocity.z -= 1.0;"));
        assert!(!writes_pose("let q = me.transform.orientation;"));
        assert!(!writes_pose("if (me.at == (0, 0)) {}"));
        assert!(!writes_pose("let x = me.rotation; // me.rotation = 1"));
    }

    #[test]
    fn blocks_are_found_by_their_braces() {
        let lines = [
            "behaviour A() {",
            "  on tick(dt) {",
            "  }",
            "  on fixed_tick(dt) { me.rotation = 1; }",
            "}",
            "behaviour B() {}",
        ];
        let a = block_at(&lines, 0..6, |l| declares(l, "behaviour", "A")).unwrap();
        assert_eq!(a, 0..5);
        assert_eq!(
            block_at(&lines, a, |l| declares(l, "on", "fixed_tick")),
            Some(3..4)
        );
    }
}
