//! `EXT_meshopt_compression`, and `KHR_meshopt_compression`, which is the same with one filter more: views of a buffer
//! that meshoptimizer packed. The decoder is its own, which is made for files that nobody can trust.

use std::sync::Arc;

use gltf::json;

use super::gltf_reader::Result;

pub(super) const NAMES: [&str; 2] = ["EXT_meshopt_compression", "KHR_meshopt_compression"];

/// The views of a file that are packed, by their places in the list of all views.
pub(super) type Unpacked = Vec<Option<Arc<[u8]>>>;

/// Whether a buffer has no bytes, because it only says how much room its views would take unpacked.
pub(super) fn is_stand_in(buffer: &json::Buffer) -> bool {
    let others = buffer.extensions.as_ref().map(|e| &e.others);
    NAMES.iter().any(|name| {
        let said = others.and_then(|others| others.get(*name)).and_then(|e| e.get("fallback"));
        said.and_then(serde_json::Value::as_bool) == Some(true)
    })
}

#[cfg(target_arch = "wasm32")]
pub(super) fn unpack(root: &json::Root, _: &[Arc<[u8]>]) -> Result<Unpacked> {
    let packed = |view: &json::buffer::View| view.extensions.as_ref().is_some_and(|e| NAMES.iter().any(|n| e.others.contains_key(*n)));
    if root.buffer_views.iter().any(packed) {
        return Err("it is packed with meshoptimizer, which a browser can't unpack".into());
    }
    Ok(vec![])
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) use native::unpack;

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use serde::Deserialize;

    use super::*;

    /// A byte says at most how four bytes of 256 rows go on, so nothing gets longer than this. A file that promises more is
    /// broken, and no memory is taken for it.
    const LONGEST: usize = 1024;
    /// Bytes that all views of one file may have together.
    const MOST_BYTES: usize = 1 << 30;

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct View {
        buffer: usize,
        #[serde(default)]
        byte_offset: usize,
        byte_length: usize,
        byte_stride: usize,
        count: usize,
        mode: Mode,
        #[serde(default)]
        filter: Filter,
    }

    #[derive(Clone, Copy, Deserialize, PartialEq)]
    #[serde(rename_all = "UPPERCASE")]
    enum Mode {
        Attributes,
        Triangles,
        Indices,
    }

    #[derive(Clone, Copy, Default, Deserialize, PartialEq)]
    #[serde(rename_all = "UPPERCASE")]
    enum Filter {
        #[default]
        None,
        Octahedral,
        Quaternion,
        Exponential,
        Color,
    }

    pub fn unpack(root: &json::Root, buffers: &[Arc<[u8]>]) -> Result<Unpacked> {
        let mut room = MOST_BYTES;
        let mut of = |(number, view): (usize, &json::buffer::View)| {
            let others = view.extensions.as_ref().map(|e| &e.others);
            let Some(said) = NAMES.iter().find_map(|name| others?.get(*name)) else { return Ok(None) };
            let wrong = |message: &str| format!("the packed buffer view {number} {message}");
            let packed = View::deserialize(said).map_err(|e| wrong(&format!("is described wrongly: {e}")))?;
            let bytes = packed
                .byte_offset
                .checked_add(packed.byte_length)
                .and_then(|end| buffers.get(packed.buffer)?.get(packed.byte_offset..end))
                .ok_or_else(|| wrong("reaches past the end of its buffer"))?;
            let length = packed.count.checked_mul(packed.byte_stride).filter(|length| *length <= room);
            let length = length.ok_or_else(|| wrong("is too large"))?;
            if length > bytes.len().saturating_mul(LONGEST) {
                return Err(wrong("promises more than its bytes can hold"));
            }
            // What the accessors were made for.
            if length as u64 != view.byte_length.0 {
                return Err(wrong("has another length unpacked than the file says"));
            }
            room -= length;
            read(&packed, bytes).map(|bytes| Some(bytes.into())).map_err(|message| wrong(&message))
        };
        root.buffer_views.iter().enumerate().map(&mut of).collect()
    }

    fn read(view: &View, bytes: &[u8]) -> Result<Vec<u8>> {
        let damaged = |_| "is damaged".to_string();
        let count = view.count;
        if view.mode != Mode::Attributes && view.filter != Filter::None {
            return Err("has a filter for whole numbers".into());
        }
        if view.mode == Mode::Triangles && !count.is_multiple_of(3) {
            return Err("has triangles with less than three corners".into());
        }
        // The two sizes that whole numbers of triangles can have.
        macro_rules! numbers {
            ($kind:ty) => {
                if view.mode == Mode::Triangles {
                    meshopt::decode_index_buffer::<$kind>(bytes, count)
                } else {
                    meshopt::decode_index_sequence::<$kind>(bytes, count)
                }
                .map(|all| all.into_iter().flat_map(<$kind>::to_le_bytes).collect())
                .map_err(damaged)
            };
        }
        match (view.mode, view.byte_stride) {
            (Mode::Triangles | Mode::Indices, 2) => return numbers!(u16),
            (Mode::Triangles | Mode::Indices, 4) => return numbers!(u32),
            (Mode::Triangles | Mode::Indices, _) => return Err("has whole numbers that don't have 2 or 4 bytes".into()),
            _ => (),
        }
        let bytes_4 = |rows: Vec<[i8; 4]>| rows.into_iter().flatten().map(|v| v as u8).collect();
        let bytes_8 = |rows: Vec<[i16; 4]>| rows.into_iter().flatten().flat_map(i16::to_le_bytes).collect();
        match (view.filter, view.byte_stride) {
            (Filter::Octahedral | Filter::Color, 4) => {
                let mut rows = meshopt::decode_vertex_buffer::<[i8; 4]>(bytes, count).map_err(damaged)?;
                if view.filter == Filter::Color {
                    meshopt::decode_filter_color(&mut rows);
                } else {
                    meshopt::decode_filter_oct(&mut rows);
                }
                Ok(bytes_4(rows))
            }
            (Filter::Octahedral | Filter::Quaternion | Filter::Color, 8) => {
                let mut rows = meshopt::decode_vertex_buffer::<[i16; 4]>(bytes, count).map_err(damaged)?;
                match view.filter {
                    Filter::Color => meshopt::decode_filter_color(&mut rows),
                    Filter::Quaternion => meshopt::decode_filter_quat(&mut rows),
                    _ => meshopt::decode_filter_oct(&mut rows),
                }
                Ok(bytes_8(rows))
            }
            (Filter::Octahedral | Filter::Quaternion | Filter::Color, _) => {
                Err("has a filter that doesn't go with the size of its rows".into())
            }
            (Filter::None | Filter::Exponential, stride) => rows(bytes, count, stride, view.filter)?.map_err(damaged),
        }
    }

    /// Rows of any size that the format allows.
    fn rows(bytes: &[u8], count: usize, stride: usize, filter: Filter) -> Result<meshopt::Result<Vec<u8>>> {
        fn of<const N: usize>(bytes: &[u8], count: usize, filter: Filter) -> meshopt::Result<Vec<u8>>
        where
            [u32; N]: Default,
        {
            let mut rows = meshopt::decode_vertex_buffer::<[u32; N]>(bytes, count)?;
            if filter == Filter::Exponential {
                meshopt::decode_filter_exp(&mut rows);
            }
            Ok(rows.into_iter().flatten().flat_map(u32::to_le_bytes).collect())
        }
        macro_rules! sizes {
            ($($words:literal)*) => {
                match stride {
                    $(size if size == $words * 4 => Ok(of::<$words>(bytes, count, filter)),)*
                    _ => Err(format!("has rows of {stride} bytes. They have to be a multiple of 4, and at most 128")),
                }
            };
        }
        sizes!(1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31 32)
    }
}
