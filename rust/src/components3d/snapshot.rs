//! What a snapshot of a world holds of the 3D components and of physics.

use std::cell::RefCell;
use std::rc::Rc;

use super::*;
use crate::physics3d::{Physics3D, ShapeRegistry};
use crate::scene::{SnapshotCodecs, SnapshotError, decode_snapshot_state, encode_snapshot_state};

/// Adds the codecs of every 3D component and of [`Physics3D`].
///
/// The shapes of blocks and meshes stay out of the snapshot. The codecs keep every one they have seen, so a
/// snapshot must be restored by the same codecs that took it.
pub fn register_snapshot_codecs(codecs: &mut SnapshotCodecs) -> Result<(), SnapshotError> {
    macro_rules! components {
        ($($tag:literal: $type:ty),* $(,)?) => {
            $(codecs.component(
                concat!("horizon.", $tag, "/1"),
                encode_snapshot_state::<$type>,
                decode_snapshot_state::<$type>,
            )?;)*
        };
    }
    components!(
        "nanite-mesh-3d": Mesh3D,
        "animator-3d": Animator3D,
        "shape-overrides-3d": ShapeOverrides3D,
        "bone-attachment-3d": BoneAttachment3D,
        "foot-placement-3d": FootPlacement3D,
        "ragdoll-3d": Ragdoll3D,
        "locomotion-3d": Locomotion3D,
        "soft-motion-3d": SoftMotion3D,
        "breakable-3d": Breakable3D,
        "cut-3d": Cut3D,
        "ruin-3d": Ruin3D,
        "prototype-block-3d": PrototypeBlock3D,
        "material-3d": Material3D,
        "ground-3d": Terrain3D,
        "ground-edits-3d": TerrainEditLayer3D,
        "ground-layer-3d": TerrainLayer3D,
        "directional-light-3d": DirectionalLight3D,
        "omni-light-3d": OmniLight3D,
        "spot-light-3d": SpotLight3D,
        "world-environment-3d": Environment3D,
        "reflection-probe-3d": ReflectionProbe3D,
        "light-probe-volume-3d": LightProbeVolume3D,
        "environment-volume-3d": EnvironmentVolume3D,
        "fog-volume-3d": FogVolume3D,
        "hair-3d": Hair3D,
        "garment-3d": Garment3D,
        "outfit-3d": Outfit3D,
        "plant-field-3d": PlantField3D,
        "plant-kind-3d": PlantKind3D,
        "scatter-3d": Scatter3D,
        "growth-3d": Growth3D,
        "road-3d": Road3D,
        "terrain-hole-3d": TerrainHole3D,
        "path-mesh-3d": PathMesh3D,
        "path-part-3d": PathPart3D,
        "made-section-3d": super::sections::MadeSection3D,
        "building-part-3d": super::BuildingPart3D,
        "building-collider-3d": super::BuildingCollider3D,
        "tube-3d": Tube3D,
        "floor-plan-3d": FloorPlan3D,
        "opening-3d": Opening3D,
        "block-mesh-3d": BlockMesh3D,
        "kit-piece-3d": KitPiece3D,
        "particle-emitter-3d": ParticleEmitter3D,
        "camera-3d": Camera3D,
        "spring-arm-3d": SpringArm3D,
        "rigid-body-3d": RigidBody3D,
        "joint-3d": Joint3D,
        "character-body-3d": CharacterBody3D,
        "collider-3d": Collider3D,
        "block-collider-3d": BlockCollider3D,
        "terrain-collider-3d": TerrainCollider3D,
        "audio-source-3d": AudioSource3D,
        "audio-area-3d": AudioArea3D,
        "audio-listener-3d": AudioListener3D,
        "footsteps-3d": Footsteps3D,
        "step-sound-3d": FootstepSound3D,
        "nav-mesh-3d": NavMesh3D,
        "nav-mesh-agent-3d": NavMeshAgent3D,
        "streaming-3d": Streaming3D,
        "area-3d": Area3D,
        "landscape-3d": Landscape3D,
        "tree-stand-3d": TreeStand3D,
        "ground-cover-3d": GroundCover3D,
    );
    codecs.host_resource::<MeshShapes3D>();
    codecs.host_resource::<Rigs3D>();
    codecs.resource(
        "horizon.ragdoll-changes-3d/1",
        encode_snapshot_state::<RagdollChanges3D>,
        decode_snapshot_state::<RagdollChanges3D>,
    )?;
    codecs.resource(
        "horizon.locomotion-ends-3d/1",
        encode_snapshot_state::<LocomotionEnds3D>,
        decode_snapshot_state::<LocomotionEnds3D>,
    )?;
    codecs.resource(
        "horizon.locomotion-changes-3d/1",
        encode_snapshot_state::<LocomotionChanges3D>,
        decode_snapshot_state::<LocomotionChanges3D>,
    )?;
    // Empty between two ticks, but for what the models say, which is always the same.
    codecs.host_resource::<Locomotions3D>();
    codecs.resource("horizon.nav-meshes-3d/1", encode_snapshot_state::<NavMeshes3D>, decode_snapshot_state::<NavMeshes3D>)?;
    codecs.resource(
        "horizon.navigation-changes-3d/1",
        encode_snapshot_state::<NavigationChanges3D>,
        decode_snapshot_state::<NavigationChanges3D>,
    )?;
    codecs.resource("horizon.camera-fade-3d/1", encode_snapshot_state::<CameraFade3D>, decode_snapshot_state::<CameraFade3D>)?;
    codecs.resource("horizon.camera-aims-3d/1", encode_snapshot_state::<CameraAims3D>, decode_snapshot_state::<CameraAims3D>)?;
    // Empty between two ticks.
    codecs.host_resource::<NavMeshAgents3D>();
    codecs.host_resource::<Limbs3D>();
    codecs.host_resource::<SoftMotions3D>();
    // `pipeline3d.soft_motion` decides it, and that goes back with the scripts.
    codecs.host_resource::<super::SoftBodyMotion3D>();
    codecs.host_resource::<Ragdolls3D>();
    // Nothing but sounds depends on it.
    codecs.host_resource::<super::Steps3D>();
    // Empty between two ticks, but for what a picture still wants to show.
    codecs.host_resource::<crate::nature::Happenings>();
    codecs.host_resource::<super::GroundMasks3D>();
    codecs.host_resource::<super::PathMeshes>();
    codecs.host_resource::<super::paths::PathGeometry>();
    codecs.host_resource::<super::buildings::Buildings>();
    codecs.host_resource::<super::paths::PathCells>();
    codecs.host_resource::<super::TerrainHeights3D>();
    codecs.host_resource::<super::LookFiles3D>();
    codecs.host_resource::<super::EnvironmentPresets3D>();
    codecs.host_resource::<super::Materials3D>();
    #[cfg(feature = "scripting")]
    codecs.host_resource::<crate::scene3d::SceneLooks>();
    codecs.host_resource::<super::Garments3D>();
    // Given by an editor or a script, like the groom files.
    codecs.host_resource::<crate::scene3d::HairStyles3D>();
    // Lines a script or an editor draws, no state of the scene.
    codecs.host_resource::<crate::render3d::DebugDraw3D>();
    // Worked out from the scene. What is broken is in the components and in physics.
    codecs.host_resource::<super::Pieces3D>();
    // It grows from the fields and the ground, and nothing in a tick asks for it.
    codecs.host_resource::<super::Plants3D>();
    codecs.host_resource::<super::Growths3D>();
    // The world on disk that a host streams from. The host put it there and it doesn't change.
    #[cfg(not(target_arch = "wasm32"))]
    {
        use crate::scene3d::streaming::{Streaming3D, authored, landscape};
        codecs.host_resource::<Streaming3D>();
        codecs.host_resource::<landscape::Live>();
        codecs.host_resource::<authored::Runtime>();
        codecs.host_resource::<authored::Sections>();
        codecs.host_resource::<authored::VisibleSections>();
        codecs.host_resource::<authored::Folders>();
        codecs.host_resource::<authored::Display>();
    }
    // The engine carries them out with the next frame.
    codecs.host_resource::<crate::sound3d::SoundRequests3D>();
    // An animator that rests isn't asked in a tick, so nothing would take back an end that was undone.
    codecs.resource(
        "horizon.animation-ends-3d/1",
        encode_snapshot_state::<AnimationEnds3D>,
        decode_snapshot_state::<AnimationEnds3D>,
    )?;
    codecs.resource(
        "horizon.animation-events-3d/1",
        encode_snapshot_state::<AnimationEvents3D>,
        decode_snapshot_state::<AnimationEvents3D>,
    )?;
    let seen = Rc::new(RefCell::new(ShapeRegistry::default()));
    let known = seen.clone();
    codecs.resource(
        "horizon.physics-3d/1",
        move |physics: &Physics3D| {
            seen.borrow_mut().merge(physics.shapes());
            let mut bytes = Vec::new();
            physics.encode(&mut bytes);
            Ok(bytes)
        },
        move |bytes| {
            let mut physics = Physics3D::new();
            physics.decode(bytes, &known.borrow()).map_err(|error| error.to_string())?;
            physics.prepare_with(shapes::update, made_of);
            Ok(physics)
        },
    )?;
    Ok(())
}
