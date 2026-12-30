//! Reads what counted.wgsl has counted, with [`crate::trial::LIGHT_COUNTS`].

use std::sync::atomic::Ordering;

use crate::api::LightCount;
use crate::renderer::Late;
use crate::resources::{Gpu, storage_buffer};

/// `COUNTED_*` in counted.wgsl, in their order.
const NAMES: [&str; 10] = [
    "lamps in the list of a pixel",
    "lamps whose light can arrive",
    "shadow reads for the bits",
    "shadow reads while shading",
    "lamps with a shadow that can arrive",
    "of them the same for 4 x 4 pixels",
    "of them the same for 8 x 8 pixels",
    "lamps in whose view plants may sway",
    "of them with plants in or beside the page",
    "pages of the sun with plants in or beside them",
];
/// `COUNTED_PLACES` there.
const PLACES: usize = 512;
const BYTES: u64 = (NAMES.len() * PLACES * 4) as u64;

pub struct Counts {
    pub buffer: wgpu::Buffer,
    copies: Vec<Late>,
}

impl Counts {
    pub fn new(gpu: &Gpu) -> Self {
        Self { buffer: storage_buffer(gpu, "work of the light", BYTES), copies: vec![] }
    }

    pub fn begin(&self, encoder: &mut wgpu::CommandEncoder) {
        encoder.clear_buffer(&self.buffer, 0, None);
    }

    /// Behind the pass that counts. A frame whose predecessors are all still on their way is left out.
    pub fn end(&mut self, gpu: &Gpu, encoder: &mut wgpu::CommandEncoder) {
        let free = self.copies.iter().position(|copy| copy.state() == Late::FREE);
        let at = match free {
            Some(at) => at,
            None if self.copies.len() < 4 => {
                self.copies.push(Late::new(gpu, "work of the light read-back", BYTES));
                self.copies.len() - 1
            }
            None => return,
        };
        encoder.copy_buffer_to_buffer(&self.buffer, 0, &self.copies[at].buffer, 0, BYTES);
        self.copies[at].state.store(Late::RECORDED, Ordering::Release);
    }

    /// Call it when the last frame is submitted.
    pub fn receive(&self, found: &mut Vec<LightCount>) {
        for copy in &self.copies {
            copy.map();
            copy.take(|bytes| {
                let words: Vec<u32> = bytemuck::pod_collect_to_vec(bytes);
                found.clear();
                found.extend(NAMES.iter().zip(words.chunks_exact(PLACES)).map(|(name, pixels)| count(name, pixels)));
            });
        }
    }
}

/// `pixels` has how many pixels had 0, 1, 2 and so on.
fn count(name: &'static str, pixels: &[u32]) -> LightCount {
    let all: u64 = pixels.iter().map(|many| u64::from(*many)).sum();
    let sum: u64 = pixels.iter().zip(0u64..).map(|(many, value)| u64::from(*many) * value).sum();
    let mut so_far = 0;
    let nearly_all = pixels.iter().position(|many| {
        so_far += u64::from(*many);
        so_far * 100 >= all * 95
    });
    let most = pixels.iter().rposition(|many| *many > 0);
    LightCount {
        name,
        mean: sum as f32 / all.max(1) as f32,
        nearly_all: nearly_all.unwrap_or(0) as u32,
        most: most.unwrap_or(0) as u32,
    }
}

#[test]
fn counts_say_the_mean_and_where_nearly_all_pixels_are() {
    let mut pixels = [0; PLACES];
    (pixels[2], pixels[4], pixels[10]) = (50, 46, 4);
    let found = count("reads", &pixels);
    assert_eq!((found.mean, found.nearly_all, found.most), (3.24, 4, 10));
    let none = count("reads", &[0; PLACES]);
    assert_eq!((none.mean, none.nearly_all, none.most), (0.0, 0, 0));
}

#[test]
fn counted_wgsl_has_the_same_places() {
    let text = include_str!("counted.wgsl");
    assert!(text.contains(&format!("const COUNTED_PLACES = {PLACES}u;")));
    assert!(text.contains(&format!("const COUNTED_PLANT_SUN = {}u;", NAMES.len() - 1)));
}
