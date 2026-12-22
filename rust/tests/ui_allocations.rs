//! Native allocation checks for the live diagnostic widgets, after their initial layout and warmup.
#![cfg(all(feature = "allocation-counts", not(target_arch = "wasm32")))]

use horizon::core::{Rect, threading::LoopSlice};
use horizon::measure_thread_allocations;
use horizon::ui::{
    Ui,
    diagnostics::{
        DiagnosticsInput, GpuPassTiming, LoopStatsSnapshot, PerformanceDetail, PerformanceFace,
        PerformanceOverlay,
    },
    display::Readout,
};

#[test]
fn changing_readout_values_reuse_numeric_storage() {
    let mut readout = Readout::new("1.00", "ms");
    readout.set_number(1., 2);
    let counts = measure_thread_allocations(|| {
        for i in 0..2000 {
            readout.set_number(
                if i % 2 == 0 {
                    f32::MIN
                } else {
                    i as f32 * 0.25
                },
                2,
            );
            std::hint::black_box(&readout.value);
        }
    })
    .unwrap();
    assert_eq!(readout.value, "499.75");
    assert_eq!((counts.count, counts.bytes), (0, 0));
}

fn sample(rate: f64, busy: bool) -> PerformanceOverlay {
    let stats = LoopStatsSnapshot {
        rate,
        target_rate: 120.,
        work_ms: 1000. / rate,
        timeline: vec![
            LoopSlice {
                gap_ms: (1000. / rate) as f32,
                work_ms: 3.,
                ..Default::default()
            };
            32
        ],
        timeline_count: 32,
        ..Default::default()
    };
    let mut overlay = PerformanceOverlay::new();
    overlay.update(&DiagnosticsInput {
        render: Some(stats.clone()),
        simulation: Some(stats),
        gpu_frame_ms: 8.,
        gpu_passes: vec![
            GpuPassTiming {
                name: "world".into(),
                milliseconds: if busy { 5. } else { 2. },
                count: 1,
                depth: 0,
            },
            GpuPassTiming {
                name: "lights".into(),
                milliseconds: 1.,
                count: 2,
                depth: 1,
            },
            GpuPassTiming {
                name: "overlay".into(),
                milliseconds: 3.,
                count: 1,
                depth: 0,
            },
        ],
        ..Default::default()
    });
    overlay
}

#[test]
fn changing_diagnostics_rewrite_both_faces_without_allocating() {
    // Keep input collection outside the measurement. Each refresh still has to re-rank passes,
    // move a child row, update the timeline and display a different frame rate.
    let mut samples = [sample(60., true), sample(120., false)];
    let mut ui = Ui::new();
    let mut face = PerformanceFace::load(&mut ui).unwrap();
    let fps = ui.find("fps").unwrap();
    let mut cycle = |ui: &mut Ui, i: usize| {
        let overlay = &mut samples[i % 2];
        for detail in [PerformanceDetail::Full, PerformanceDetail::Compact] {
            overlay.detail = detail;
            face.show(ui, overlay).unwrap();
        }
        assert_eq!(
            ui.get::<Readout>(fps).unwrap().value,
            if i % 2 == 0 { "60" } else { "120" }
        );
    };
    for i in 0..6 {
        cycle(&mut ui, i);
    }
    ui.update(&Default::default(), Rect::new(0., 0., 1600., 900.), 0.016);
    let generation = ui.generation();
    let counts = measure_thread_allocations(|| {
        for i in 0..200 {
            cycle(&mut ui, i);
        }
    })
    .unwrap();
    assert!(ui.generation() > generation);
    assert_eq!((counts.count, counts.bytes), (0, 0));
}
