use glam::{Quat, Vec2, Vec3, Vec4};

use super::*;
use crate::assets2d::{DocumentV2, EntityLayer, Registry, SceneSpec, SpawnReport, standard_snapshot_codecs};
use crate::components2d::{Hurtbox2D, SpriteRenderer};
use crate::nature::SurfaceType;
use crate::physics3d::{Filter, Hit3D};
use crate::render3d::nanite::CollisionMesh;
use crate::scene::{EntityId, SnapshotError, Spatial, Transform3D, World};

const DT: f32 = 1.0 / 60.0;

/// One of each, and no field has its default value.
fn every_component(mut each: impl FnMut(&'static str, &mut dyn FnMut(&mut World, EntityId))) {
    macro_rules! each {
        ($($value:expr),* $(,)?) => {
            $({
                let value = $value;
                let name = std::any::type_name_of_val(&value).rsplit("::").next().unwrap();
                each(name, &mut |world, id| {
                    world.add(id, value.clone());
                });
            })*
        };
    }
    let color = |r: f32| Color::rgba(r, 0.25, 0.75, 0.5);
    each!(
        Mesh3D {
            asset: AssetPath::new("assets/models/arch.glb"),
            cast_shadows: CastShadows3D::Only,
            visible: false,
            lod_bias: -1.5,
            tint: color(0.1),
            wind: WindKind3D::Bush,
            sway: 1.5,
        },
        Breakable3D {
            chunks: 48,
            strength: 2.5,
            seed: 7,
            interior: AssetPath::new("assets/brick.png"),
            pattern: crate::blockout3d::pieces::Spread::Point,
            center: Vec3::new(0.5, 1.0, 0.0),
            repair: true,
            thickness: 0.05,
            anchored: vec![Vec3::Y],
            baked: AssetPath::new("assets/wall.chunks.glb"),
            lifetime: 12.0,
            broken: None,
        },
        Cut3D {
            shape: crate::blockout3d::pieces::RegionShape::Stroke,
            center: Vec3::new(0.5, 1.0, 0.0),
            size: Vec3::new(1.0, 2.0, 0.5),
            rotation: Vec3::new(10.0, 20.0, 30.0),
            points: vec![Vec3::Y, Vec3::X],
            jaggedness: 0.8,
            interior: AssetPath::new("assets/brick.png"),
            thickness: 0.3,
            support_width: 0.16,
            masonry: Vec3::new(0.2, 0.08, 0.2),
            masonry_origin: Vec3::new(-0.1, 0.045, 0.1),
            removed: CutRemoved3D::Rubble,
            chunks: 40,
            seed: 3,
            model: AssetPath::new("assets/wall.glb"),
            baked: AssetPath::new("ruins/Street_Wall.glb"),
        },
        Ruin3D {
            amount: 0.75,
            missing: 0.6,
            chips: 0.7,
            cracks: 0.45,
            lean: 0.3,
            rubble: 0.65,
            growth: 0.55,
            seed: 12,
            model: AssetPath::new("assets/fountain.glb"),
            baked: AssetPath::new("ruins/Square_Fountain.glb"),
        },
        PrototypeBlock3D {
            shape: BlockKind3D::CurvedStairs,
            size: Vec3::new(3.0, 2.4, 3.1),
            material: "orange".into(),
            collision: false,
            steps: 14,
            open_below: true,
            sides: 48,
            thickness: 0.15,
            opening: Vec4::new(0.5, 0.1, 1.2, 2.1),
            opening_back: Vec4::new(0.0, 1.0, 1.5, 1.0),
            opening_left: Vec4::new(0.25, 0.0, 1.0, 2.0),
            opening_right: Vec4::new(-0.25, 0.5, 0.75, 1.5),
            opening_floor: Vec4::new(0.5, 0.0, 1.0, 1.0),
            opening_ceiling: Vec4::new(-0.5, 0.25, 1.0, 1.5),
            angle: 180.0,
            radius: 0.7,
            csg: BlockCsg3D::Union,
            surface: SurfaceType::Wood,
        },
        Material3D {
            slot: "Trim".into(),
            base_color: Vec4::new(0.1, 0.2, 0.3, 0.4),
            metallic: 0.9,
            roughness: 0.35,
            material: AssetPath::new("materials/varnish.material.hor"),
            normal_strength: 0.8,
            occlusion: 0.7,
            alpha_cutout: 0.5,
            two_sided: true,
            translucency: 0.3,
            unlit: true,
            uv_scale: Vec2::new(2.0, 3.0),
            tile_size: 1.5,
            model_maps: true,
            maps: MaterialMaps3D {
                base_color: AssetPath::new("a.png"),
                normal: AssetPath::new("b.png"),
                roughness: AssetPath::new("c.png"),
                metallic: AssetPath::new("d.png"),
                occlusion: AssetPath::new("e.png"),
                height: AssetPath::new("f.png"),
                emissive: AssetPath::new("g.png"),
                orm: AssetPath::new("h.png"),
            },
            displacement: MaterialDisplacement3D { mode: Displacement3D::Parallax, depth: 0.03 },
            emission: MaterialEmission3D { color: Vec3::new(4.0, 0.5, 0.1), strength: 3.0 },
            coat: MaterialCoat3D { strength: 0.6, roughness: 0.05 },
            glass: MaterialGlass3D { opacity: 0.4, ior: 1.33 },
            detail: MaterialDetail3D { normal: AssetPath::new("i.png"), roughness: AssetPath::new("j.png"), tile_size: 0.05, strength: 0.4 },
            layer: MaterialLayer3D {
                material: AssetPath::new("materials/mud.material.hor"),
                from: LayerFrom3D::Below,
                amount: 0.3,
                sharpness: 0.2,
                mask: AssetPath::new("k.png"),
                reach: 0.25,
            },
            fabric: MaterialFabric3D { weave: Weave3D::Twill, thread: 0.001, uneven: 0.3, fuzz: 0.2, fuzz_tint: 0.1 },
            sheer: MaterialSheer3D { denier: 20.0, coverage: 0.5 },
            skin: MaterialSkin3D { depth: 0.002, oil: 0.35 },
            brushed: MaterialBrushed3D { angle: 45.0, strength: 0.5 },
            weather: MaterialWeather3D { soaks: Some(0.0) },
            wear: MaterialWear3D { amount: 0.4, tile_size: 0.8, effects: vec![WearEffect3D { amount: Some(0.3), ..Default::default() }] },
            surface: SurfaceType::Glass,
            // All 56 of them are set.
            says: (1 << 56) - 1,
        },
        Terrain3D {
            slot: "earth".into(),
            mask: AssetPath::new("mask.png"),
            size: Vec2::new(30.0, 40.0),
            center: Vec2::new(-2.0, 3.0),
            sharpness: 0.4,
            vertex_colors: true,
            heights: AssetPath::new("terrain/Island"),
            cell: 0.25,
            base_locked: true,
        },
        TerrainEditLayer3D { heights: AssetPath::new("terrain/Crater"), strength: 0.5, locked: true },
        TerrainLayer3D {
            paint: GroundPart3D::Green,
            base_color: Vec4::new(0.4, 0.3, 0.2, 1.0),
            roughness: 0.7,
            normal_strength: 0.8,
            tile_size: 3.5,
            height: 0.5,
            variation: 0.6,
            scatter: false,
            variants: 4,
            slope_min: 30.0,
            altitude_min: 80.0,
            altitude_max: 120.0,
            base_color_map: AssetPath::new("a.png"),
            normal_map: AssetPath::new("b.png"),
            orm_map: AssetPath::new("c.png"),
            height_map: AssetPath::new("d.png"),
            surface: SurfaceType::Gravel,
        },
        DirectionalLight3D { color: color(0.2), illuminance: 12_000.0, angular_size: 1.5, cast_shadows: false },
        OmniLight3D { color: color(0.3), intensity: 90.0, range: 7.0, source_radius: 0.3, cast_shadows: true },
        SpotLight3D {
            color: color(0.4),
            intensity: 95.0,
            range: 8.0,
            source_radius: 0.4,
            cast_shadows: true,
            inner_angle: 11.0,
            outer_angle: 22.0,
        },
        Environment3D {
            time_of_day: Some(18.5),
            day_length: 1_200.0,
            sky: EnvironmentSky3D {
                mode: Sky3D::Color,
                color: color(0.5),
                intensity: 0.6,
                sun_color: color(0.8),
                sun_intensity: 80_000.0,
            },
            gi: EnvironmentGi3D { mode: Gi3D::Sky, intensity: 0.9, ambient_color: color(0.6), ambient_intensity: 2_500.0 },
            fog: EnvironmentFog3D { density: 0.02, height: 2.0, falloff: 0.25, anisotropy: -0.4, color: color(0.7), shafts: 1.4 },
            exposure: EnvironmentExposure3D {
                mode: Exposure3D::Manual,
                ev100: 7.5,
                bias: -0.5,
                speed_up: 4.0,
                speed_down: 0.5,
                histogram_clip: 0.02,
            },
            bloom: EnvironmentBloom3D { intensity: 0.4, threshold: 1.2 },
            grading: EnvironmentGrading3D {
                tonemap: ToneMap3D::Agx,
                white_temperature: 4_200.0,
                white_tint: 0.15,
                lift: Vec3::new(0.01, 0.0, -0.02),
                gamma: Vec3::new(1.1, 1.0, 0.9),
                gain: Vec3::new(1.2, 1.0, 0.8),
                saturation: 0.75,
                contrast: 1.25,
                lut: AssetPath::new("warm.cube"),
                lut_intensity: 0.5,
                storm_response: 0.25,
                lut_before: None,
            },
            lod_error: Some(1.5),
            quality: Quality3D::Balanced,
            shadows: Quality3D::Performance,
            textures: Quality3D::Cinematic,
            foliage: Quality3D::Quality,
            foliage_amount: 1.5,
            ambient_occlusion: Switch3D::On,
            contact_shadows: Switch3D::On,
            ray_shadows: Switch3D::On,
            ray_local_shadows: Switch3D::On,
            ray_occlusion: Switch3D::On,
            ray_reflections: Switch3D::On,
            rtxgi: Switch3D::Off,
            upscaling: Upscaling3D::DlssQuality,
            ray_reconstruction: Switch3D::On,
            dlss_model: crate::render3d::DlssModel::M,
            ray_model: crate::render3d::RayModel::F,
            nis_sharpness: Some(0.2),
            dynamic_vibrance: Some(0.15),
            saturation_boost: Some(0.3),
            ray_distance: Some(80.0),
            ray_geometry_mib: Some(256),
            ray_cache_mib: Some(20),
            ray_history: Some(12),
            ray_scene_scale: Some(40.0),
            antialiasing: false,
            reflections: Switch3D::Off,
            triangle_budget: Some(2_000_000),
            lod_distance: Some(60.0),
        },
        ReflectionProbe3D {
            size: Vec3::new(24.0, 4.0, 16.0),
            blend: 0.5,
            refresh: ProbeRefresh3D::Always,
            priority: -3,
        },
        LightProbeVolume3D { size: Vec3::new(24.0, 4.0, 16.0), spacing: 0.5, blend: 0.75, priority: 2 },
        EnvironmentVolume3D { preset: AssetPath::new("environments/cave.environment.hor"), blend: 3.5, priority: -2, intensity: 0.75 },
        FogVolume3D { shape: FogShape3D::Sphere, size: Vec3::new(12.0, 3.0, 8.0), density: 0.2, color: color(0.9), edge_fade: 0.6 },
        Hair3D {
            groom: AssetPath::new("models/figure.groom"),
            color: color(0.3),
            tip_color: color(0.45),
            root_darkness: 0.6,
            variation: 0.15,
            gloss: 0.8,
            density: 0.7,
            length: 0.8,
            thickness: 0.09,
            tip_thickness: 0.03,
            clumping: 0.4,
            wave: 0.6,
            wave_length: 0.05,
            frizz: 0.2,
            fringe: HairRegion3D { density: 1.4, length: 0.5 },
            crown: HairRegion3D { density: 0.9, length: 0.95 },
            sides: HairRegion3D { density: 0.8, length: 0.85 },
            nape: HairRegion3D { density: 0.65, length: 0.75 },
            tail: HairRegion3D { density: 1.1, length: 1.3 },
        },
        Outfit3D { hide_covered: false },
        Garment3D { garment: AssetPath::new("clothes/jacket.garment.hor"), tint: color(0.4), denier: 40.0, wear: 0.5 },
        FootPlacement3D {
            left: "ankle_l".into(),
            right: "ankle_r".into(),
            max_offset: 0.3,
            speed: 10.0,
            slope_weight: 0.5,
            layer: 5,
        },
        Scatter3D {
            models: vec!["assets/models/rock.glb".into(), "prefabs/Log.prefab.hor".into()],
            weights: vec![0.75, 0.25],
            shape: ScatterShape3D::Along,
            target: "Valley/Brook".into(),
            area: vec![Vec3::new(1.0, 2.0, 3.0), Vec3::new(1.0, 2.0, -0.5)],
            side: ScatterSide3D::Left,
            from_edge: false,
            min_distance: -0.5,
            max_distance: 7.0,
            count: 33,
            spacing: 0.5,
            clumping: 0.25,
            scale: 1.5,
            scale_spread: 0.5,
            random_rotation: 90.0,
            random_tilt: 12.0,
            follow_slope: 0.5,
            slope_limit: 25.0,
            ground_offset: -0.25,
            max_water_depth: 0.75,
            avoid: vec!["Road".into()],
            collision: ScatterCollision3D::All,
            seed: 99,
            placed: "0123abcd".into(),
        },
        Growth3D {
            material: AssetPath::new("materials/moss.material.hor"),
            plants: vec!["assets/plants/tuft.glb".into(), "assets/plants/fern.glb".into()],
            weights: vec![0.75, 0.25],
            plant_density: 0.25,
            plant_scale: 1.5,
            amount: 0.75,
            max_height: 3.0,
            joints: 0.25,
            top_faces: 0.75,
            damp_side: 0.25,
            patch_size: 1.5,
            climbs: true,
            roots: vec![Vec3::new(1.0, 0.0, 2.0), Vec3::new(-1.0, 0.0, 2.0)],
            length: 6.0,
            draw_distance: 30.0,
            seed: 7,
            painted: "growth/Yard_House.growth#moss".into(),
        },
        PlantKind3D {
            asset: AssetPath::new("assets/plants/fern.glb"),
            density: 0.25,
            spacing: 0.4,
            weight: 0.75,
            scale: 1.5,
            scale_spread: 0.5,
            slope_limit: 25.0,
            random_tilt: 12.0,
            ground_offset: 0.02,
            slope_min: 5.0,
            patch_size: 7.0,
            patch_cover: 0.75,
            draw_distance: 45.0,
            wind: WindKind3D::Bush,
            cast_shadows: false,
            scales_with_quality: false,
            painted: "bcEBAAAAgCD".into(),
        },
        PlantField3D {
            size: Vec3::new(30.0, 5.0, 20.0),
            spacing: 0.25,
            slope_limit: 25.0,
            layer: 0b101,
            grows_on: PlantGround3D::Green,
            density: 0.5,
            blades: 200.0,
            leaf_share: 0.25,
            blade_height: 0.5,
            blade_width: 0.013,
            full_density_distance: 6.0,
            draw_distance: 60.0,
            root_color: Color { r: 0.25, g: 0.5, b: 0.0, a: 1.0 },
            tip_color: Color { r: 0.5, g: 1.0, b: 0.25, a: 1.0 },
            ground_color: 0.25,
            patch_size: 14.0,
            patch_height: 0.25,
            patch_color: 0.75,
            painted: "Y2BgYAAA".into(),
        },
        ParticleEmitter3D {
            emitting: false,
            rate: 40.0,
            burst_at_start: 12,
            bursts: 0,
            duration: 3.0,
            lifetime: 4.0,
            lifetime_spread: 0.5,
            prewarm: true,
            shape: ParticleShape3D::Disc,
            size: Vec3::new(2.0, 0.5, 2.0),
            direction: Vec3::new(1.0, 0.5, 0.0),
            spread: 90.0,
            speed: 2.0,
            speed_spread: 0.25,
            gravity: Vec3::new(0.0, -4.5, 0.0),
            drag: 0.75,
            wind: 0.5,
            turbulence: 0.25,
            turbulence_size: 3.0,
            sprite: ParticleLook3D::Smoke,
            asset: AssetPath::new("leaf.png"),
            start_size: 0.25,
            end_size: 1.5,
            size_spread: 0.5,
            stretch: 0.125,
            max_spin_speed: 45.0,
            start_color: Color { r: 0.25, g: 0.5, b: 0.0, a: 1.0 },
            end_color: Color { r: 0.5, g: 1.0, b: 0.25, a: 0.5 },
            start_emissive_strength: 8.0,
            end_emissive_strength: 1.5,
            fade_in: 0.25,
            fade_out: 0.5,
            lit: 0.5,
            blend_mode: ParticleBlend3D::Additive,
            softness: 0.75,
            collision: ParticleLands3D::Bounces,
            bounce: 0.25,
            layer: 0b110,
            space: crate::components2d::ParticleSpace::Local,
            follows_camera: true,
            max_particles: 2048,
            seed: 7,
        },
        Camera3D {
            fov: 55.0,
            near: 0.1,
            active: false,
            projection: CameraProjection3D::Orthographic,
            height: 12.0,
            focal_length: Some(85.0),
            aperture: Some(1.4),
            focus_distance: 3.5,
            bokeh_blades: 7,
            motion_blur: 0.5,
            vignette: 0.3,
            chromatic_aberration: 0.2,
            lens_dirt_intensity: 0.4,
            lens_dirt_texture: AssetPath::new("dust.png"),
        },
        SpringArm3D { length: 3.5, radius: 0.25, layer: 0b1010, return_speed: 6.0 },
        {
            let mut animator = Animator3D::new("walk");
            (animator.blend, animator.blend_weight, animator.root_motion) = ("run".into(), 0.4, true);
            (animator.speed, animator.looping, animator.playing) = (-1.5, false, false);
            animator
        },
        BoneAttachment3D { bone: "Hand.L".into() },
        RigidBody3D {
            kind: BodyKind3D::Kinematic,
            mass: Some(25.0),
            hollow: 0.4,
            velocity: Vec3::new(1.0, 2.0, 3.0),
            angular_velocity: Vec3::new(0.1, 0.2, 0.3),
            friction: Some(0.6),
            restitution: 0.1,
            linear_damping: 0.2,
            angular_damping: 0.3,
            gravity_scale: 0.5,
            wind: 0.2,
            lock_rotation: true,
            continuous: true,
        },
        Joint3D {
            kind: JointKind3D::Slider,
            to: "Frame".into(),
            anchor: Vec3::new(0.5, 0.0, 0.25),
            axis: Vec3::X,
            limited: true,
            min: -1.0,
            max: 2.0,
            motor_speed: 3.0,
            motor_force: 40.0,
            spring: 5.0,
            damping: 6.0,
            collision: true,
        },
        CharacterBody3D {
            slope_limit: 40.0,
            step_height: 0.4,
            snap_distance: 0.3,
            skin_width: 0.03,
            push_force: 50.0,
            inherit_platform: false,
            velocity: Vec3::new(0.0, -1.0, 0.5),
        },
        Collider3D {
            shape: ColliderShape3D::Capsule,
            size: Vec3::new(1.0, 2.0, 3.0),
            radius: 0.3,
            height: 1.8,
            offset: Vec3::new(0.0, 0.9, 0.0),
            sensor: true,
            enabled: false,
            layer: 1 << 31,
            mask: 0b101,
            surface: SurfaceType::Cloth,
            // No field of a document.
            geometry: None,
        },
        AudioSource3D {
            clip: AssetPath::new("assets/audio/fountain.ogg"),
            bus: AudioBus3D::Music,
            volume: 0.8,
            pitch: 1.1,
            looping: true,
            autoplay: true,
            spatialize: false,
            min_distance: 2.0,
            max_distance: 24.0,
            rolloff: AudioRolloff3D::Logarithmic,
            fade_in: 0.5,
            cone_angle: 90.0,
            occlusion: 0.4,
            reverb: 0.2,
        },
        AudioArea3D {
            shape: AudioAreaShape3D::Sphere,
            size: Vec3::new(8.0, 4.0, 10.0),
            sound: AssetPath::new("assets/audio/harbor.ogg"),
            volume: 0.6,
            fade: 2.5,
            looping: false,
            bus: AudioBus3D::Music,
            reverb: AudioAreaReverb3D { preset: AudioReverbPreset3D::Hall, wet: 0.5, decay: 1.75 },
        },
        AudioListener3D { active: false },
        Streaming3D { distance: 640.0 },
        Landscape3D {
            biome: AssetPath::new("prefabs/forest.prefab.hor"),
            seed: 4831,
            size: 8192.0,
            tree_density: 300.0,
            bush_density: 20.0,
            edits: AssetPath::new("landscape/Valley"),
        },
        TreeStand3D { habitat: StandHabitat3D::Bank },
        GroundCover3D { kind: CoverKind3D::SmallFern, moisture: 0.8 },
        Area3D { scene: AssetPath::new("scenes/Harbor.scene.hor") },
        Footsteps3D {
            audio: AssetPath::new("assets/audio/step.wav"),
            volume: 0.5,
            full_speed: 7.0,
            variation: 0.1,
            stride: 1.2,
            landing: 0.0,
            max_distance: 30.0,
            layer: 0b11,
        },
        FootstepSound3D { surface: SurfaceType::Gravel, audio: AssetPath::new("assets/audio/gravel.wav") },
        {
            let mut ragdoll = Ragdoll3D::default();
            (ragdoll.active, ragdoll.fade, ragdoll.mass) = (true, 0.7, 82.0);
            (ragdoll.up_from_back, ragdoll.up_from_front) = ("up".into(), "up_too".into());
            (ragdoll.motor_strength, ragdoll.friction, ragdoll.brace_strength) = (0.25, 0.9, 0.35);
            (ragdoll.settle_strength, ragdoll.settle_time, ragdoll.damping, ragdoll.max_angular_velocity) = (0.6, 0.9, 1.5, 7.0);
            (ragdoll.buckle_strength, ragdoll.layer, ragdoll.mask) = (0.45, 0b100, 0b1011);
            ragdoll
        },
        {
            let mut walks = Locomotion3D::default();
            for (at, clip) in [
                &mut walks.idle_clip, &mut walks.walk_clip, &mut walks.run_clip, &mut walks.sprint_clip, &mut walks.walk_back_clip, &mut walks.step_left_clip,
                &mut walks.step_right_clip, &mut walks.crouch_clip, &mut walks.crouch_walk_clip, &mut walks.jump_clip, &mut walks.fall_clip,
            ].into_iter().enumerate() {
                *clip = format!("clip {at}");
            }
            (walks.walk_speed, walks.run_speed, walks.acceleration) = (1.2, 5.0, 8.0);
            (walks.turn_speed, walks.balance, walks.can_trip, walks.crouching) = (270.0, 0.7, true, true);
            walks
        },
        {
            let mut soft = SoftMotion3D::default();
            (soft.amount, soft.follow, soft.breathing, soft.breaths) = (0.8, 1.2, 0.5, 13.0);
            (soft.weight_shift, soft.tension, soft.build) = (0.6, 0.3, SoftBuild3D::Older);
            let region = SoftRegion3D { amount: 1.5, stiffness: Some(4.5), damping: Some(0.6), limit: Some(0.02), mass: Some(0.8), gravity: 0.5, cover: 0.25, left: 0.9, right: 1.1 };
            for (at, own) in [&mut soft.chest, &mut soft.belly, &mut soft.buttocks, &mut soft.thighs, &mut soft.calves, &mut soft.arms, &mut soft.cheeks, &mut soft.neck].into_iter().enumerate() {
                *own = SoftRegion3D { amount: 1.5 + at as f32 / 16.0, ..region };
            }
            soft
        },
        NavMesh3D {
            size: Vec3::new(30.0, 8.0, 20.0),
            radius: 0.6,
            height: 2.1,
            step_height: 0.2,
            slope_limit: 38.0,
            wade_depth: 0.4,
            layer: 0b101,
        },
        {
            let mut walker = NavMeshAgent3D::default();
            (walker.speed, walker.acceleration, walker.turn_speed) = (2.5, 6.0, 360.0);
            walker.avoidance = false;
            walker
        },
        Water3D {
            size: Vec3::new(30.0, 4.0, 20.0),
            shape: WaterShape3D::Disc,
            waves: 0.5,
            visibility: 2.0,
            color: Color::rgba(0.1, 0.2, 0.3, 0.5),
            foam: 0.25,
        },
        Path3D {
            points: vec![Vec3::new(0.0, 4.0, 0.0), Vec3::new(12.0, 3.6, 5.0), Vec3::new(30.5, 3.0, 2.0)],
            widths: vec![4.0, 2.5],
            width: 5.0,
            closed: true,
            corners: PathCorners3D::Sharp,
        },
        River3D {
            depth: 0.8,
            speed: 1.2,
            turbulence: 2.5,
            rise: 0.4,
            visibility: 2.0,
            color: Color::rgba(0.1, 0.2, 0.3, 0.5),
            foam: 0.25,
            carves_terrain: false,
            bank_width: 3.5,
        },
        Road3D {
            shoulder: 2.5,
            terrain_layer: "gravel".into(),
            shapes_terrain: false,
            follows_terrain: false,
            slope_limit: 12.0,
            surface: AssetPath::new("materials/asphalt.material.hor"),
            surface_length: 2.5,
            junction_surface: AssetPath::new("materials/junction.material.hor"),
            corner_radius: 3.0,
        },
        TerrainHole3D { shape: HoleShape3D::Disc, size: Vec2::new(3.0, 5.0) },
        PathMesh3D {
            model: AssetPath::new("models/fence.glb"),
            side: PathSide3D::Both,
            edge_distance: 0.8,
            spacing: 4.0,
            ground_offset: -0.1,
            follow_slope: false,
            collision: false,
            fit: PathMeshFit3D::Bend,
            start_model: AssetPath::new("models/start.glb"),
            end_model: AssetPath::new("models/end.glb"),
            at_points: AssetPath::new("models/pole.glb"),
        },
        Tube3D {
            radius: 0.02,
            sag: 0.04,
            count: 3,
            spacing: 0.4,
            height: 7.5,
            follows_terrain: true,
            bend_radius: 0.15,
            sides: 8,
            material: AssetPath::new("materials/rubber.material.hor"),
            collision: false,
        },
        FloorPlan3D {
            height: 2.75,
            thickness: 0.3,
            floors: 2,
            inner_walls: vec![Vec4::new(0.0, 0.0, 4.0, 0.0), Vec4::new(4.0, 0.0, 4.0, 3.5)],
            roof: RoofShape3D::Gable,
            roof_pitch: 40.0,
            roof_overhang: 0.5,
            roof_thickness: 0.16,
            outer_material: AssetPath::new("materials/brick.material.hor"),
            inner_material: AssetPath::new("materials/plaster.material.hor"),
            floor_material: AssetPath::new("materials/boards.material.hor"),
            roof_material: AssetPath::new("materials/tiles.material.hor"),
            roof_trim_material: AssetPath::new("materials/fascia.material.hor"),
            collision: false,
        },
        Opening3D { wall: 3, along: 2.5, size: Vec2::new(1.2, 1.0), sill: 0.9, floor: 1, model: AssetPath::new("models/window.glb") },
        BlockMesh3D {
            mesh: AssetPath::new("blocks/Bay.block"),
            materials: vec!["materials/brick.material.hor".into(), "materials/tiles.material.hor".into()],
            collision: false,
        },
        KitPiece3D { size: Vec3::new(4.0, 2.75, 0.5), sides: vec!["wall".into(), "wall".into(), "floor".into()] },
    );
}

/// The state of every component, by the entity that has it.
fn state(world: &World) -> Vec<(String, String)> {
    let mut out = Vec::new();
    macro_rules! add {
        ($id:ident, $entity:ident; $($type:ty),*) => {
            $(for c in $entity.component_infos().filter_map(|i| world.component::<$type>(i.id)) {
                out.push(($entity.name.clone(), format!("{c:?}")));
            })*
        };
    }
    for (_id, entity) in world.iter() {
        add!(_id, entity; Mesh3D, Animator3D, FootPlacement3D, BoneAttachment3D, PrototypeBlock3D, Material3D, Terrain3D,
            TerrainEditLayer3D, TerrainLayer3D, DirectionalLight3D, OmniLight3D, SpotLight3D,
            Environment3D, ReflectionProbe3D, LightProbeVolume3D, EnvironmentVolume3D, FogVolume3D, Hair3D, Garment3D, Outfit3D, PlantField3D, PlantKind3D, ParticleEmitter3D, Camera3D, SpringArm3D, RigidBody3D,
            Joint3D, CharacterBody3D, Collider3D, TerrainCollider3D,
            BlockCollider3D, AudioSource3D, AudioArea3D, AudioListener3D, Footsteps3D, FootstepSound3D, Ragdoll3D, Locomotion3D, SoftMotion3D, Water3D, Path3D, River3D, Road3D, TerrainHole3D, PathMesh3D, Tube3D, FloorPlan3D, Opening3D, BlockMesh3D, KitPiece3D, Scatter3D, Growth3D, NavMesh3D, NavMeshAgent3D, Streaming3D, Landscape3D, TreeStand3D, GroundCover3D, Area3D);
    }
    out
}

/// A document can have an area with `scenes/Harbor.scene.hor`, which has nothing in it.
fn read(document: &str) -> SceneSpec {
    let load = |_: &str, name: &str| match name {
        "scenes/Harbor.scene.hor" => Ok((name.to_owned(), DocumentV2::parse("scene 3d")?)),
        _ => Err(format!("no {name}")),
    };
    DocumentV2::parse(document).unwrap().scene("", load).unwrap()
}

fn load(document: &str) -> (World, SpawnReport) {
    let mut world = World::new();
    let report = read(document).apply(&mut world, &Registry::standard());
    (world, report)
}

fn save(world: &World) -> String {
    let saved = SceneSpec::capture(world, &Registry::standard(), "", "");
    assert_eq!(saved.skipped_components, 0);
    saved.spec.to_document().unwrap().serialize_v2()
}

fn physics(world: &World) -> &Physics3D {
    world.resources.get().expect("physics")
}

fn below(world: &World, x: f32, z: f32) -> Option<Hit3D> {
    physics(world).raycast(Vec3::new(x, 50.0, z), -Vec3::Y, 100.0, Filter::default())
}

fn place_at(world: &mut World, id: EntityId, position: Vec3) {
    world.set_spatial(id, Spatial::D3(Transform3D::at(position)));
}

/// A floor of `n` by `n` squares.
fn grid(n: u32) -> CollisionMesh {
    let at = |i: u32| i as f32 * 20.0 / n as f32 - 10.0;
    let corners = (0..=n).flat_map(|z| (0..=n).map(move |x| (x, z)));
    let corner = |x: u32, z: u32| z * (n + 1) + x;
    let squares = (0..n).flat_map(|z| (0..n).map(move |x| (x, z)));
    CollisionMesh {
        positions: corners.map(|(x, z)| [at(x), 0.0, at(z)]).collect(),
        indices: squares
            .flat_map(|(x, z)| {
                let (a, b, c, d) = (corner(x, z), corner(x + 1, z), corner(x, z + 1), corner(x + 1, z + 1));
                [[a, c, b], [b, c, d]]
            })
            .collect(),
        ..Default::default()
    }
}

#[test]
fn an_entity_keeps_when_it_is_loaded() {
    use crate::assets2d::Loading;
    let document = "scene 3d\nentity Gate { loading: always, entity Lamp { loading: near } }\nentity Rock { loading: auto }";
    let (world, report) = load(document);
    assert!(report.unknown_properties.is_empty(), "{:?}", report.unknown_properties);
    let saved = save(&world);
    assert_eq!(saved.matches("loading:").count(), 2, "{saved}");
    let scene = read(&saved);
    let of = |name: &str| scene.entities.iter().find(|entity| entity.name == name).unwrap();
    assert_eq!((of("Gate").loading, of("Gate").children[0].loading, of("Rock").loading), (Loading::Always, Loading::Near, Loading::Auto));
}

#[test]
fn a_wrong_loading_is_refused_and_2d_does_not_know_it() {
    let error = SceneSpec::parse("scene 3d\nentity Gate { loading: later }").unwrap_err();
    assert!(error.to_string().contains("entity 'Gate': loading must be auto, always or near"), "{error}");
    let (_, report) = load("scene 2d\nentity Gate { loading: always }");
    assert!(report.unknown_properties.iter().any(|name| name.contains("loading")), "{:?}", report.unknown_properties);
}

#[test]
fn every_3d_component_round_trips_through_a_document() {
    use crate::nature::Weather;
    let mut world = World::new();
    let mut names = Vec::new();
    every_component(|name, add| {
        let id = world.spawn(name);
        place_at(&mut world, id, Vec3::X);
        add(&mut world, id);
        if name == "Environment3D" {
            // Its groups for wind and weather are kept beside it.
            world.add(
                id,
                Weather {
                    wind: 0.25,
                    wind_direction: 40.0,
                    gusts: 0.5,
                    rain: 0.75,
                    snow: 0.125,
                    clouds: 0.5,
                    temperature: 3.0,
                    fog: 0.25,
                    thunder: 0.5,
                    dry_time: 90.0,
                    volume: 0.75,
                },
            );
        }
        names.push(name);
    });
    let registry = Registry::standard();
    // Nothing that ends in 3D is left out above.
    let listed = registry.components().into_iter().map(|info| info.short_name).filter(|name| name.ends_with("3D"));
    let mut listed: Vec<_> = listed.collect();
    listed.sort();
    names.sort();
    assert_eq!(listed, names);

    let text = save(&world);
    let (again, report) = load(&text);
    assert!(report.is_clean(), "{report:?}\n{text}");
    assert_eq!(state(&again), state(&world), "{text}");
    assert_eq!(save(&again), text);
    // None was missed by having its default value.
    for name in names {
        let (fresh, _) = load(&format!("scene 3d entity {name} {{ {name} c {{}} }}"));
        let fields = |world: &World| registry.read_component(world, world.find(name).unwrap(), name).unwrap();
        for (default, ours) in fields(&fresh).iter().zip(&fields(&world)) {
            assert_ne!(default, ours, "{name}");
        }
    }
}

/// A document has an object for each group, and wind and weather are two of them, whatever keeps them in the engine.
#[test]
fn an_environment_has_its_fields_in_groups() {
    use crate::nature::Weather;
    let registry = Registry::standard();
    let sky = |world: &World| world.find("Sky").unwrap();
    let (mut world, report) = load(
        "scene 3d entity Sky { Environment3D around { fog: { density: 0.25, height: 3 }, wind: { direction: 90deg }, weather: { rain: 0.5 }, quality: balanced } }",
    );
    assert!(report.is_clean(), "{report:?}");
    let id = sky(&world);
    let environment = world.get::<Environment3D>(id).unwrap();
    assert_eq!((environment.fog.density, environment.fog.height, environment.fog.falloff), (0.25, 3.0, 0.1));
    let weather = world.get::<Weather>(id).unwrap();
    assert_eq!((weather.wind_direction, weather.rain, weather.gusts), (90.0, 0.5, 1.0));
    let text = save(&world);
    let tight = text.replace(char::is_whitespace, "");
    for written in ["fog:{density:0.25,", "wind:{strength:0,direction:90deg,", "exposure:{mode:auto,", "quality:balanced"] {
        assert!(tight.contains(written), "{written}: {text}");
    }
    assert!(!tight.contains("Weather"), "{text}");
    let (again, report) = load(&text);
    assert!(report.is_clean(), "{report:?}");
    assert_eq!(state(&again), state(&world));

    // By its whole name and as a group, and both halves are on or off together.
    let value = |fields: &str| crate::assets2d::parse_fields(fields).unwrap().remove(0).1;
    registry.set_property(&mut world, id, "Environment3D", "fog.density", &value("a: 0.5")).unwrap();
    registry.set_property(&mut world, id, "Environment3D", "weather", &value("a: { snow: 0.75, clouds: 1 }")).unwrap();
    registry.set_property(&mut world, id, "Environment3D", "Enabled", &value("a: false")).unwrap();
    let weather = world.get::<Weather>(id).unwrap();
    assert_eq!((weather.rain, weather.snow, weather.clouds), (0.5, 0.75, 1.0));
    let is_on = |world: &World| world.entity(id).unwrap().enabled_components::<Weather>().next().is_some();
    assert_eq!((world.get::<Environment3D>(id).unwrap().fog.density, is_on(&world)), (0.5, false));
    registry.set_property(&mut world, id, "Environment3D", "Enabled", &value("a: true")).unwrap();
    assert!(is_on(&world));
    assert!(registry.set_property(&mut world, id, "Environment3D", "fog.thickness", &value("a: 1")).unwrap_err().contains("fog.thickness"));

    // Without a word about it there is no weather, and it still has its values.
    let (mut calm, _) = load("scene 3d entity Sky { Environment3D around {} }");
    let id = sky(&calm);
    assert!(calm.get::<Weather>(id).is_none());
    let known = registry.read_component(&calm, id, "Environment3D").unwrap();
    assert!(known.iter().any(|(name, value)| name == "weather.temperature" && value.as_f64() == Some(15.0)));
    let before = registry.remember(&calm, id);
    assert!(registry.is_as_remembered(&calm, id, &before));
    registry.set_property(&mut calm, id, "Environment3D", "wind.strength", &value("a: 1")).unwrap();
    assert_eq!(calm.get::<Weather>(id).unwrap().wind, 1.0);
    assert!(!registry.is_as_remembered(&calm, id, &before));
}

#[test]
fn ambient_light_keeps_its_intensity_and_has_one_without_being_told() {
    for (written, lux) in [("", 10_000.0), ("ambient_intensity: 350", 350.0), ("ambient_intensity: 0", 0.0)] {
        let document = format!("scene 3d entity Sky {{ Environment3D world {{ gi: {{ ambient_color: 0xffffff, {written} }} }} }}");
        let (world, report) = load(&document);
        assert!(report.is_clean(), "{report:?}");
        let light = |world: &World| world.get::<Environment3D>(world.find("Sky").unwrap()).unwrap().gi.ambient_intensity;
        assert_eq!(light(&world), lux, "{written}");
        let (again, report) = load(&save(&world));
        assert!(report.is_clean(), "{report:?}");
        assert_eq!(light(&again), lux, "{written}");
    }
}

#[test]
fn the_white_point_is_kept_and_is_daylight_without_being_told() {
    for (written, white) in [
        ("", (6500.0, 0.0)),
        ("white_temperature: 3200", (3200.0, 0.0)),
        ("white_temperature: 7500, white_tint: -0.25", (7500.0, -0.25)),
    ] {
        let (world, report) = load(&format!("scene 3d entity Sky {{ Environment3D world {{ grading: {{ {written} }} }} }}"));
        assert!(report.is_clean(), "{report:?}");
        let point = |world: &World| {
            let sky = world.get::<Environment3D>(world.find("Sky").unwrap()).unwrap();
            (sky.grading.white_temperature, sky.grading.white_tint)
        };
        assert_eq!(point(&world), white, "{written}");
        let (again, report) = load(&save(&world));
        assert!(report.is_clean(), "{report:?}");
        assert_eq!(point(&again), white, "{written}");
    }
}

#[test]
fn the_exposure_of_a_camera_is_kept_and_is_for_full_sun_without_being_told() {
    for (written, ev100) in [("", 15.0), ("mode: manual, ev100: 6.5", 6.5), ("ev100: -2", -2.0)] {
        let (world, report) = load(&format!("scene 3d entity Sky {{ Environment3D world {{ exposure: {{ {written} }} }} }}"));
        assert!(report.is_clean(), "{report:?}");
        let exposure = |world: &World| world.get::<Environment3D>(world.find("Sky").unwrap()).unwrap().exposure.ev100;
        assert_eq!(exposure(&world), ev100, "{written}");
        let (again, report) = load(&save(&world));
        assert!(report.is_clean(), "{report:?}");
        assert_eq!(exposure(&again), ev100, "{written}");
    }
}

/// Part of the round trip: what a set of layers looks like in a document.
#[test]
fn sets_of_layers_round_trip_as_a_list_or_as_all() {
    for (written, bits, saved) in [
        ("all", u32::MAX, "mask:all"),
        ("4294967295", u32::MAX, "mask:all"),
        // The number is the bits, so this is layer 3 alone.
        ("4", 0b100, "mask:[3]"),
        ("[3]", 0b100, "mask:[3]"),
        ("[32]", 1 << 31, "mask:[32]"),
        ("[]", 0, "mask:[]"),
        ("[2, 1, 2]", 0b11, "mask:[1,2]"),
    ] {
        let (world, report) = load(&format!("scene 3d entity Crate {{ Collider3D hull {{ mask: {written} }} }}"));
        assert!(report.is_clean(), "{written}: {report:?}");
        let mask = |world: &World| world.get::<Collider3D>(world.find("Crate").unwrap()).unwrap().mask;
        assert_eq!(mask(&world), bits, "{written}");
        let text = save(&world);
        let tight = text.replace(char::is_whitespace, "").replace('"', "");
        assert!(tight.contains(saved), "{written}: {text}");
        let (again, report) = load(&text);
        assert!(report.is_clean(), "{report:?}");
        assert_eq!(mask(&again), bits, "{text}");
        assert_eq!(save(&again), text);
    }
}

#[test]
fn documents_use_the_names_of_the_plan() {
    let (world, report) = load(
        r#"scene 3d
entity Environment {
  Environment3D world { ambient_occlusion: off, sky: { mode: atmosphere }, gi: { mode: probes }, exposure: { mode: auto }, bloom: { threshold: 1.0 }, grading: { tonemap: agx } },
}
entity Stairs {
  PrototypeBlock3D block { shape: linear_stairs, size: (3, 2.4, 4.2), steps: 14, material: "orange" },
}
entity Statue {
  Material3D bronze { slot: "Armour", base_color: 0xb08050, metallic: 1, maps: { normal: "assets/textures/bronze_n.png" } },
  Collider3D hull { shape: mesh, layer: 3, mask: [1, 3] },
}
entity Fountain {
  AudioSource3D water { audio: "assets/audio/fountain.ogg", loop: true, volume: 0.8, min_distance: 2 },
}"#,
    );
    assert!(report.is_clean(), "{report:?}");
    let find = |name: &str| world.find(name).unwrap();
    let environment = world.get::<Environment3D>(find("Environment")).unwrap();
    assert_eq!((environment.gi.mode, environment.grading.tonemap), (Gi3D::Probes, ToneMap3D::Agx));
    assert_eq!((environment.ambient_occlusion, environment.reflections), (Switch3D::Off, Switch3D::Auto));
    let block = world.get::<PrototypeBlock3D>(find("Stairs")).unwrap();
    assert_eq!((block.shape, block.steps), (BlockKind3D::LinearStairs, 14));
    let bronze = world.get::<Material3D>(find("Statue")).unwrap();
    assert_eq!(bronze.base_color, Vec4::new(176.0, 128.0, 80.0, 255.0) / 255.0);
    let hull = world.get::<Collider3D>(find("Statue")).unwrap();
    assert_eq!((hull.shape, hull.layer, hull.mask), (ColliderShape3D::Mesh, 0b11, 0b101));
    let water = world.get::<AudioSource3D>(find("Fountain")).unwrap();
    assert_eq!((water.clip.as_str(), water.looping), ("assets/audio/fountain.ogg", true));

    // Bits come back as a list, and mean the same when they are read again.
    let text = save(&world);
    let tight = text.replace(char::is_whitespace, "");
    assert!(tight.contains("layer:[1,2]") && tight.contains("mask:[1,3]"), "{text}");
    let (again, report) = load(&text);
    assert!(report.is_clean(), "{report:?}");
    assert_eq!(state(&again), state(&world));
}

/// Whatever a saved scene says of a material counts more than its file, so it must not say what nobody has set.
#[test]
fn a_saved_scene_says_of_a_material_only_what_is_its_own() {
    let own = "scene 3d entity Coat { Material3D wool { material: \"materials/wool.material.hor\", roughness: 0.4, metallic: 0 } }";
    let (mut world, report) = load(own);
    assert!(report.is_clean(), "{report:?}");
    let coat = world.find("Coat").unwrap();
    // Code that sets a field doesn't note it.
    world.get_mut::<Material3D>(coat).unwrap().occlusion = 0.5;
    let text = save(&world);
    for (field, is_there) in [("material:", true), ("roughness:", true), ("metallic:", true), ("occlusion:", true), ("base_color:", false), ("fabric:", false)] {
        assert_eq!(text.contains(field), is_there, "{field} in {text}");
    }
    assert_eq!(state(&load(&save(&load(&text).0)).0), state(&load(&text).0));
}

#[test]
fn a_wrong_layer_is_reported_with_its_entity_and_field() {
    for (wrong, message) in [
        ("mask: [0]", "layer 0 doesn't exist"),
        ("mask: [1, 33]", "layer 33 doesn't exist"),
        ("mask: [1.5]", "layer 1.5 doesn't exist"),
        ("mask: [actors]", "no layer names"),
        ("mask: [all]", "no layer names"),
        ("mask: actors", "no layer names"),
        ("mask: -1", "isn't a valid layer mask"),
    ] {
        let (world, report) = load(&format!("scene 3d entity Crate {{ Collider3D hull {{ {wrong} }} }}"));
        let [(entity, field, found)] = &report.failures[..] else { panic!("{wrong}: {report:?}") };
        assert_eq!((entity.as_str(), field.as_str()), ("Crate", "Horizon.Physics.Collider3D.mask"));
        assert!(found.contains(message), "{found}");
        // The field keeps its default.
        assert_eq!(world.get::<Collider3D>(world.find("Crate").unwrap()).unwrap().mask, u32::MAX);
    }
}

/// Entities, 2D and 3D components all take the names of `project.hor`, and none of them turns a wrong one into 0.
#[test]
fn layers_are_written_by_name() {
    let mut registry = Registry::standard();
    registry.set_layers(["world", "actors", "camera_blockers"].map(String::from));
    let load = |document: &str| {
        let mut world = World::new();
        let report = read(document).apply(&mut world, &registry);
        (world, report)
    };
    let (world, report) = load(
        r#"scene 3d
        entity Wall { Collider3D hull { layer: camera_blockers, mask: [actors, 1] } }
        entity Hero { layer: actors,  Collider3D hull { layer: [world, actors], mask: all } }"#,
    );
    assert!(report.is_clean(), "{report:?}");
    let collider = |name: &str| world.get::<Collider3D>(world.find(name).unwrap()).unwrap();
    assert_eq!((collider("Wall").layer, collider("Wall").mask), (0b100, 0b11));
    assert_eq!((collider("Hero").layer, collider("Hero").mask), (0b11, u32::MAX));
    let layer = |world: &World, name: &str| {
        world.get::<EntityLayer>(world.find(name).unwrap()).map_or(0, |layer| layer.0)
    };
    assert_eq!((layer(&world, "Wall"), layer(&world, "Hero")), (0, 2));

    let (world, report) = load(
        "scene 2d
        entity Coin { layer: actors,  Sprite2D sprite {} }
        entity Sign { layer: actors,  Sprite2D sprite { sorting_layer: camera_blockers } }
        entity Hurt { Hurtbox2D box { layer: actors, mask: [world, camera_blockers] } }",
    );
    assert!(report.is_clean(), "{report:?}");
    let sprite = |name: &str| world.get::<SpriteRenderer>(world.find(name).unwrap()).unwrap().layer;
    assert_eq!((sprite("Coin"), sprite("Sign")), (2, 3));
    let hurt = world.get::<Hurtbox2D>(world.find("Hurt").unwrap()).unwrap();
    assert_eq!((hurt.bounds.layer, hurt.bounds.mask), (0b10, 0b101));

    for (wrong, field) in [
        ("layer: actor", "layer"),
        ("Collider3D hull { mask: [world, actor] }", "Horizon.Physics.Collider3D.mask"),
        ("Sprite2D sprite { sorting_layer: actor }", "sorting_layer"),
        ("Hurtbox2D box { mask: actor }", "mask"),
    ] {
        let (_, report) = load(&format!("scene 3d entity Crate {{ {wrong} }}"));
        let [(entity, found, message)] = &report.failures[..] else { panic!("{wrong}: {report:?}") };
        assert!(entity == "Crate" && found.ends_with(field), "{found}");
        assert!(message.contains("'actor'") && message.contains("world, actors, camera_blockers"), "{message}");
    }

    // An editor sets one property at a time.
    let mut world = World::new();
    let id = world.spawn("Late");
    world.add(id, Collider3D::default());
    let set = |world: &mut World, name: &str| {
        registry.set_property(world, id, "Collider3D", "mask", &horizon_hidl::Value::String(name.into()))
    };
    assert!(set(&mut world, "actors").is_ok());
    assert_eq!(world.get::<Collider3D>(id).unwrap().mask, 0b10);
    assert!(set(&mut world, "actor").is_err());
}

#[test]
fn a_3d_component_gives_its_entity_a_3d_pose() {
    every_component(|name, add| {
        // Added by code, at the first tick.
        let mut world = World::new();
        let id = world.spawn(name);
        add(&mut world, id);
        world.initialize_all();
        assert_eq!(world.entity(id).unwrap().transform3d(), Some(&Transform3D::default()), "{name}");
        // From a document, at once, even one for 2D.
        for scene in ["scene 2d", "scene 3d"] {
            let (world, report) = load(&format!("{scene} entity A {{ {name} c {{}} }}"));
            assert!(report.is_clean(), "{report:?}");
            assert!(world.entity(world.find("A").unwrap()).unwrap().transform3d().is_some(), "{name}");
        }
    });
}

#[test]
fn a_block_keeps_its_collider_up_to_date() {
    let mut world = World::new();
    let id = world.spawn("Tower");
    place_at(&mut world, id, Vec3::ZERO);
    let block = world.add(id, PrototypeBlock3D { size: Vec3::new(1.0, 4.0, 1.0), ..Default::default() }).unwrap();
    world.fixed_update(DT);
    let top = |world: &World| below(world, 0.0, 0.0).map(|hit| hit.point.y);
    assert_eq!(top(&world), Some(2.0));
    // Dragging its size leaves no old shapes behind.
    for i in 1..20 {
        world.component_mut::<PrototypeBlock3D>(block).unwrap().size.y = 4.0 + i as f32;
        world.fixed_update(DT);
        assert_eq!(top(&world), Some(2.0 + i as f32 * 0.5));
    }
    assert_eq!(physics(&world).shapes().len(), 1);
    // The one beside it is as tall, so they share a shape.
    let other = world.spawn("Other");
    place_at(&mut world, other, Vec3::X * 5.0);
    let copy = world.component::<PrototypeBlock3D>(block).unwrap().clone();
    world.add(other, copy);
    world.fixed_update(DT);
    assert_eq!((below(&world, 5.0, 0.0).unwrap().entity, physics(&world).shapes().len()), (other, 1));

    let gone = |world: &mut World| {
        world.fixed_update(DT);
        world.get::<BlockCollider3D>(id).is_none() && top(world).is_none()
    };
    world.component_mut::<PrototypeBlock3D>(block).unwrap().collision = false;
    assert!(gone(&mut world));
    let edit = world.component_mut::<PrototypeBlock3D>(block).unwrap();
    (edit.collision, edit.csg) = (true, BlockCsg3D::Subtract);
    assert!(gone(&mut world));
    world.component_mut::<PrototypeBlock3D>(block).unwrap().csg = BlockCsg3D::None;
    assert!(!gone(&mut world));
    world.set_enabled(block, false);
    assert!(gone(&mut world));
    world.set_enabled(block, true);
    assert!(!gone(&mut world));
    // Also when it was the only block there is.
    world.destroy(other);
    world.remove(block);
    assert!(gone(&mut world));
}

#[test]
fn a_block_that_cannot_be_built_is_reported_once() {
    let (mut world, _) = load("scene 3d entity Tube { PrototypeBlock3D b { shape: hollow_room, thickness: 3 } }");
    for _ in 0..3 {
        world.fixed_update(DT);
    }
    let problems = world.resources.get_mut::<Physics3D>().unwrap().take_problems();
    assert_eq!(problems.len(), 1);
    assert!(problems[0].message.starts_with("The block 'Tube' has no collider: walls of 3 m"), "{problems:?}");
}

/// A wall across the Z axis, with a door in the middle, a lintel over it and a pillar at the side.
const WALL: &str = "scene 3d
entity Wall {
  position: (10, 0, 0),
  PrototypeBlock3D b { size: (8, 4, 1) },
  entity Door { position: (0, -1, 0), PrototypeBlock3D b { size: (2, 2, 2), csg: subtract } },
  entity Pillar { position: (3, 0, 1), PrototypeBlock3D b { size: (1, 4, 2), csg: union } },
  entity Curtain { position: (-3, 0, 1), PrototypeBlock3D b { size: (1, 4, 2), csg: union, collision: false } },
  entity Lamp { position: (0, 6, 0), PrototypeBlock3D b {} },
}";

/// How far into the wall a ray along Z comes.
fn into_wall(world: &World, x: f32, y: f32) -> Option<(f32, EntityId)> {
    let hit = physics(world).raycast(Vec3::new(10.0 + x, y, 10.0), -Vec3::Z, 20.0, Filter::default())?;
    Some(((hit.point.z * 1000.0).round() / 1000.0, hit.entity))
}

#[test]
fn a_cut_block_collides_with_what_is_left() {
    let (mut world, report) = load(WALL);
    assert!(report.is_clean(), "{report:?}");
    world.fixed_update(DT);
    let [wall, door, lamp] = ["Wall", "Door", "Lamp"].map(|name| world.find(name).unwrap());
    assert_eq!(into_wall(&world, 0.0, -1.0), None, "the door is open");
    assert_eq!(into_wall(&world, 0.0, 1.0), Some((0.5, wall)), "over the door");
    assert_eq!(into_wall(&world, 3.0, 0.0), Some((2.0, wall)), "the pillar belongs to the wall");
    assert_eq!(into_wall(&world, -3.0, 0.0), Some((0.5, wall)), "nothing collides with the curtain");
    assert_eq!(into_wall(&world, 0.0, 6.0), Some((0.5, lamp)), "a child that is no part");
    let colliders = world.iter().filter(|(id, _)| world.get::<BlockCollider3D>(*id).is_some()).count();
    assert_eq!((colliders, physics(&world).shapes().len()), (2, 2));

    // The mesh to draw has the curtain too.
    let tree = block_tree(&world, wall).unwrap();
    assert_eq!(tree.parts.iter().map(|part| part.name.as_str()).collect::<Vec<_>>(), ["Door", "Pillar", "Curtain"]);
    assert_eq!(
        (tree.slot.as_str(), block_tree(&world, door), block_tree(&world, lamp).unwrap().parts.len()),
        ("putty", None, 0)
    );

    // Dragging the door moves the hole and leaves no shapes behind.
    for i in 1..=10 {
        world.entity_mut(door).unwrap().transform3d_mut().unwrap().position.x = i as f32 * 0.125;
        world.fixed_update(DT);
        assert_eq!(into_wall(&world, i as f32 * 0.125 + 0.95, -1.0), None);
        assert_eq!(into_wall(&world, i as f32 * 0.125 - 1.05, -1.0), Some((0.5, wall)));
        assert_eq!(physics(&world).shapes().len(), 2);
    }
    // The wall takes its hole along.
    place_at(&mut world, wall, Vec3::new(10.0, 0.0, 1.0));
    world.fixed_update(DT);
    assert_eq!((into_wall(&world, 1.25, -1.0), into_wall(&world, 0.0, 1.0)), (None, Some((1.5, wall))));

    // Without the wall the door is a hole in nothing, and the pillar stands by itself.
    let block = world.entity(wall).unwrap().component_infos().next().unwrap().id;
    world.set_enabled(block, false);
    world.fixed_update(DT);
    let pillar = world.find("Pillar").unwrap();
    assert_eq!((into_wall(&world, 0.0, 1.0), into_wall(&world, 3.0, 0.0)), (None, Some((3.0, pillar))));
    assert!(block_tree(&world, pillar).is_some() && block_tree(&world, door).is_none());
    world.set_enabled(block, true);
    world.fixed_update(DT);
    assert_eq!((into_wall(&world, 1.25, -1.0), into_wall(&world, 0.0, 1.0)), (None, Some((1.5, wall))));
    // Two for the wall and the lamp again.
    assert_eq!(physics(&world).shapes().len(), 2);
    world.destroy(door);
    world.fixed_update(DT);
    assert_eq!(into_wall(&world, 1.25, -1.0), Some((1.5, wall)));
}

#[test]
fn a_part_can_have_parts_and_a_mesh_collider_takes_the_cut_shape() {
    let (mut world, report) = load(
        "scene 3d
entity Block {
  PrototypeBlock3D b { size: (4, 4, 4), collision: false },
  Collider3D hull { shape: mesh },
  entity Hole {
    PrototypeBlock3D b { size: (2, 2, 8), csg: subtract },
    entity Bar { PrototypeBlock3D b { size: (0.5, 4, 4), csg: subtract, collision: false } },
  },
}",
    );
    assert!(report.is_clean(), "{report:?}");
    world.fixed_update(DT);
    assert_eq!(into_wall(&world, -10.0, 0.0).map(|hit| hit.0), Some(2.0), "the bar is left of the hole");
    assert_eq!(into_wall(&world, -9.5, 0.0), None);
    let hole = world.find("Hole").unwrap();
    for i in 0..5 {
        world.entity_mut(hole).unwrap().transform3d_mut().unwrap().position.y = i as f32 * 0.1;
        world.fixed_update(DT);
        assert_eq!(physics(&world).shapes().len(), 1);
    }
}

/// Debris of ever new sizes comes and goes for as long as a game runs. The last of it stays for a snapshot to go back to.
#[test]
fn the_shapes_of_blocks_that_are_gone_go_too() {
    let mut world = World::new();
    world.resources.insert(Physics3D::default());
    let block = |size: usize| PrototypeBlock3D { size: Vec3::new(1.0 + size as f32 * 0.01, 1.0, 1.0), ..Default::default() };
    let spawn = |world: &mut World, size: usize| {
        let id = world.spawn("chip");
        world.set_spatial(id, Spatial::D3(Transform3D::default()));
        world.add(id, block(size));
        id
    };
    let stays = spawn(&mut world, 0);
    super::shapes::update(&mut world);
    let count = |world: &World| world.resources.get::<Physics3D>().unwrap().shapes().len();
    let mut most = 0;
    for round in 0..100 {
        // The first of each round is as large as the one that stays.
        let ids: Vec<_> = (0..100).map(|i| spawn(&mut world, if i == 0 { 0 } else { round * 100 + i })).collect();
        super::shapes::update(&mut world);
        ids.into_iter().for_each(|id| drop(world.destroy(id)));
        super::shapes::update(&mut world);
        most = most.max(count(&world));
    }
    assert!((1000..2500).contains(&most), "{most}");
    let of = |id| world.get::<BlockCollider3D>(id).unwrap().geometry;
    assert!(world.resources.get::<Physics3D>().unwrap().shapes().get(of(stays)).is_some());
}

/// Only what has changed is looked at for a new shape. After each of many random changes a look at everything finds
/// nothing that is left.
#[test]
fn no_shape_is_forgotten_when_something_changes() {
    let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
    // xorshift64*
    let mut below = |end: usize| {
        seed ^= seed >> 12;
        seed ^= seed << 25;
        seed ^= seed >> 27;
        (seed.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 33) as usize % end
    };
    let mut world = World::new();
    let mesh = |size: f32| CollisionMesh {
        positions: [[0.0; 3], [size, 0.0, 0.0], [0.0, 0.0, size]].into(),
        indices: [[0, 1, 2]].into(),
        ..Default::default()
    };
    let assets = ["tree.glb", "rock.glb"].map(AssetPath::new);
    provide_collision(&mut world, &assets[0], &mesh(1.0));
    let mut worked = 0;
    for step in 0..3_000 {
        let alive: Vec<_> = world.iter().map(|(id, _)| id).collect();
        let block = |random: usize| PrototypeBlock3D {
            size: Vec3::new(4.0 / (1 + random / 9) as f32, 1.0 + (random / 27) as f32, 2.0),
            csg: [BlockCsg3D::None, BlockCsg3D::Subtract, BlockCsg3D::Union][random % 3],
            collision: !random.is_multiple_of(9),
            ..Default::default()
        };
        if alive.len() < 25 {
            let id = world.spawn("thing");
            world.set_spatial(id, Spatial::D3(Transform3D::at(Vec3::X * below(3) as f32)));
            if below(2) == 0 && !alive.is_empty() {
                world.set_parent(id, Some(alive[below(alive.len())])).unwrap();
            }
            if below(4) > 0 {
                world.add(id, block(below(81)));
            } else {
                world.add(id, Mesh3D { asset: assets[below(2)].clone(), ..Default::default() });
            }
            if below(3) == 0 {
                world.add(id, Collider3D { shape: ColliderShape3D::Mesh, ..Default::default() });
            }
        } else {
            let [id, other] = [(); 2].map(|_| alive[below(alive.len())]);
            let parts: Vec<_> = world.entity(id).unwrap().component_ids().collect();
            let part = parts.get(below(parts.len().max(1))).copied();
            match below(10) {
                0 | 1 => drop(world.set_parent(id, Some(other).filter(|_| below(3) > 0))),
                2 => drop(world.destroy(id)),
                3 => {
                    if let Some(part) = part {
                        world.set_enabled(part, below(3) > 0);
                    }
                }
                4 => drop(part.map(|part| world.remove(part))),
                5 => {
                    if let Some(pose) = world.entity_mut(id).unwrap().transform3d_mut() {
                        pose.position.x = below(3) as f32;
                    }
                }
                6 => provide_collision(&mut world, &assets[below(2)], &mesh(1.0 + below(3) as f32)),
                7 if below(20) == 0 => {
                    // As after a snapshot that somebody else has made.
                    world.resources.insert(Physics3D::new());
                }
                _ => {
                    let new = block(below(81));
                    if let Some(old) = world.get_mut::<PrototypeBlock3D>(id) {
                        *old = new;
                    }
                }
            }
        }
        shapes::update(&mut world);
        assert_eq!(shapes::left_to_do(&mut world), 0, "step {step}");
        worked += world.iter().filter(|(id, _)| world.get::<BlockCollider3D>(*id).is_some()).count();
    }
    assert!(worked > 3_000, "{worked}");
}

#[test]
fn a_cut_that_fails_keeps_the_last_collider_and_names_the_part() {
    let (mut world, _) = load(WALL);
    world.fixed_update(DT);
    let door = world.find("Door").unwrap();
    let edit = |world: &mut World, size: Vec3| {
        let block = world.entity(door).unwrap().component_infos().next().unwrap().id;
        world.component_mut::<PrototypeBlock3D>(block).unwrap().size = size;
        (0..3).for_each(|_| world.fixed_update(DT));
        let problems = world.resources.get_mut::<Physics3D>().unwrap().take_problems();
        problems.into_iter().map(|problem| problem.message).collect::<Vec<_>>()
    };
    let problems = edit(&mut world, Vec3::ZERO);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(
        problems[0].starts_with("The block 'Wall' keeps the collider it had: Door: width is 0"),
        "{problems:?}"
    );
    assert_eq!(into_wall(&world, 0.0, -1.0), None);
    assert!(into_wall(&world, 0.0, 1.0).is_some());
    assert_eq!(edit(&mut world, Vec3::new(1.0, 1.0, 2.0)), Vec::<String>::new());
    assert!(into_wall(&world, 0.8, -1.0).is_some());
}

/// `cargo test -p horizon --features nanite --lib --release -- --ignored --nocapture speed_of_cut_colliders`
#[test]
#[ignore = "a measurement"]
fn speed_of_cut_colliders() {
    for openings in [1, 20] {
        let mut world = World::new();
        let wall = world.spawn("Wall");
        place_at(&mut world, wall, Vec3::ZERO);
        world.add(wall, PrototypeBlock3D { size: Vec3::new(20.0, 3.0, 0.25), ..Default::default() });
        let mut last = wall;
        for i in 0..openings {
            last = world.spawn_child(wall, "Window").unwrap();
            place_at(&mut world, last, Vec3::X * (i as f32 - 9.5));
            let size = Vec3::new(0.5, 1.0, 1.0);
            world.add(last, PrototypeBlock3D { size, csg: BlockCsg3D::Subtract, ..Default::default() });
        }
        world.fixed_update(DT);
        let mut times: Vec<_> = (0..200)
            .map(|i| {
                place_at(&mut world, last, Vec3::new(openings as f32 - 10.5, i as f32 * 0.001, 0.0));
                let start = std::time::Instant::now();
                world.fixed_update(DT);
                start.elapsed().as_secs_f64() * 1000.0
            })
            .collect();
        times.sort_by(f64::total_cmp);
        println!(
            "{openings} openings: a tick with a new shape takes {:.3} ms, at most {:.3} ms",
            times[100], times[199]
        );
    }
}

#[test]
fn a_mesh_collider_joins_when_its_mesh_is_cooked() {
    let (mut world, report) = load(
        r#"scene 3d
entity Ground { Mesh3D mesh { asset: "ground.glb" }, Collider3D hull { shape: mesh } }
entity Ramp {
  position: (30, 0, 0),
  PrototypeBlock3D block { shape: wedge, collision: false },
  Collider3D hull { shape: convex },
}"#,
    );
    assert!(report.is_clean(), "{report:?}");
    world.fixed_update(DT);
    assert_eq!(below(&world, 1.0, 1.0), None);
    // The hull of a block, though the block itself doesn't collide.
    assert_eq!(below(&world, 30.0, 0.0).map(|hit| hit.entity), world.find("Ramp"));

    let asset = AssetPath::new("ground.glb");
    provide_collision(&mut world, &asset, &grid(4));
    world.fixed_update(DT);
    assert_eq!(below(&world, 1.0, 1.0).map(|hit| hit.entity), world.find("Ground"));
    // Cooked anew, it is another one, and the old one is gone.
    let mut raised = grid(4);
    std::sync::Arc::make_mut(&mut raised.positions).iter_mut().for_each(|p| p[1] = 2.0);
    let shapes = physics(&world).shapes().len();
    provide_collision(&mut world, &asset, &raised);
    world.fixed_update(DT);
    assert_eq!(below(&world, 1.0, 1.0).unwrap().point.y, 2.0);
    assert_eq!(physics(&world).shapes().len(), shapes);
}

/// Crates that fall onto a floor of blocks and a cooked mesh, with a character among them.
fn playground(squares: u32) -> World {
    let (mut world, report) = load(
        r#"scene 3d
entity Floor { position: (0, -0.5, 0), PrototypeBlock3D block { size: (40, 1, 40) } }
entity Stairs { position: (4, 0, 0), PrototypeBlock3D block { shape: linear_stairs, size: (2, 1.7, 2.8), steps: 10 } }
entity Ground { position: (0, 0.1, 0), Mesh3D mesh { asset: "ground.glb" }, Collider3D hull { shape: mesh } }
entity Hero {
  position: (-3, 1.2, 0),
  CharacterBody3D body { velocity: (1, 0, 0) },
  Collider3D hull { shape: capsule, radius: 0.3, height: 1.8 },
  entity Pivot { position: (0, 0.7, 0), SpringArm3D arm {} },
}"#,
    );
    assert!(report.is_clean(), "{report:?}");
    provide_collision(&mut world, &AssetPath::new("ground.glb"), &grid(squares));
    for i in 0..12 {
        let id = world.spawn("Crate");
        let turn = Quat::from_rotation_z(i as f32 * 0.3);
        let position = Vec3::new((i % 4) as f32 * 0.9, 2.0 + i as f32, 0.2 * i as f32);
        world.set_spatial(id, Spatial::D3(Transform3D { position, rotation: turn, ..Default::default() }));
        world.add(id, RigidBody3D::default());
        world.add(id, Collider3D { size: Vec3::splat(0.8), ..Default::default() });
    }
    world
}

fn run(world: &mut World, ticks: u32) {
    for _ in 0..ticks {
        world.fixed_update(DT);
    }
}

#[test]
fn snapshot_restores_components() {
    let codecs = standard_snapshot_codecs(None).unwrap();
    let mut world = World::new();
    every_component(|name, add| {
        let id = world.spawn(name);
        add(&mut world, id);
    });
    world.initialize_all();
    let before = state(&world);
    let snapshot = world.snapshot(&codecs).unwrap();
    let ids: Vec<_> = world.iter().map(|(id, _)| id).collect();
    for id in ids {
        world.destroy(id);
    }
    assert!(state(&world).is_empty());
    world.restore(&snapshot, &codecs).unwrap();
    assert_eq!(state(&world), before);
    assert_eq!(world.snapshot(&codecs).unwrap(), snapshot);

    // In a world that moves, going back and on again gives the same bits.
    let mut world = playground(8);
    world.resources.get_or_default::<Physics3D>().set_gravity(Vec3::new(0.0, -8.0, 0.0));
    run(&mut world, 60);
    let start = world.snapshot(&codecs).unwrap();
    let there = state(&world);
    run(&mut world, 90);
    let end = world.snapshot(&codecs).unwrap();
    assert_ne!(state(&world), there);
    world.restore(&start, &codecs).unwrap();
    assert_eq!(state(&world), there);
    assert_eq!(physics(&world).gravity().y, -8.0);
    run(&mut world, 90);
    assert!(world.snapshot(&codecs).unwrap() == end, "the second run went another way");
    // Blocks are still looked after.
    let stairs = world.find("Stairs").unwrap();
    world.get_mut::<PrototypeBlock3D>(stairs).unwrap().collision = false;
    run(&mut world, 1);
    assert!(world.get::<BlockCollider3D>(stairs).is_none());
}

#[test]
fn equal_runs_have_equal_physics() {
    let digest = || {
        let mut world = playground(8);
        run(&mut world, 120);
        let mut bytes = Vec::new();
        physics(&world).encode(&mut bytes);
        // What comes before names the world.
        bytes.split_off(24)
    };
    assert!(digest() == digest());
}

#[test]
fn static_shapes_are_not_in_the_snapshot() {
    let size = |squares: u32| {
        let codecs = standard_snapshot_codecs(None).unwrap();
        let mut world = playground(squares);
        run(&mut world, 1);
        world.snapshot(&codecs).unwrap().into_bytes().len()
    };
    let (small, large) = (size(2), size(100));
    println!("a snapshot has {small} bytes over 8 triangles and {large} over 20,000");
    assert_eq!(small, large);

    // They come back from the codecs that took it, and others say what they lack.
    let codecs = standard_snapshot_codecs(None).unwrap();
    let mut world = playground(100);
    run(&mut world, 1);
    let snapshot = world.snapshot(&codecs).unwrap();
    let others = standard_snapshot_codecs(None).unwrap();
    let error = world.restore(&snapshot, &others).unwrap_err();
    assert!(matches!(&error, SnapshotError::CodecDecode { .. }), "{error}");
    assert!(error.to_string().contains("static shape"), "{error}");
    world.resources.remove::<Physics3D>();
    world.restore(&snapshot, &codecs).unwrap();
    assert_eq!(below(&world, 1.5, 9.0).map(|hit| hit.entity), world.find("Ground"));
    assert_eq!(below(&world, 4.0, -2.7).map(|hit| hit.entity), world.find("Stairs"));
}

#[cfg(feature = "allocation-counts")]
#[test]
fn a_thousand_blocks_at_rest_cost_no_memory() {
    let mut world = World::new();
    for i in 0..1000 {
        let id = world.spawn("block");
        place_at(&mut world, id, Vec3::new((i % 40) as f32 * 2.0, 0.0, (i / 40) as f32 * 2.0));
        world.add(id, PrototypeBlock3D { shape: BlockKind3D::HollowRoom, ..Default::default() });
    }
    for i in 0..20 {
        let id = world.spawn("wall");
        place_at(&mut world, id, Vec3::new(i as f32 * 2.0, 0.0, -9.0));
        world.add(id, PrototypeBlock3D::default());
        let door = world.spawn_child(id, "door").unwrap();
        place_at(&mut world, door, Vec3::Z * 0.5);
        world.add(door, PrototypeBlock3D { csg: BlockCsg3D::Subtract, ..Default::default() });
    }
    run(&mut world, 3);
    let start = std::time::Instant::now();
    for _ in 0..100 {
        shapes::update(&mut world);
    }
    println!("{:?} for each look at 1,000 blocks", start.elapsed() / 100);
    assert_eq!(allocation_counter::measure(|| shapes::update(&mut world)).count_total, 0);
    // A whole tick, with rapier's part in it. Nothing moves here, so rapier needs nothing either.
    let tick = allocation_counter::measure(|| world.fixed_update(DT)).count_total;
    println!("{tick} allocations in a tick");
    assert_eq!(tick, 0);
}

#[test]
fn a_room_has_a_door_only_where_its_opening_has_an_area() {
    let mut block = PrototypeBlock3D { shape: BlockKind3D::HollowRoom, ..Default::default() };
    let openings = |block: &PrototypeBlock3D| match block.spec().shape {
        BlockShape::HollowRoom { openings, .. } => openings.len(),
        other => panic!("{other:?}"),
    };
    assert_eq!(openings(&block), 1);
    block.opening.z = 0.0;
    assert_eq!(openings(&block), 0);
    // The other walls have theirs, and another door is another collider.
    let before = super::shapes::block_key(&block);
    (block.opening_back, block.opening_right) = (Vec4::new(0.0, 0.0, 1.0, 2.0), Vec4::new(0.0, 1.0, 1.0, 0.5));
    assert_eq!(openings(&block), 2);
    assert_ne!(super::shapes::block_key(&block), before);
    // So have the floor and the ceiling.
    let before = super::shapes::block_key(&block);
    block.opening_ceiling = Vec4::new(0.0, 0.2, 0.5, 0.5);
    assert_eq!(openings(&block), 3);
    assert_ne!(super::shapes::block_key(&block), before);
    // And stairs with room below collide in another way than solid ones.
    let before = super::shapes::block_key(&block);
    block.open_below = true;
    assert_ne!(super::shapes::block_key(&block), before);
}

#[test]
fn a_default_block_is_a_metre_cube() {
    assert_eq!(PrototypeBlock3D::default().spec(), BlockSpec::default());
}
