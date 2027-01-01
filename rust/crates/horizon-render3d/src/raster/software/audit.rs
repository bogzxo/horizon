// All byte offsets mirror the optional tail of raster_list in cull.wgsl.
// Capture the first depth pyramid before the second draw overwrites it.
use super::*;
use horizon_nanite::gpu::{BRICK_RECORDS, CLUSTER_CAP, VISIBLE_CAP};

pub(crate) const QUEUE: u64 = (BRICK_RECORDS as u64 + 8 * VISIBLE_CAP as u64 + 2 * CLUSTER_CAP as u64) * 4;
pub(crate) const ITEMS: u64 = QUEUE + CLUSTER_CAP as u64 * 4;
pub(crate) const ITEM_BYTES: u64 = VISIBLE_CAP as u64 * 32;
pub(crate) const EXTRA: u64 = ITEMS - QUEUE + ITEM_BYTES + (16 << 20);

pub(crate) fn size(texture: &horizon_gpu::Texture) -> (u32, u64) {
    let row = (texture.width() * 4).next_multiple_of(horizon_gpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    (row, u64::from(row) * u64::from(texture.height()))
}

pub(super) fn keep_depth(ctx: &mut FrameContext<'_>) {
    let hzb = &ctx.targets.hzb.texture;
    let (row, bytes) = size(hzb);
    if bytes > 16 << 20 || ctx.scene.raster_list.size() < QUEUE + EXTRA { return; }
    let layout = horizon_gpu::TexelCopyBufferLayout { offset: ITEMS + ITEM_BYTES, bytes_per_row: Some(row), rows_per_image: None };
    let into = horizon_gpu::TexelCopyBufferInfo { buffer: &ctx.scene.raster_list, layout };
    ctx.encoder.copy_texture_to_buffer(hzb.as_image_copy(), into, hzb.size());
}
