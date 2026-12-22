//! Retained against immediate compositor drawing, on the real `UiCompositor` with real widgets.
//!
//! Each module is a vertical stack of labels and a button now and then. `draw` paints every
//! module into one canvas every frame (the immediate path). `draw_retained` keeps a canvas per
//! module and paints a module again only when its signature changed (`compositor/retained.rs`);
//! `retained_append` additionally appends those canvases into one, which is what a host that wants a single
//! canvas does. The C# counterpart is `UICompositor` with `UIInBetween`: a tick's paint lists are
//! kept and a frame between ticks resolves them without painting.
//!
//! What is timed is the CPU side only: `update` (shown on its own so it can be taken off), then the
//! painting. Drawing the canvases on a GPU is not part of it and is not claimed.

use glam::vec2;
use horizon_core::Rect;
use horizon_graphics::Canvas;
use horizon_input::InputState;
use horizon_ui::WidgetId;
use horizon_ui::compositor::{ModuleId, UiCompositor};
use horizon_ui::containers::vstack;
use horizon_ui::controls::{Button, Label};

use super::support::{Candidate, Counts, Plan, Report, debug_hash, run_balanced};

pub const SCREEN: Rect = Rect::new(0.0, 0.0, 1280.0, 720.0);
const DT: f32 = 1.0 / 60.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Change {
    /// Nothing changes: the UI is standing still.
    Nothing,
    /// A label of the first module gets new text.
    OneModule,
    /// A label of every module gets new text.
    EveryModule,
}

pub struct Fixture {
    pub compositor: UiCompositor,
    labels: Vec<(ModuleId, WidgetId)>,
    tick: u64,
}

impl Fixture {
    /// `modules` modules of `rows` labels each, laid out and painted once so what follows is a
    /// warm frame and not the first.
    pub fn new(modules: usize, rows: usize) -> Self {
        let mut compositor = UiCompositor::new();
        let mut labels = Vec::new();
        for m in 0..modules {
            let id = compositor.create_module();
            let module = compositor.module_mut(id).expect("module");
            module.position = vec2((m % 4) as f32 * 310.0, (m / 4) as f32 * 360.0);
            let root = vstack(&mut module.ui, 2.0);
            for r in 0..rows {
                let label = module.ui.add_child(
                    root,
                    Label::new(format!("Module {m} row {r:03} status ok {:06}", 0)),
                );
                if r == 0 {
                    labels.push((id, label));
                }
                if r % 4 == 3 {
                    module.ui.add_child(root, Button::new("Apply"));
                }
            }
        }
        let mut fixture = Self {
            compositor,
            labels,
            tick: 0,
        };
        fixture.frame(Change::Nothing);
        fixture.compositor.draw_retained();
        fixture
    }

    pub fn modules(&self) -> usize {
        self.labels.len()
    }

    /// The change and the update of one frame, the same whichever way it is painted.
    pub fn frame(&mut self, change: Change) {
        self.tick += 1;
        let text = format!("changed {:06}", self.tick % 1_000_000);
        let touched = match change {
            Change::Nothing => 0,
            Change::OneModule => 1,
            Change::EveryModule => self.labels.len(),
        };
        for &(id, label) in &self.labels[..touched] {
            let module = self.compositor.module_mut(id).expect("module");
            module
                .ui
                .get_mut::<Label>(label)
                .expect("label")
                .set_text(text.clone());
        }
        self.compositor.update(&InputState::default(), SCREEN, DT);
    }
}

pub fn counts_of(canvases: &[&Canvas], repainted: usize) -> Counts {
    vec![
        ("quads", canvases.iter().map(|c| c.len() as u64).sum()),
        (
            "mesh_vertices",
            canvases.iter().map(|c| c.mesh_vertex_count() as u64).sum(),
        ),
        ("repainted", repainted as u64),
    ]
}

/// One frame each way, for the parity tests: what the immediate path painted, and what the
/// retained path hands over, appended into one canvas.
pub fn immediate_and_retained(
    a: &mut Fixture,
    b: &mut Fixture,
    change: Change,
) -> (Canvas, Canvas, usize, Vec<Counts>) {
    a.frame(change);
    b.frame(change);
    let mut immediate = Canvas::new();
    a.compositor.draw(&mut immediate);
    let frame = b.compositor.draw_retained();
    let repainted = frame.repainted;
    let layers: Vec<Counts> = frame.layers.iter().map(|l| counts_of(&[l], 0)).collect();
    let mut merged = Canvas::new();
    for layer in &frame.layers {
        merged.append(layer);
    }
    (immediate, merged, repainted, layers)
}

pub fn time(name: &'static str, change: Change, modules: usize, rows: usize, plan: Plan) -> Report {
    let mut update_only = Fixture::new(modules, rows);
    let mut immediate = Fixture::new(modules, rows);
    let mut retained = Fixture::new(modules, rows);
    let mut appended = Fixture::new(modules, rows);
    let mut canvas = Canvas::new();
    let mut merged = Canvas::new();
    let mut candidates = vec![
        Candidate::new("update_only", || {
            update_only.frame(change);
            vec![("modules", update_only.modules() as u64)]
        }),
        Candidate::new("immediate_draw", || {
            immediate.frame(change);
            canvas.clear();
            immediate.compositor.draw(&mut canvas);
            counts_of(&[&canvas], modules)
        }),
        Candidate::new("retained_layers", || {
            retained.frame(change);
            let frame = retained.compositor.draw_retained();
            counts_of(&frame.layers, frame.repainted)
        }),
        Candidate::new("retained_append", || {
            appended.frame(change);
            let frame = appended.compositor.draw_retained();
            merged.clear();
            for layer in &frame.layers {
                merged.append(layer);
            }
            counts_of(&[&merged], frame.repainted)
        }),
    ];
    run_balanced(name, plan, &mut candidates)
}

pub fn hash(c: &Canvas) -> u64 {
    debug_hash(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEQUENCE: [Change; 7] = [
        Change::Nothing,
        Change::Nothing,
        Change::OneModule,
        Change::OneModule,
        Change::EveryModule,
        Change::Nothing,
        Change::OneModule,
    ];

    #[test]
    fn retained_and_immediate_paint_the_same_quads_and_repaint_only_what_changed() {
        let (modules, rows) = (4, 12);
        let mut a = Fixture::new(modules, rows);
        let mut b = Fixture::new(modules, rows);
        for change in SEQUENCE {
            let (immediate, merged, repainted, _) = immediate_and_retained(&mut a, &mut b, change);
            assert!(
                immediate.len() > modules * rows,
                "{change:?} painted too little"
            );
            assert_eq!(merged.len(), immediate.len(), "{change:?} quads");
            assert_eq!(
                merged.mesh_vertex_count(),
                immediate.mesh_vertex_count(),
                "{change:?} mesh"
            );
            let want = match change {
                Change::Nothing => 0,
                Change::OneModule => 1,
                Change::EveryModule => modules,
            };
            assert_eq!(repainted, want, "{change:?} repaints");
        }
    }

    #[test]
    fn retained_and_immediate_make_the_same_canvas_content() {
        let (modules, rows) = (4, 12);
        let mut a = Fixture::new(modules, rows);
        let mut b = Fixture::new(modules, rows);
        for change in SEQUENCE {
            let (immediate, merged, _, _) = immediate_and_retained(&mut a, &mut b, change);
            crate::support::assert_same(&merged, &immediate, format_args!("{change:?}"));
        }
    }

    #[test]
    fn a_changed_label_shows_in_the_retained_frame() {
        let mut stale = Fixture::new(2, 6);
        let mut fresh = Fixture::new(2, 6);
        let (_, before, _, _) = immediate_and_retained(&mut stale, &mut fresh, Change::Nothing);
        let (_, after, repainted, _) =
            immediate_and_retained(&mut stale, &mut fresh, Change::OneModule);
        assert_eq!(repainted, 1);
        assert_ne!(hash(&before), hash(&after), "the new text must be painted");
    }
}
