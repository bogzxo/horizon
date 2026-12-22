//! The GPU bridge hands its simulator out shared, so a renderer and a collision feed work on the
//! one pool. What needs a device is `#[ignore]`d and also wants `HORIZON_GPU_TEST=1`, like the
//! `horizon-particles` GPU test. The rest is checked by the compiler: the signatures a caller
//! (the gallery, on native and in the browser) relies on.
#![cfg(feature = "gpu-particles")]

use std::sync::Arc;

use horizon_particles::GpuParticleSimulator;
use horizon_physics2d::{GpuPhysicsParticleBridge, PhysicsParticleGpuConfig};

/// The shapes of the API, compiled on every target and never called.
#[allow(dead_code)]
fn the_api_a_caller_relies_on(
    bridge: &mut GpuPhysicsParticleBridge,
    device: horizon_graphics::GraphicsDevice,
) {
    let shared: Arc<GpuParticleSimulator> = bridge.shared_simulator();
    let borrowed: &GpuParticleSimulator = bridge.simulator();
    let _same_id: bool = shared.id() == borrowed.id();
    let _on_device: bool = bridge.device_matches(&device);
    let _replaced: Result<Arc<GpuParticleSimulator>, horizon_graphics::GraphicsError> =
        bridge.replace_device(device);
    let _config = PhysicsParticleGpuConfig::default();
}

#[cfg(not(target_arch = "wasm32"))]
mod with_a_device {
    use std::future::Future;
    use std::pin::pin;
    use std::sync::Arc;
    use std::task::{Context, Poll, Wake, Waker};
    use std::thread::{self, Thread};

    use glam::Vec2;
    use horizon_graphics::GraphicsDevice;
    use horizon_physics2d::{
        ColliderShape, GpuPhysicsParticleBridge, ParticleState2D, PhysicsParticleFeed2D,
        PhysicsParticleGpuConfig,
    };

    struct Unpark(Thread);

    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }

    /// Runs a future to its end on this thread, no executor crate needed.
    fn run<F: Future>(future: F) -> F::Output {
        let mut future = pin!(future);
        let waker = Waker::from(Arc::new(Unpark(thread::current())));
        let mut cx = Context::from_waker(&waker);
        loop {
            if let Poll::Ready(value) = future.as_mut().poll(&mut cx) {
                return value;
            }
            thread::park();
        }
    }

    fn device() -> Option<GraphicsDevice> {
        if std::env::var("HORIZON_GPU_TEST").as_deref() != Ok("1") {
            eprintln!("skipping GPU test (set HORIZON_GPU_TEST=1)");
            return None;
        }
        Some(run(GraphicsDevice::headless()).expect("headless device"))
    }

    fn falling(count: usize) -> Vec<ParticleState2D> {
        (0..count)
            .map(|i| ParticleState2D::new(Vec2::new(i as f32 * 3.0, 40.0), Vec2::ZERO))
            .collect()
    }

    /// The handle is the bridge's own simulator: same allocation, same `id`, same buffers, and
    /// the count of owners goes up and down with the handles.
    #[test]
    #[ignore = "requires real GPU adapter; opt-in with HORIZON_GPU_TEST=1"]
    fn the_shared_simulator_is_the_one_the_bridge_runs() {
        let Some(device) = device() else { return };
        let bridge = GpuPhysicsParticleBridge::new(device, 64).expect("bridge");

        let a = bridge.shared_simulator();
        let b = bridge.shared_simulator();
        assert!(Arc::ptr_eq(&a, &b));
        assert!(std::ptr::eq(bridge.simulator(), Arc::as_ptr(&a)));
        assert_eq!(a.id(), bridge.simulator().id());
        assert!(a.pool_buffer() == bridge.simulator().pool_buffer());
        assert!(a.instances_buffer() == bridge.simulator().instances_buffer());
        assert_eq!(3, Arc::strong_count(&a), "the bridge and two handles");
        drop(b);
        assert_eq!(2, Arc::strong_count(&a));
        assert_eq!(64, a.capacity());
    }

    /// What the bridge uploads and moves is what the shared handle reads, from one pool, and
    /// the collision pass runs on that pool (no copy for the renderer).
    #[test]
    #[ignore = "requires real GPU adapter; opt-in with HORIZON_GPU_TEST=1"]
    fn uploads_and_collision_steps_are_seen_through_the_shared_handle() {
        let Some(device) = device() else { return };
        let mut bridge = GpuPhysicsParticleBridge::new(device, 64).expect("bridge");
        let shared = bridge.shared_simulator();

        let states = falling(8);
        bridge.upload_states(&states).expect("upload");

        bridge
            .simulate_states(&states, 0.1, 10.0, Vec2::new(0.0, -10.0))
            .expect("simulate");
        let seen_by_handle = run(shared.read_instances(8)).expect("read");
        let seen_by_bridge = run(bridge.read_instances(8)).expect("read");
        assert_eq!(8, seen_by_handle.len());
        assert_eq!(seen_by_bridge.len(), seen_by_handle.len());
        for (a, b) in seen_by_bridge.iter().zip(&seen_by_handle) {
            assert_eq!(a.offset, b.offset);
            assert!(a.alive > 0.0);
            // 0.1 s at -10: speed -1, a tenth of a unit lower than it began
            assert!((a.offset.y - 39.9).abs() < 0.05, "y {}", a.offset.y);
        }

        let mut feed = PhysicsParticleFeed2D::new();
        feed.publish_static_shapes([(
            ColliderShape::rectangle(Vec2::new(-10.0, 0.0), Vec2::new(100.0, 4.0)),
            Vec2::ZERO,
        )]);
        bridge
            .simulate_feed(
                &mut feed,
                8,
                1.0 / 60.0,
                10.0,
                Vec2::new(0.0, -10.0),
                &PhysicsParticleGpuConfig::default(),
            )
            .expect("collision pass");
        let after = run(shared.read_instances(8)).expect("read");
        assert!(after.iter().all(|i| i.offset.is_finite() && i.alive > 0.0));
    }

    /// A new device gives a new simulator. The handle taken before keeps its own (old) one, the
    /// bridge and the returned handle agree, and the capacity is kept.
    #[test]
    #[ignore = "requires real GPU adapter; opt-in with HORIZON_GPU_TEST=1"]
    fn replacing_the_device_gives_a_new_simulator_and_leaves_old_handles_alone() {
        let Some(first) = device() else { return };
        let second = run(GraphicsDevice::headless()).expect("second device");
        let mut bridge = GpuPhysicsParticleBridge::new(first.clone(), 32).expect("bridge");
        assert!(bridge.device_matches(&first));
        assert!(!bridge.device_matches(&second));

        let old = bridge.shared_simulator();
        let new = bridge.replace_device(second.clone()).expect("replace");
        assert_ne!(old.id(), new.id());
        assert!(Arc::ptr_eq(&new, &bridge.shared_simulator()));
        assert!(old.device_matches(&first));
        assert!(bridge.device_matches(&second));
        assert_eq!(32, new.capacity());
        assert_eq!(
            1,
            Arc::strong_count(&old),
            "the bridge let go of the old one"
        );

        // The new pool takes states again
        bridge.upload_states(&falling(4)).expect("upload");
    }
}
