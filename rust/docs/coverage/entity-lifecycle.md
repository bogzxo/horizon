# Entity lifecycle: C# Entity* tests against horizon-scene

Scope: the eight `Entity*Tests` classes in `Horizon.Tests/Core` (94 cases, 3D specifics ignored) compared with `crates/horizon-scene`. Rust tests live in `crates/horizon-scene/src/lifecycle_tests.rs` (new) and `tests.rs` (existing). Every test runs through a real `World`; nothing is mocked.

## Behaviour added to production code

The comparison found real gaps. All are in `crates/horizon-scene/src/lib.rs`; no existing public signature changed (`HierarchyError` gained the variants `Duplicate` and `NotAChild`).

- Panic safety. A panic in a component callback used to leave the world with its pass order taken (`advance`), the resource missing (`with_resource`), or teardown half done (`remove`, `destroy`, `clear`, `Drop`). Now `advance` never takes the order list, `with_resource` always puts the resource back and flushes commands, and teardown finishes for the whole subtree before the first panic is resumed. `Drop for World` does not abort when it already unwinds.
- Mid-pass restructuring. Reparenting or reordering an entity during a pass left the pass iterating a stale order, so a moved child could take two turns or none. A restructure now rebuilds the order and a per-entity pass stamp gives each entity at most one turn per pass.
- New API: `World::reorder_child`, `adopt_children`, `replace_children` (validated as a whole before anything changes), `move_component` and `Commands::move_component`, `subtree`, `find_components`, `require` (error names the wanted type and what the entity has), `short_type_name`.
- `spawn_child` and `set_parent` share one validated path (cycles, missing entities).

## Method-to-test mapping

Test names are in `lifecycle_tests.rs` unless noted.

### EntityComponentRemovalDuringUpdateTests (18)

| C# method | Rust test |
|---|---|
| removed by earlier one in Capture is not captured or drawn | `a_component_removed_by_an_earlier_one_gets_no_call_later_in_that_pass`, `a_removed_component_is_not_drawn_and_a_disabled_one_is_skipped` |
| removed after a capture is still drawn from that frame | `held_tests::a_payload_outlives_its_component_and_is_released_with_its_last_frame`, `removal_after_a_hold_changes_no_older_frame_at_any_component_count` |
| removed by earlier one while drawing directly is not drawn | `a_removed_component_is_not_drawn_and_a_disabled_one_is_skipped` |
| script moved during update runs only for new owner next frame | `a_component_moved_during_an_update_runs_only_for_its_new_owner_from_the_next_frame` |
| cannot be added to another entity without removal first | `a_component_is_on_one_entity_and_moving_it_to_its_own_owner_changes_nothing` (Rust has no shared instance: `add` takes a box, `move_component` is the only transfer) |
| removing one instance never removes an equal one | `removing_one_of_two_identical_components_leaves_the_other` |
| removing an equal instance before set-up leaves the other waiting | same test plus `a_component_removed_before_set_up_is_never_initialized` |
| removed and added again, OnEnable/OnDisable alternate | `active_changes_alternate_through_disable_move_and_removal` |
| moved while on is enabled once and disabled once | same test |
| switched off in own Initialize stays off | `a_component_switched_off_in_its_own_initialize_stays_off` |
| removed while an earlier one is set up is never set up, order kept | `a_component_removed_while_an_earlier_one_is_set_up_is_never_set_up` |
| removed during own Initialize gets no OnEnable | `a_component_removed_during_its_own_initialize_runs_no_more` |
| removed from another thread while being set up | Not applicable, `World` is single threaded (`!Sync` through `Box<dyn Component>` ownership rules) |
| child removed by earlier one in UpdateState gets no call | `a_child_destroyed_by_an_earlier_one_gets_no_call_later_in_that_pass` |
| child removed by earlier sibling | same test (sibling variant) |
| child removed before set-up is not set up by old parent | `a_child_detached_before_set_up_is_set_up_as_a_root` (difference: a detached child is a root and still runs) |
| guide's fuse | `a_fuse_takes_itself_off_and_leaves_a_flame_for_the_next_frame` |
| warm turns after a removal do not allocate | `warm_turns_keep_the_worlds_buffers_in_place`, see "Allocation" |

### EntityHierarchyLifecycleEdgeTests (15)

| C# method | Rust test |
|---|---|
| entity cannot be added to itself | `cycles_are_refused_before_anything_changes` |
| adding an ancestor as child is refused before anything changes | same test |
| child of one parent cannot be added to another, SetParent moves it | `set_parent_moves_a_child_between_parents` |
| adding the same child again does nothing | `adopting_a_child_it_already_has_does_nothing` |
| parent reference only pointing at another entity can still be added | Not applicable, Rust has one parent link and no separate non-owning reference |
| Equals-overriding children are separate | `identical_children_are_separate_entities_that_reorder_and_leave_alone` (entities are ids, identity cannot be overridden) |
| waiting Equals-overriding child is removed alone | `a_waiting_child_destroyed_alone_leaves_its_sibling_to_be_set_up` |
| SetParent to a disposed entity fails without taking the child out | `set_parent_to_a_gone_entity_leaves_the_child_where_it_was` |
| SetParent refuses a cycle and leaves the child | `cycles_are_refused_before_anything_changes` |
| guide's squad moves only with SetParent | `set_parent_moves_a_child_between_parents` |
| re-added and switched on mid-capture is not captured or drawn | `a_component_added_and_switched_on_mid_pass_waits_to_be_set_up` and `held_tests::active_state_changes_and_re_addition_are_kept_per_frame` (held frames) |
| re-added and switched on while drawing directly is not drawn | same test: it is not initialized, so it is not drawn |
| new component switched on before set-up is on at once | `a_component_added_and_switched_on_mid_pass_waits_to_be_set_up` |
| switched off while waiting stays off once set up | `a_component_switched_off_while_waiting_stays_off_once_set_up` |
| re-added from own Initialize is set up again before enabled | `a_component_moved_from_its_own_initialize_is_switched_on_only_there` |
| moved to another entity from own Initialize enabled only there | same test |

### EntityParentOwnershipTests (16)

C# splits "parent reference" (non-owning) from "owned child". Rust has one link. `set_parent` moves, which is what C# `SetParent` does; the C# refusals for an owned child have no counterpart.

| C# method | Rust test |
|---|---|
| set parent of owned child to null is refused | Different by design: `set_parent(None)` detaches. `a_child_is_in_exactly_one_list_whatever_is_done_to_it` checks the one-list invariant after it |
| set to another entity refused, never in two lists | `a_child_is_in_exactly_one_list_whatever_is_done_to_it` |
| setting the parent it already has does nothing | `adopting_a_child_it_already_has_does_nothing` |
| non-owning reference can be set, moved, cleared | Not applicable |
| child whose owner was disposed is not owned any more | `destroying_a_parent_takes_its_children_and_a_detached_child_survives` |
| parent reference to itself refused | `cycles_are_refused_before_anything_changes` |
| loops refused, ancestor walks end | same test, plus `a_subtree_walk_covers_deep_and_wide_trees` |
| loop through an owned child refused | same test |
| guide sample for parent references | Not applicable |
| set parent of an attached component refused | `a_component_is_on_one_entity_and_moving_it_to_its_own_owner_changes_nothing` |
| component on no entity can have its parent set | Not applicable |
| child moved away during old parent's physics gets turn from new one only | `a_child_moved_away_during_its_old_parents_pass_gets_its_turn_from_the_new_one_only` (update and fixed) |
| moved away during direct draw is drawn by new one only | same test (draw list checked) |
| frame captured before a move still draws the child where it was | `held_tests::a_frame_held_before_a_move_keeps_the_child_where_it_was`; poses also `captured_poses_hold_across_later_mutation_and_blend_between_ticks` |
| moved back to the same parent during its turn gets one turn | `a_child_moved_during_the_pass_never_gets_two_turns` |
| warm turns and captures of a hierarchy do not allocate | `warm_turns_keep_the_worlds_buffers_in_place` |

### EntityBatchAddTests (8) and EntityChildReplacementTests (3)

| C# method | Rust test |
|---|---|
| AddEntities preserves order, names, initialization, pre-initialized children | `adopting_children_keeps_the_order_and_is_atomic` |
| typed spans, lists, arrays, custom read-only lists | Not applicable, one `&[EntityId]` signature |
| validates atomically before mutating | `adopting_children_keeps_the_order_and_is_atomic`, `replacing_children_keeps_survivors_and_sets_up_only_new_ones` |
| rejects disposed parent even for an empty batch | `adopting_children_keeps_the_order_and_is_atomic` |
| reference identity and non-owning parent references | Not applicable |
| on live parent notes dirty, preserves previous snapshots | Order rebuild covered by `reordering_children_in_a_callback_changes_the_rest_of_that_pass`; held frames `held_tests::held_children_follow_the_hierarchy_as_it_stood` |
| AddEntities and AddEntity propagate subtree capabilities | Not applicable, no capability flags |
| repeated AddEntity without reading Children | `an_entity_adopted_in_a_callback_has_one_turn_in_that_pass` |
| replacement keeps survivor order, initializes only new children | `replacing_children_keeps_survivors_and_sets_up_only_new_ones` |
| replacement validates whole change first | same test |
| replacement updates ancestor capabilities, keeps captured children | Capabilities not applicable. Captured children `held_tests::held_children_follow_the_hierarchy_as_it_stood`, `a_held_frame_draws_what_the_world_drew_at_that_moment` |

### EntityComponentQueryTests (6)

| C# method | Rust test |
|---|---|
| RequireComponent returns the first or says what the entity has | `require_returns_the_first_or_says_what_the_entity_has` |
| component requires its sibling in Initialize once | `a_component_requires_its_sibling_in_initialize_once` (same instance, one `initialize`, diagnostic for a missing one) with `Context::get`/`require`/`sibling_component_infos`; see "Require/get during component initialize" below |
| typed queries fill a caller list in a stated order | `subtree_queries_fill_a_caller_list_in_a_stated_order` |
| queries follow removal, reparenting, disabling | same test |
| removed before set up is never initialized | `a_component_removed_before_set_up_is_never_initialized` |
| warm queries do not allocate | `a_subtree_walk_covers_deep_and_wide_trees` (inline stack of 32, spill beyond) |

### EntityTickCaptureTests (6) and EntityTickSafetyTests (3 methods, 7 cases)

| C# method | Rust test |
|---|---|
| held older frame preserves children, components, poses across mutations | Poses: `captured_poses_hold_across_later_mutation_and_blend_between_ticks`. Children, components, twelve later frames: `held_tests::an_older_frame_keeps_children_components_and_poses_across_mutations` |
| coupled capture with no clock invokes all enabled callbacks | `passes_visit_parents_first_depth_first_and_components_in_add_order` |
| over 64 components preserve bitmask across held frames and capture removal | `every_component_count_draws_what_is_switched_on` (1 to 1000 components, 64 boundary included). held frames at 1, 63, 64, 65, 72, 128, 129 and 200 components: `held_tests::removal_after_a_hold_changes_no_older_frame_at_any_component_count`. The bitmask itself is not applicable (membership is a list) |
| plain component add and remove back to fast path | Not applicable, one dispatch path |
| snapshot inline slots preserve break, blending, null clock | `a_snap_breaks_blending_and_a_reused_slot_starts_clean`, `deep_hierarchies_compose_and_a_child_may_opt_out_of_its_parent` (70 levels, past the 32 inline slots), `a_component_sees_the_pose_of_a_parent_changed_earlier_in_the_pass` |
| steady-state tick and capture allocate zero bytes | `warm_turns_keep_the_worlds_buffers_in_place`, see "Allocation" |
| explicit interface implementations use interface dispatch | Not applicable |
| inherited explicit interface and mixed components keep dispatch order | `passes_visit_parents_first_depth_first_and_components_in_add_order` |
| concurrent structural churn never throws InvalidCastException | Not applicable, single threaded. Panic safety is covered by the next group |

### Rust-only groups with no C# counterpart (added from the findings)

- Panic and teardown: `a_panic_in_an_update_leaves_the_world_able_to_run_the_next_pass`, `a_panic_inside_with_resource_puts_the_resource_back`, `a_panic_in_removed_still_tears_down_the_whole_subtree`, `dropping_a_world_runs_every_removed_even_during_a_panic`.
- Cross-world and stale ids: `handles_of_another_world_or_an_earlier_occupant_reach_nothing`.
- Command flush: `commands_flush_in_order_and_nested_commands_run_in_the_same_flush`, `after_fixed_runs_one_operation_per_type_and_explicit_beats_fallback`.

## Exact gaps and intentional differences

### Held frames (ported as extraction, `held.rs`)

C# holds a render frame whose component bitmask and snapshot slots say who took part and what they published at tick time. Rust holds a `HeldFrame` instead (`World::hold_frame`, `hold_frame_into`):

- At the hold, every entity that is enabled in its hierarchy is recorded with its parent, subtree extent and pose pair (previous and current capture, blendable unless a snap broke it). Every component that is set up and on, on a shown entity, is recorded by `ComponentId` and asked once for an immutable payload, `Component::capture(&self, &CaptureContext) -> Option<Captured>`. `Captured` is a shared `Fn(&mut DrawContext)`; the default `capture` returns `None`, so existing components take part without a payload.
- `HeldFrame::draw(&Resources, &mut frame, alpha)` replays payloads in the world's draw order with the held pose blended at `alpha`. It takes no world, looks nothing up, calls no `active_changed`, `removed` or `capture`, and can be called any number of times. Queries: `was_captured`, `was_component_captured`, `parent_of`, `children_of`, `components_of`, `pose_of`, `transform`, `entities`.
- Frames are independent (twelve held at once in the C# test), may outlive the world, and share a payload only when a component returns clones of one `Captured`. Dropping the last frame releases the payload. `hold_frame_into` reuses buffers for a ring of frames. Nothing runs and nothing is allocated for a world that is never held.
- A panic in `capture` leaves the world whole and the frame being filled empty.

Differences from C#: the payload is the component's choice, so a component with no `capture` takes part (membership) but draws nothing from a frame; C# renders every captured component object's live state. Removal while a frame is being captured cannot happen, because `capture` takes `&self` and no world access. `resources` passed to `draw` are the host's live ones and are not held. A held frame is single threaded (`Rc`), like the world. `HasSubtreePhysics`/`HasSubtreeCapture` have no Rust counterpart: `advance` resolves every entity's transform regardless, so subtree flags would skip only per-component flag checks, with nothing measured to justify them.

Verification (2026-12-20, `CARGO_TARGET_DIR=C:\Users\bogdan\AppData\Local\HorizonNativePhase1`, jobs 2, non-incremental): `cargo test --locked -p horizon-scene` passed 78 of 78 (the 17 `held_tests` tests included; latest log `manual-next/owner23b/horizon_scene.log`); `cargo check --locked -p horizon-scene --tests --target wasm32-unknown-unknown` clean (`manual-next/owner23b/wasm_check_horizon_scene.log`); `cargo check --locked -p horizon-audio -p horizon-camera -p horizon-physics2d` clean; rustfmt clean. The crate has no features, so `--no-default-features` is the same build.

Real 2D component consumers (`SpriteRenderer`, `Text2D`, `HudTextLayer`, `SpriteBatchMesh`, `ParticleEmitter`, `TileMapComponent`) and `Scene2DContext::hold_world`/`draw_held_world` are documented in [held-frame.md](held-frame.md). Latest scoped native/wasm runs (2026-12-20, logs under `manual-next/owner23b/`): `held_components2d` 13/13, `components2d::` lib 11/11, `engine::held_draw_tests` 5/5, `scene_replacement` 5/5, `wasm_check_held_components2d` clean (no GPU readback).

### Other gaps

- `RequireComponent` of the executing component itself, or of a component another entity owns, from inside `Component::initialize`: `Context` reaches only the other components of its own entity.
- `HasSubtree*` capability flags and the 64-bit capture mask do not exist, see "Held frames". Their effect (draw only what is on) is covered by the component count and held frame tests.
- Thread cases, `Equals` overrides, explicit interface dispatch and non-owning parent references have no Rust equivalent.

### Intentional differences

- `remove` and `destroy` send `active_changed(false)` first when the component was active and initialized, then `removed`. `removed` also runs for a component that was never initialized.
- A detached child becomes a root and is still set up and updated by the world. C# leaves a disowned child un-initialized.
- An entity moved during a pass gets at most one turn in that pass. C# can give two when the move lands after the entity was already visited.
- `move_component` resets initialization on the new owner, so `initialize` runs again there. `active_changed(false)` fires on the old owner when the component was active and initialized, `active_changed(true)` on the new owner after set-up.
- Zero-allocation expectations. The workspace forbids `unsafe`, which rules out a counting `#[global_allocator]`. `warm_turns_keep_the_worlds_buffers_in_place` records the capacity and pointer of the world's internal buffers (order list, command queue, waiting list, transform samples) across warm turns, captures and removals and asserts they never move or grow. This proves no growth, not zero allocation. Callbacks that allocate themselves are not seen.

## Checks

Scoped runs only (`cargo test -p horizon-scene`, `cargo check -p horizon-scene --target wasm32-unknown-unknown`). Results are in the report that accompanied this file.

## Require/get during component initialize (2026-12-20)

C# (`Entity.RequireComponent<T>()` / `GameComponent.RequireComponent<T>()`) looks up the first matching component on the owning entity and can be called during `Initialize()` (after attachment). It may return any attached component, including by same type.

Rust now provides `Context::get::<T>()`, `Context::require::<T>()`, and `Context::sibling_component_infos()` for safe same-entity dependency lookup during `initialize`/`update`/`fixed_update`/`message` callbacks.

Differences / boundaries:
- **Self-access:** the currently executing component is excluded from `Context` lookup to avoid unsound aliasing (`&mut self` is active). `require::<SelfType>()` reports missing unless another sibling of the same type exists.
- **Sibling/future initialization:** lookup sees sibling component values present on the entity (added before or after in entity order). It does not imply the sibling's `initialize()` has run; callers should not assume initialized state beyond presence/type/enabled info.
- **Order:** first match is entity component order excluding current component.
- **Missing:** `require` returns `MissingComponent::Component { entity, wanted, has }` listing sibling component short type names (excluding current).
- **Callback panics:** no unsafe aliasing is introduced; panics still unwind through existing guarded paths (`with_resource`/teardown). A panic during initialize remains catchable by host and world stays usable afterward (regression covered).
- **No deferred mutation API added:** lookup is read-only; structural mutation remains via `Commands`/`World` methods.
## Allocation regression (steady-state fixed update + sibling lookup)

- Added `tests/entity_allocations.rs` (gated by existing `allocation-counts` feature, native only) following `tests/ui_allocations.rs` pattern.
- Measures warm-steady fixed updates over many active entities; compares world with `Context::get()/sibling_component_infos()` in `fixed_update` vs plain fixed update.
- Asserts no allocation delta vs plain path and no steady-state allocations for that workload (no warm-up/construction inside measurement).
- Real scoped execution not run in this turn due to 14:40:00–14:47:00 UTC (16:40:00–16:47:00 SAST) quiet window / long-job overlap rule.