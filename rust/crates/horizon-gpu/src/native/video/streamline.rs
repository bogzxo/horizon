//! Streamline's process-wide plugin manager must outlive every call. It can
//! serve only one presentation device. A second device stays independent.
use super::*;
use std::{
    ffi::{c_char, c_void},
    os::windows::ffi::OsStrExt,
    path::PathBuf,
    ptr::NonNull,
    sync::atomic::{AtomicBool, Ordering},
};
use windows_core::Interface;

type Ptr = *mut c_void;

// SAFETY: signatures mirror streamline.cpp. No SDK virtual type, COM reference
// or Rust reference is passed by value across the ABI.
unsafe extern "C" {
    fn hz_warp_create(width: u32, height: u32, effect: *mut Ptr) -> i32;
    fn hz_warp_destroy(effect: Ptr);
    fn hz_warp_record(
        effect: Ptr,
        list: Ptr,
        frame: u32,
        color: Ptr,
        depth: Ptr,
        output: Ptr,
        current: *const CameraPose,
        target: *const CameraPose,
    ) -> i32;
    fn hz_sl_open(path: *const u16, project: *const c_char, api: u32, session: *mut Ptr) -> i32;
    fn hz_sl_close(session: Ptr);
    fn hz_sl_upgrade(session: Ptr, factory: *mut Ptr) -> i32;
    fn hz_sl_attach(session: Ptr, device: Ptr, features: *mut i32) -> i32;
    fn hz_sl_optimal(session: Ptr, quality: u32, width: u32, height: u32, rays: u32, size: *mut u32) -> i32;
    fn hz_sl_reflex(session: Ptr, mode: u32, limit: u32) -> i32;
    fn hz_sl_camera(
        session: Ptr,
        frame: u32,
        view: u32,
        current: *const CameraPose,
        previous: *const CameraPose,
    ) -> i32;
    fn hz_sl_predict(session: Ptr, frame: u32, view: u32, out: *mut CameraPose) -> i32;
    fn hz_sl_report(session: Ptr, values: *mut u64) -> i32;
    fn hz_sl_marker(session: Ptr, frame: u32, marker: u32) -> i32;
    fn hz_sl_evaluate(
        session: Ptr,
        frame: u32,
        view: u32,
        mode: u32,
        camera: *const ReconstructionCamera,
        list: Ptr,
        color: Ptr,
        depth: Ptr,
        motion: Ptr,
        output: Ptr,
        generate: u32,
        model: u32,
        guides: *const Ptr,
    ) -> i32;
    fn hz_sl_generation(session: Ptr, view: u32, extra: u32, target: i32) -> i32;
    fn hz_sl_enhance(
        session: Ptr,
        frame: u32,
        view: u32,
        cmd: Ptr,
        input: Ptr,
        output: Ptr,
        strength: f32,
        boost: f32,
    ) -> i32;
    fn hz_sl_display(session: Ptr, frame: u32, view: u32, list: Ptr, color: Ptr, ui: Ptr) -> i32;
    fn hz_sl_generation_state(session: Ptr, view: u32, out: *mut GenerationState) -> i32;
}

fn result(code: i32) -> VideoResult<()> {
    Err(match code {
        0 => return Ok(()),
        -9 => VideoError::WarpNotBuilt,
        -10 => VideoError::WarpMissing,
        -1 => VideoError::Load,
        -2 => VideoError::Signature,
        -3 | 28 | 30 => VideoError::Interface,
        -4 | 6 | 7 | 32 => VideoError::Adapter,
        -5 | 20 | 25 => VideoError::InvalidInput,
        2 => VideoError::Driver,
        4 => VideoError::Scheduling,
        8 | 31 => VideoError::NotInstalled,
        17 => VideoError::Presentation,
        other => VideoError::Provider(other),
    })
}

static ACTIVE: AtomicBool = AtomicBool::new(false);
pub(in crate::native) struct Session(NonNull<c_void>, Weak<Swap>);

// SAFETY: the SDK can run on different threads. The owning mutex serializes
// all calls and Drop takes exclusive ownership before shutting it down.
unsafe impl Send for Session {}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: load returned this unique pointer. No submission or marker
        // can access the context after this last reference has gone.
        unsafe { hz_sl_close(self.0.as_ptr()) }
        ACTIVE.store(false, Ordering::Release);
    }
}

impl Session {
    pub fn load() -> VideoResult<Self> {
        let path = match std::env::var_os("HORIZON_STREAMLINE") {
            Some(dir) if dir.is_empty() => return Err(VideoError::NotInstalled),
            Some(dir) => PathBuf::from(dir),
            None => std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|dir| dir.join("streamline")))
                .ok_or(VideoError::Location)?,
        };
        if !path.is_absolute() {
            return Err(VideoError::Location);
        }
        if !path.join("sl.interposer.dll").is_file() {
            return Err(VideoError::NotInstalled);
        }
        let path = path.canonicalize().map_err(|_| VideoError::Location)?;
        // Streamline joins plugin names with a forward slash. A Windows
        // verbatim path would treat that slash as part of the filename.
        let mut path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        if path.starts_with(&[92, 92, 63, 92]) && path.get(5) == Some(&58) {
            path.drain(..4);
        }
        ACTIVE.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).map_err(|_| VideoError::Busy)?;
        let mut session = std::ptr::null_mut();
        let project = c"1677cc2a-eaa3-46e3-9f67-22ccb3c923d1";
        // SAFETY: both strings are terminated, the bridge owns the path copy,
        // and the session out pointer remains valid until this call returns.
        let status = unsafe { hz_sl_open(path.as_ptr(), project.as_ptr(), 0, &mut session) };
        let loaded = result(status)
            .and_then(|()| NonNull::new(session).map(|handle| Self(handle, Weak::new())).ok_or(VideoError::Load));
        if loaded.is_err() {
            ACTIVE.store(false, Ordering::Release);
        }
        loaded
    }
    pub fn attach(&mut self, device: &dyn driver::DynDevice) -> VideoResult<VideoSupport> {
        let dx = device.as_any().downcast_ref::<driver::dx12::Device>().ok_or(VideoError::Backend)?;
        let mut features = [-4i32; 8];
        // SAFETY: Context keeps this device alive longer than the session.
        // The bridge writes exactly eight signed feature results.
        result(unsafe { hz_sl_attach(self.0.as_ptr(), dx.raw_device().as_raw(), features.as_mut_ptr()) })?;
        let [
            dlss,
            reflex,
            frame_generation,
            reflex_camera,
            frame_warp,
            ray_reconstruction,
            image_scaling,
            dynamic_vibrance,
        ] = features.map(result);
        Ok(VideoSupport {
            dlss,
            reflex,
            frame_generation,
            reflex_camera,
            frame_warp,
            ray_reconstruction,
            image_scaling,
            dynamic_vibrance,
        })
    }
    pub fn optimal(&mut self, mode: DlssMode, [width, height]: [u32; 2], rays: bool) -> VideoResult<[u32; 2]> {
        let mut size = [0; 2];
        // SAFETY: the session is exclusive and the output holds both dimensions.
        result(unsafe { hz_sl_optimal(self.0.as_ptr(), mode as u32, width, height, rays.into(), size.as_mut_ptr()) })?;
        if size.contains(&0) || size[0] > width || size[1] > height {
            return Err(VideoError::InvalidInput);
        }
        Ok(size)
    }
    pub fn reflex(&mut self, mode: ReflexMode, limit: u32) -> VideoResult<()> {
        // SAFETY: the session is exclusive and mode is a checked enum.
        result(unsafe { hz_sl_reflex(self.0.as_ptr(), mode as u32, limit) })
    }
    pub fn camera(&mut self, frame: u32, view: u32, current: &CameraPose, previous: &CameraPose) -> VideoResult<()> {
        // SAFETY: the bridge copies two fixed-size matrices from each borrowed
        // pose synchronously under the exclusive device session.
        result(unsafe { hz_sl_camera(self.0.as_ptr(), frame, view, current, previous) })
    }
    pub fn predict(&mut self, frame: u32, view: u32) -> VideoResult<Option<CameraPose>> {
        let mut pose = CameraPose { world_to_view: [[0.; 4]; 4], view_to_clip: [[0.; 4]; 4] };
        // SAFETY: the locked session writes exactly two 4x4 matrices to our
        // C-layout output and never retains its address.
        let code = unsafe { hz_sl_predict(self.0.as_ptr(), frame, view, &mut pose) };
        if code == -8 {
            return Ok(None);
        }
        result(code)?;
        pose.from_prediction().map(Some)
    }
    pub fn report(&mut self) -> VideoResult<Option<LatencySample>> {
        let mut times = [0; 18];
        // SAFETY: the session is locked and the bridge writes eighteen 64-bit
        // timestamps including the ID, or leaves the report empty.
        result(unsafe { hz_sl_report(self.0.as_ptr(), times.as_mut_ptr()) })?;
        let [
            frame,
            simulation_start,
            simulation_end,
            submit_start,
            submit_end,
            present_start,
            present_end,
            gpu_start,
            gpu_end,
            input_sample,
            camera_constructed,
            driver_start,
            driver_end,
            render_queue_start,
            render_queue_end,
            gpu_active_us,
            gpu_frame_us,
            cross_adapter_copy_us,
        ] = times;
        Ok((simulation_start != 0).then_some(LatencySample {
            frame,
            simulation_start,
            simulation_end,
            submit_start,
            submit_end,
            present_start,
            present_end,
            gpu_start,
            gpu_end,
            input_sample,
            camera_constructed,
            driver_start,
            driver_end,
            render_queue_start,
            render_queue_end,
            gpu_active_us,
            gpu_frame_us,
            cross_adapter_copy_us,
        }))
    }
    pub fn marker(&mut self, frame: u32, marker: LatencyMarker) -> VideoResult<()> {
        // SAFETY: the frame token is acquired and retained inside the bridge.
        result(unsafe { hz_sl_marker(self.0.as_ptr(), frame, marker as u32) })
    }
    pub fn generation_state(&mut self, view: u32) -> VideoResult<GenerationState> {
        let mut out = GenerationState::default();
        // SAFETY: the output has exactly the C bridge's six u32 fields.
        result(unsafe { hz_sl_generation_state(self.0.as_ptr(), view, &mut out) })?;
        Ok(out)
    }
}

fn resource(t: &Texture) -> Ptr {
    t.0.with(|image| {
        let dx = image.as_any().downcast_ref::<driver::dx12::Texture>().expect("DX12 texture");
        // SAFETY: only private device textures can enter the command. Flight
        // owns each allocation at least until its command list has retired.
        unsafe { dx.raw_resource().as_raw() }
    })
}

impl Session {
    pub fn evaluate(&mut self, raw: &dyn driver::DynCommandEncoder, f: &Reconstruction) -> VideoResult<()> {
        let dx = raw.as_any().downcast_ref::<driver::dx12::CommandEncoder>().ok_or(VideoError::Backend)?;
        let [color, depth, motion, output] = f.textures.each_ref().map(resource);
        let guides = f.guides.as_ref().map(|g| g.each_ref().map(resource));
        // SAFETY: this is an open list, outside any pass. Streamline borrows
        // it only during evaluation and restores the tagged resource states.
        let list = unsafe { dx.external_list().as_raw() };
        // SAFETY: the ABI layout is asserted on both sides. The command retains
        // its textures, constants and device, and the session lock covers all calls.
        result(unsafe {
            hz_sl_evaluate(
                self.0.as_ptr(),
                f.frame,
                f.view,
                f.mode as u32,
                &f.camera,
                list,
                color,
                depth,
                motion,
                output,
                f.for_generation.into(),
                f.model,
                guides.as_ref().map_or(std::ptr::null(), |g| g.as_ptr()),
            )
        })
    }
}

impl Session {
    pub fn hook(&mut self, swap: &Arc<Swap>) {
        if self.1.upgrade().is_some_and(|current| !Arc::ptr_eq(&current, swap)) {
            return;
        }
        let Some(dx) = swap.raw.as_any().downcast_ref::<driver::dx12::Surface>() else { return };
        // SAFETY: configuration is exclusive. slUpgradeInterface consumes the
        // old factory reference when installing its proxy. Swap::drop drops
        // the proxy before releasing the device context and SDK.
        let installed = unsafe { dx.use_presentation_factory(|factory| hz_sl_upgrade(self.0.as_ptr(), factory) == 0) };
        if installed {
            self.1 = Arc::downgrade(swap);
        }
    }
    pub fn primary(&self) -> Weak<Swap> {
        self.1.clone()
    }

    pub fn enhance(&mut self, raw: &dyn driver::DynCommandEncoder, f: &Enhancement) -> VideoResult<()> {
        let dx = raw.as_any().downcast_ref::<driver::dx12::CommandEncoder>().ok_or(VideoError::Backend)?;
        let input = f.input.as_ref().map_or(std::ptr::null_mut(), resource);
        let output = resource(&f.output);
        // SAFETY: submission retains both images until completion. The command
        // list is open, outside any pass and contains all required transitions.
        result(unsafe {
            hz_sl_enhance(
                self.0.as_ptr(),
                f.frame,
                f.view,
                dx.external_list().as_raw(),
                input,
                output,
                f.strength,
                f.boost,
            )
        })
    }

    pub fn generation(&mut self, view: u32, extra: u32, target: Option<u32>) -> VideoResult<()> {
        if extra != 0 || target.is_some() {
            if self.1.strong_count() == 0 {
                return Err(VideoError::Presentation);
            }
            let state = self.generation_state(view)?;
            if state.maximum_extra_frames < extra
                || target.is_some_and(|hz| state.supports_dynamic == 0 || hz > i32::MAX as u32)
            {
                return Err(VideoError::InvalidInput);
            }
        }
        // SAFETY: the session is locked and the requested count was checked
        // against this adapter's reported multiplier.
        result(unsafe { hz_sl_generation(self.0.as_ptr(), view, extra, target.map_or(-1, |hz| hz as i32)) })
    }

    pub fn display(&mut self, raw: &dyn driver::DynCommandEncoder, input: &DisplayInputs) -> VideoResult<()> {
        if self.1.strong_count() == 0 {
            return Err(VideoError::Presentation);
        }
        let dx = raw.as_any().downcast_ref::<driver::dx12::CommandEncoder>().ok_or(VideoError::Backend)?;
        // SAFETY: this list is recording between passes. The bridge only
        // tags images and never closes or retains the native command list.
        let list = unsafe { dx.external_list().as_raw() };
        let ui = input.ui.as_ref().map_or(std::ptr::null_mut(), resource);
        // SAFETY: both textures are in the sampled state. The queue retains
        // them through the primary surface's next present.
        result(unsafe { hz_sl_display(self.0.as_ptr(), input.frame, input.view, list, resource(&input.hudless), ui) })
    }
}

pub(super) struct Warp {
    ctx: Arc<Context>,
    raw: NonNull<c_void>,
}

// SAFETY: the feature is device-owned, recording and release are serialized
// by that device's Streamline lock, and the last owner drops after its fence.
unsafe impl Send for Warp {}
// SAFETY: all mutation of the handle is confined to the same session lock.
unsafe impl Sync for Warp {}

impl Warp {
    pub(super) fn new(ctx: Arc<Context>, [w, h]: [u32; 2]) -> VideoResult<Self> {
        let mut raw = std::ptr::null_mut();
        {
            let _guard = ctx.video.session.as_ref().ok_or(VideoError::NotBuilt)?.lock();
            // SAFETY: the initialized device owns the NGX context. The bridge
            // writes one opaque pointer, whose ownership transfers on success.
            result(unsafe { hz_warp_create(w, h, &mut raw) })?;
        }
        Ok(Self { ctx, raw: NonNull::new(raw).ok_or(VideoError::Interface)? })
    }
    pub(super) fn record(
        &self,
        raw: &dyn driver::DynCommandEncoder,
        frame: u32,
        images: &[Texture; 3],
        current: &CameraPose,
        target: &CameraPose,
    ) -> VideoResult<()> {
        let _guard = self.ctx.video.session.as_ref().ok_or(VideoError::NotBuilt)?.lock();
        let dx = raw.as_any().downcast_ref::<driver::dx12::CommandEncoder>().ok_or(VideoError::Backend)?;
        let [color, depth, output] = images.each_ref().map(resource);
        // SAFETY: the command list is recording outside a pass. All textures
        // and this feature outlive the submission and share the same device.
        let list = unsafe { dx.external_list().as_raw() };
        // SAFETY: each pose consists of two contiguous f32 matrices copied
        // during the call. The session lock excludes other NGX calls.
        result(unsafe { hz_warp_record(self.raw.as_ptr(), list, frame, color, depth, output, current, target) })
    }
}

impl Drop for Warp {
    fn drop(&mut self) {
        let _guard = self.ctx.video.session.as_ref().expect("live NGX session").lock();
        // SAFETY: our last Arc is gone, including all retained GPU commands.
        // The context field keeps NGX and the graphics device alive here.
        unsafe { hz_warp_destroy(self.raw.as_ptr()) }
    }
}
