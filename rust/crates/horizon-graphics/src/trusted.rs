//! Shaders of our own without the counter that wgpu puts into every loop. With src/experimental.rs, src/card.rs, src/cpu_vulkan.rs, src/heap.rs
//! and src/pipeline_store.rs this is all the unsafe code there is in this crate, and `unsafe_is_only_where_it_is_allowed` fails for any other.
//!
//! wgpu can't know whether a loop ends, so it counts the rounds of each one. In the loop that fills the pixels of a
//! triangle this is dear. Every other check stays, also the one in front of each access to a buffer or an array,
//! because it costs little beside this one. The numbers are in section 5.6 of
//! `rust/docs/HORIZON_3D_NANITE_MASTER_PLAN.md`. Shaders that users write never come here.
#![allow(unsafe_code)]

/// Set to `all`, or to anything else, it turns the counters on again: for tests, to look for a fault, or to measure
/// what they cost. Debug builds always have them.
const SETTING: &str = "HORIZON_SHADER_CHECKS";

fn checks(setting: Option<&str>) -> horizon_gpu::ShaderRuntimeChecks {
    let all = cfg!(debug_assertions) || setting.is_some_and(|value| !value.trim().is_empty());
    horizon_gpu::ShaderRuntimeChecks { force_loop_bounding: all, ..horizon_gpu::ShaderRuntimeChecks::checked() }
}

/// Makes a module of a shader that belongs to the engine and whose loops are known to end, see below. Everything else
/// goes through `horizon_gpu::Device::create_shader_module`. The shader is validated here too. In a browser all checks stay.
#[doc(hidden)]
pub fn own_shader(device: &horizon_gpu::Device, shader: horizon_gpu::ShaderModuleDescriptor<'_>) -> horizon_gpu::ShaderModule {
    let checks = checks(std::env::var(SETTING).ok().as_deref());
    // SAFETY: only the counters in loops are left out, so what must be true is that every loop ends. Each loop in the
    // shaders that come here counts up by a fixed step to a number that has a limit of its own, whatever is in the
    // buffers: a constant, a count of at most 8 bits, the size of the view, a few pixels round a point, or the number of
    // lights or volumes that the renderer has cut to the room there is. Or it goes over the bits of a word and takes one
    // away in each round, before anything else can happen, or it halves a range until one is left. The test
    // `every_loop_of_our_own_shaders_is_known_to_end` in horizon-render3d names each of them with its limit. It fails
    // for a loop that isn't in its list, and for a file that calls this and isn't in it either.
    unsafe { device.create_shader_module_trusted(shader, checks) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_counters_in_loops_are_ever_left_out() {
        for setting in [None, Some(""), Some(" "), Some("all"), Some("a typing error")] {
            let horizon_gpu::ShaderRuntimeChecks {
                bounds_checks,
                force_loop_bounding,
                ray_query_initialization_tracking,
                task_shader_dispatch_tracking,
                mesh_shader_primitive_indices_clamp,
                int_div_checks,
            } = checks(setting);
            assert!(bounds_checks && ray_query_initialization_tracking && task_shader_dispatch_tracking);
            assert!(mesh_shader_primitive_indices_clamp && int_div_checks);
            let is_set = setting.is_some_and(|value| !value.trim().is_empty());
            assert_eq!(force_loop_bounding, is_set || cfg!(debug_assertions), "{setting:?}");
        }
    }
}
