//! Wavefront OBJ and MTL through the `tobj` crate.
//!
//! `tobj` panics on some damaged files, such as a colour with two numbers, and mixes up vertices when only
//! some of them have a UV or a colour. So it gets a clean copy of the text, in which every corner has a
//! checked position, UV and normal, and every vertex has a colour or none has.

use std::borrow::Cow;
use std::collections::{BTreeSet, HashSet};
use std::fmt::Write;

use glam::{Vec2, Vec3};

use super::files::inside;
use super::images::Images;
use super::{ImportError, ImportFiles, ImportedMaterial, ImportedModel, ImportedNode, Slots, name_or};
use crate::TriMesh;
use crate::weld::fill_normals;

/// Cutting a concave polygon can take time with the square of its corners, so larger ones become a fan.
const MAX_CONCAVE: usize = 10_000;
/// How much the area of a polygon's triangles may differ from its own.
const CROSSING: f32 = 1e-3;

pub fn read(name: &str, bytes: &[u8], files: &dyn ImportFiles) -> Result<ImportedModel, ImportError> {
    let damaged = |message: String| ImportError::Damaged { name: name.into(), message };
    let text = String::from_utf8_lossy(bytes);
    let mut model = ImportedModel::default();
    let clean = Clean::new(&text).map_err(damaged)?;
    let library = read_libraries(name, &clean.libraries, files, &mut model)?;

    let options =
        tobj::LoadOptions { single_index: true, ignore_lines: true, ignore_points: true, ..Default::default() };
    let loaded =
        tobj::load_obj_buf(&mut clean.text.as_bytes(), &options, |_| tobj::load_mtl_buf(&mut library.as_bytes()));
    let (parts, materials) = loaded.map_err(|e| damaged(e.to_string()))?;
    let materials = materials.map_err(|e| damaged(format!("its materials: {e}")))?;

    let known: HashSet<&str> = materials.iter().map(|m| m.name.as_str()).collect();
    for missing in clean.materials.iter().filter(|m| !known.contains(m.as_str())) {
        model.warnings.push(format!("Material {missing} not found."));
    }
    let used: HashSet<usize> = parts.iter().filter_map(|p| p.mesh.material_id).collect();
    let mut images = Images::new(name, files);
    for (index, material) in materials.iter().enumerate() {
        let material = read_material(material, used.contains(&index), &mut images, &mut model)?;
        model.materials.push(material);
    }

    // A change of material starts a new part. The parts of one object follow each other.
    let mut lines = clean.face_lines.iter().copied();
    let mut parts = parts.into_iter().peekable();
    while let Some(first) = parts.next() {
        let object = first.name.clone();
        let place = object.parse().unwrap_or(0);
        let title = name_or(clean.objects.get(place).map(String::as_str), "Mesh", place);
        let (mut mesh, mut slots) = (TriMesh::default(), Slots::default());
        let mut next = Some(first);
        while let Some(part) = next {
            let slot = slots.of(part.mesh.material_id).map_err(|e| damaged(format!("{title}: {e}")))?;
            append(&mut mesh, &part.mesh, slot, &mut lines, &mut model.warnings)
                .map_err(|e| damaged(format!("{title}: {e}")))?;
            next = parts.next_if(|p| p.name == object);
        }
        if mesh.is_empty() {
            continue;
        }
        fill_normals(&mut mesh);
        model.nodes.push(ImportedNode {
            name: title.clone(),
            parent: None,
            transform: Default::default(),
            mesh: Some(model.meshes.len()),
            skin: None,
        });
        model.meshes.push(slots.finish(mesh, title, &model.materials));
    }
    Ok(model)
}

/// Gives each line that says something, with its number. A `\` at the end joins the next line to it.
fn lines(text: &str) -> impl Iterator<Item = (usize, Cow<'_, str>)> {
    let mut lines = text.lines().enumerate();
    std::iter::from_fn(move || {
        let (at, first) = lines.next()?;
        let mut whole = Cow::Borrowed(first);
        while let Some(start) = whole.strip_suffix('\\') {
            let next = lines.next().map_or("", |(_, line)| line);
            whole = Cow::Owned(format!("{start} {next}"));
        }
        Some((at + 1, whole))
    })
    .filter(|(_, line)| !line.trim_start().starts_with('#') && !line.trim().is_empty())
}

/// The first word of a line, and the rest.
fn split_word(line: &str) -> (&str, &str) {
    let line = line.trim();
    line.split_once(char::is_whitespace).map_or((line, ""), |(word, rest)| (word, rest.trim()))
}

/// The text `tobj` gets, and what stood in the original.
struct Clean {
    text: String,
    /// The names of the objects. The text has their numbers instead, because names can repeat.
    objects: Vec<String>,
    /// The line of each face.
    face_lines: Vec<usize>,
    libraries: Vec<String>,
    materials: BTreeSet<String>,
}

impl Clean {
    fn new(text: &str) -> Result<Self, String> {
        // Faces may name vertices that come after them, and one coloured vertex means that all need a colour.
        let (mut totals, mut colors) = ([0i64; 3], false);
        for (_, line) in lines(text) {
            match split_word(&line) {
                ("v", rest) => {
                    totals[0] += 1;
                    colors |= rest.split_whitespace().nth(5).is_some();
                }
                ("vt", _) => totals[1] += 1,
                ("vn", _) => totals[2] += 1,
                _ => {}
            }
        }
        let mut clean = Self {
            text: String::with_capacity(text.len()),
            objects: vec![String::new()],
            face_lines: vec![],
            libraries: vec![],
            materials: BTreeSet::new(),
        };
        // The first UV and the first normal are for corners that have none. A normal of zeros is filled in later.
        clean.text.push_str("mtllib all\nvt 0 0\nvn 0 0 0\no 0\n");
        let mut counts = [0i64; 3];
        for (number, line) in lines(text) {
            let (word, rest) = split_word(&line);
            clean.line(word, rest, &mut counts, totals, colors).map_err(|e| format!("line {number}: {e}"))?;
            if word == "f" {
                clean.face_lines.push(number);
            }
        }
        Ok(clean)
    }

    fn line(
        &mut self,
        word: &str,
        rest: &str,
        counts: &mut [i64; 3],
        totals: [i64; 3],
        colors: bool,
    ) -> Result<(), String> {
        match word {
            "v" | "vn" => {
                let values = numbers::<3>(rest)?;
                counts[if word == "v" { 0 } else { 2 }] += 1;
                write_numbers(&mut self.text, word, &values);
                if word == "v" && colors {
                    // Three more numbers are a colour. A single one is a weight for curves.
                    let after = rest.split_whitespace().skip(3).collect::<Vec<_>>().join(" ");
                    let color = if after.contains(' ') { numbers::<3>(&after)? } else { [1.0; 3] };
                    self.text.pop();
                    write_numbers(&mut self.text, "", &color);
                }
            }
            "vt" => {
                counts[1] += 1;
                // A texture can have one dimension only.
                let values = if rest.contains(char::is_whitespace) {
                    numbers::<2>(rest)?
                } else {
                    [numbers::<1>(rest)?[0], 0.0]
                };
                write_numbers(&mut self.text, "vt", &values);
            }
            "f" => {
                if rest.split_whitespace().nth(2).is_none() {
                    return Err("a face requires at least 3 corners".into());
                }
                self.text.push('f');
                for corner in rest.split_whitespace() {
                    let [v, vt, vn] =
                        place(corner, *counts, totals).ok_or_else(|| format!("{corner} isn't a valid face corner"))?;
                    // The first UV and normal of the clean text are not of the file.
                    let _ = write!(self.text, " {v}/{}/{}", vt + 1, vn + 1);
                }
                self.text.push('\n');
            }
            "o" => {
                let _ = writeln!(self.text, "o {}", self.objects.len());
                self.objects.push(rest.into());
            }
            "usemtl" if rest.is_empty() => return Err("a material has no name".into()),
            "usemtl" => {
                let _ = writeln!(self.text, "usemtl {rest}");
                if !self.materials.contains(rest) {
                    self.materials.insert(rest.into());
                }
            }
            "mtllib" => self.libraries.push(rest.into()),
            _ => {}
        }
        Ok(())
    }
}

fn numbers<const N: usize>(text: &str) -> Result<[f32; N], String> {
    let mut words = text.split_whitespace();
    let mut values = [0.0; N];
    for value in &mut values {
        let word = words.next().ok_or_else(|| format!("expected {N} numbers"))?;
        *value = word.parse().ok().filter(|v: &f32| v.is_finite()).ok_or_else(|| format!("{word} isn't a number"))?;
    }
    Ok(values)
}

fn write_numbers(text: &mut String, word: &str, values: &[f32]) {
    text.push_str(word);
    for value in values {
        let _ = write!(text, " {value:e}");
    }
    text.push('\n');
}

/// Position, UV and normal of a corner, counted from 1 for the first in the file. 0 stands for none.
fn place(corner: &str, counts: [i64; 3], totals: [i64; 3]) -> Option<[i64; 3]> {
    let mut places = [0; 3];
    for (kind, part) in corner.split('/').enumerate() {
        let place = places.get_mut(kind)?;
        if part.is_empty() {
            continue;
        }
        let index: i64 = part.parse().ok()?;
        // Negative ones count back from the last one so far.
        let index = if index < 0 { counts[kind].checked_add(index)?.checked_add(1)? } else { index };
        *place = (1..=totals[kind]).contains(&index).then_some(index)?;
    }
    (places[0] > 0).then_some(places)
}

/// Puts one part with one material behind the others.
fn append(
    mesh: &mut TriMesh,
    part: &tobj::Mesh,
    slot: u8,
    lines: &mut impl Iterator<Item = usize>,
    warnings: &mut Vec<String>,
) -> Result<(), String> {
    let count = part.positions.len() / 3;
    let first = u32::try_from(mesh.positions.len()).ok().filter(|f| f.checked_add(count as u32).is_some());
    let first = first.ok_or("too many vertices")?;
    if part.texcoords.len() != count * 2 || part.normals.len() != count * 3 {
        return Err("the vertices have no UVs or normals".into());
    }
    let positions: Vec<Vec3> = part.positions.as_chunks().0.iter().copied().map(Vec3::from_array).collect();
    // OBJ counts V from the bottom of the picture, and glTF from the top.
    mesh.uvs.extend(part.texcoords.as_chunks::<2>().0.iter().map(|[u, v]| Vec2::new(*u, 1.0 - v)));
    mesh.normals.extend(part.normals.as_chunks().0.iter().map(|n| Vec3::from_array(*n).normalize_or_zero()));
    if !part.vertex_color.is_empty() {
        let byte = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
        let colors = part.vertex_color.as_chunks::<3>().0.iter().map(|[r, g, b]| [byte(*r), byte(*g), byte(*b), 255]);
        mesh.colors.get_or_insert_default().extend(colors);
    }

    let mut arities = part.face_arities.iter().map(|a| *a as usize);
    let mut cutter = Cutter::default();
    let mut rest = part.indices.as_slice();
    while !rest.is_empty() {
        // No list of sizes means that all faces are triangles.
        let (face, after) = rest.split_at_checked(arities.next().unwrap_or(3)).ok_or("unterminated face")?;
        rest = after;
        let line = lines.next().unwrap_or_default();
        if !cutter.cut(face, &positions) {
            warnings.push(format!("The face in line {line} is self-intersecting or has no area. Its triangles can overlap."));
        }
        // A corner that is named twice makes triangles that are only a line.
        let whole = |t: &&[u32; 3]| t[0] != t[1] && t[1] != t[2] && t[2] != t[0];
        mesh.indices.extend(cutter.triangles.iter().filter(whole).map(|t| t.map(|v| v + first)));
    }
    mesh.triangle_slots.resize(mesh.indices.len(), slot);
    mesh.positions.extend(positions);
    Ok(())
}

/// Cuts faces into triangles.
#[derive(Default)]
struct Cutter {
    earcut: earcut::Earcut<f32>,
    flat: Vec<[f32; 2]>,
    cut: Vec<u32>,
    triangles: Vec<[u32; 3]>,
}

impl Cutter {
    /// Fills `triangles`. Returns whether they cover the face, and nothing else.
    fn cut(&mut self, face: &[u32], positions: &[Vec3]) -> bool {
        self.triangles.clear();
        if let [a, b, c] = *face {
            self.triangles.push([a, b, c]);
            return true;
        }
        let at = |corner: usize| positions[face[corner % face.len()] as usize];
        // Newell's normal is that of the plane that fits all corners best. Its length is twice the area.
        let origin = at(0);
        let area = (1..face.len() - 1).map(|i| (at(i) - origin).cross(at(i + 1) - origin)).sum::<Vec3>();
        let Some(normal) = area.try_normalize() else {
            self.fan(face);
            return false;
        };
        let (right, up) = normal.any_orthonormal_pair();
        self.flat.clear();
        self.flat.extend((0..face.len()).map(|i| at(i) - origin).map(|p| [p.dot(right), p.dot(up)]));
        // A fan is right if it turns the same way everywhere. Its triangles then keep corners on straight edges.
        let turns = |i: usize| (at(i) - origin).cross(at(i + 1) - origin).dot(normal) >= 0.0;
        let bends = |i: usize| (at(i + 1) - at(i)).cross(at(i + 2) - at(i + 1)).dot(normal) >= 0.0;
        if (1..face.len() - 1).all(turns) && (0..face.len()).all(bends) {
            self.fan(face);
            return true;
        }
        if face.len() > MAX_CONCAVE {
            self.fan(face);
            return false;
        }
        self.cut.clear();
        self.earcut.earcut(self.flat.iter().copied(), &[] as &[u32], &mut self.cut);
        if self.cut.is_empty() {
            self.fan(face);
            return false;
        }
        let covers = earcut::deviation(self.flat.iter().copied(), &[] as &[u32], &self.cut) <= CROSSING;
        let mut used = vec![false; face.len()];
        for &[a, b, c] in self.cut.as_chunks().0 {
            [a, b, c].iter().for_each(|i| used[*i as usize] = true);
            let [p, q, r] = [a, b, c].map(|i| Vec2::from(self.flat[i as usize]));
            let [a, b, c] = [a, b, c].map(|i| face[i as usize]);
            // `right`, `up` and the normal are a right-handed frame.
            self.triangles.push(if (q - p).perp_dot(r - p) >= 0.0 { [a, b, c] } else { [a, c, b] });
        }
        // `earcut` leaves out corners on a straight edge. The face next to this one can use them, so without
        // a triangle there would be a crack.
        let Some(start) = used.iter().position(|u| *u) else { return false };
        let (mut last, mut skipped) = (start, None);
        for i in (start + 1..=start + face.len()).map(|i| i % face.len()) {
            if let Some(before) = skipped {
                self.triangles.push([face[last], face[before], face[i]]);
            }
            if used[i] {
                (last, skipped) = (i, None);
            } else {
                skipped = Some(i);
            }
        }
        covers
    }

    fn fan(&mut self, face: &[u32]) {
        self.triangles.extend(face.windows(2).skip(1).map(|edge| [face[0], edge[0], edge[1]]));
    }
}

/// All material libraries in one clean text.
fn read_libraries(
    name: &str,
    libraries: &[String],
    files: &dyn ImportFiles,
    model: &mut ImportedModel,
) -> Result<String, ImportError> {
    let mut clean = String::new();
    let mut known = HashSet::new();
    let mut read = |path: &str| -> Result<std::io::Result<()>, ImportError> {
        let path =
            inside(files.folder(), path).map_err(|message| ImportError::Damaged { name: name.into(), message })?;
        if known.contains(&path) {
            return Ok(Ok(()));
        }
        Ok(files.read(&path).map(|bytes| {
            clean_library(&path, &String::from_utf8_lossy(&bytes), &mut clean, &mut model.warnings);
            known.insert(path);
        }))
    };
    let mut missing = BTreeSet::new();
    for line in libraries.iter().filter(|l| !l.is_empty()) {
        // One line can name several libraries, but most programs also write names with spaces as they are.
        if read(line)?.is_ok() {
            continue;
        }
        for path in line.split_whitespace() {
            if let Err(error) = read(path)? {
                missing.insert(format!("Material library {path} cannot be read: {error}."));
            }
        }
    }
    model.warnings.extend(missing);
    Ok(clean)
}

/// Keeps the lines of an MTL that `tobj` can read. The others give a warning.
fn clean_library(path: &str, text: &str, clean: &mut String, warnings: &mut Vec<String>) {
    // What comes before the first name belongs to no material.
    let mut named = false;
    for (number, line) in lines(text) {
        let (word, rest) = split_word(&line);
        let good = match word {
            "newmtl" => {
                named = !rest.is_empty();
                named.then(|| rest.to_owned())
            }
            // A single number is a grey.
            "Kd" | "Ke" => numbers::<3>(rest)
                .or_else(|_| numbers::<1>(rest).map(|[v]| [v; 3]))
                .ok()
                .map(|[r, g, b]| format!("{r} {g} {b}")),
            // The number is the last word: `d -halo 0.5`.
            "Ns" | "Ni" | "d" | "Tr" | "Pr" | "Pm" => {
                rest.split_whitespace().last().and_then(|w| numbers::<1>(w).ok()).map(|[v]| v.to_string())
            }
            "map_Kd" | "map_Bump" | "map_bump" | "bump" | "norm" | "map_Ke" | "map_Pr" | "map_Pm" | "map_d" => {
                (!rest.is_empty()).then(|| rest.to_owned())
            }
            _ => continue,
        };
        match good {
            Some(rest) if named => {
                let _ = writeln!(clean, "{word} {rest}");
            }
            _ => warnings.push(format!("{path}, line {number}: {word} is damaged.")),
        }
    }
}

/// The file name of a texture and its `-bm`, without the other options.
fn texture(line: &str) -> (String, f32) {
    let mut words = line.split_whitespace().peekable();
    let mut strength = 1.0;
    while let Some(option) =
        words.next_if(|w| w.starts_with('-') && w[1..].starts_with(|c: char| c.is_ascii_alphabetic()))
    {
        // How many words can follow, and whether all of them are there.
        let (most, fixed) = match option {
            "-o" | "-s" | "-t" => (3, false),
            "-mm" => (2, true),
            _ => (1, true),
        };
        for _ in 0..most {
            let Some(value) = words.next_if(|w| fixed || w.parse::<f32>().is_ok()) else { break };
            if option == "-bm" {
                strength = value.parse().ok().filter(|v: &f32| v.is_finite()).unwrap_or(1.0);
            }
        }
    }
    (words.collect::<Vec<_>>().join(" "), strength)
}

fn read_material(
    from: &tobj::Material,
    used: bool,
    images: &mut Images<'_>,
    model: &mut ImportedModel,
) -> Result<ImportedMaterial, ImportError> {
    let other = |name: &str| from.unknown_param.get(name).map(String::as_str);
    let folder = images.folder();
    let number = |name: &str| other(name).and_then(|v| v.parse::<f32>().ok()).map(|v| v.clamp(0.0, 1.0));
    let mut read = |line: Option<&str>| match line.map(texture) {
        Some((path, _)) if used && !path.is_empty() => images.file(&path, model),
        _ => Ok(None),
    };
    let normal = other("norm").or(from.normal_texture.as_deref());
    let base_color_map = read(from.diffuse_texture.as_deref())?;
    let normal_map = read(normal)?;
    let emissive_map = read(other("map_Ke"))?;
    let (rough, metal) = (read(other("map_Pr"))?, read(other("map_Pm"))?);
    let orm_map = images.combine([None, rough.map(|i| (i, 0)), metal.map(|i| (i, 0))], model)?;
    // A cut-out is only possible through the alpha of the base colour.
    let path = |line: &Option<String>| line.as_deref().and_then(|line| inside(folder, &texture(line).0).ok());
    let cut_out = path(&from.dissolve_texture).is_some_and(|cut| path(&from.diffuse_texture) == Some(cut));
    if used && from.dissolve_texture.is_some() && !cut_out {
        model.warnings.push(format!("The opacity texture of {} isn't supported.", from.name));
    }
    let color = |c: Option<[f32; 3]>| c.map(Vec3::from);
    // Values above 1 are how exporters write bright lights.
    let glow =
        color(from.emissive).unwrap_or(if emissive_map.is_some() { Vec3::ONE } else { Vec3::ZERO }).max(Vec3::ZERO);
    let strength = glow.max_element().max(1.0);
    // The usual step from Blinn's exponent to the width of the highlight.
    let shine = from.shininess.map(|n| (2.0 / (n.max(0.0) + 2.0)).sqrt().sqrt());
    Ok(ImportedMaterial {
        name: from.name.clone(),
        base_color: color(from.diffuse).unwrap_or(Vec3::ONE).clamp(Vec3::ZERO, Vec3::ONE).extend(1.0),
        metallic: number("Pm").unwrap_or(if metal.is_some() { 1.0 } else { 0.0 }),
        roughness: number("Pr").unwrap_or(if rough.is_some() { 1.0 } else { shine.unwrap_or(1.0) }),
        emissive: glow / strength,
        emissive_strength: strength,
        normal_strength: normal.map_or(1.0, |n| texture(n).1),
        opacity: from.dissolve.map(|d| d.clamp(0.0, 1.0)).or(number("Tr").map(|t| 1.0 - t)).unwrap_or(1.0),
        ior: from.optical_density.filter(|n| *n >= 1.0).map_or(1.5, |n| n.min(5.0)),
        alpha_cutout: if cut_out { 0.5 } else { 0.0 },
        base_color_map,
        normal_map,
        orm_map,
        emissive_map,
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn area(points: &[Vec3], triangles: &[[u32; 3]]) -> Vec3 {
        triangles.iter().map(|t| t.map(|v| points[v as usize])).map(|[a, b, c]| (b - a).cross(c - a) / 2.0).sum()
    }

    #[test]
    fn concave_faces_keep_their_shape_direction_and_corners() {
        // An L with a corner in the middle of one straight edge, turned out of the axes.
        let turn = glam::Quat::from_euler(glam::EulerRot::XYZ, 0.4, 1.1, -0.3);
        let l = [(0., 0.), (1., 0.), (2., 0.), (2., 1.), (1., 1.), (1., 3.), (0., 3.)];
        let points: Vec<Vec3> = l.iter().map(|(x, y)| turn * Vec3::new(*x, *y, 5.0)).collect();
        for start in 0..l.len() as u32 {
            for reversed in [false, true] {
                let mut face: Vec<u32> = (0..7).map(|i| (i + start) % 7).collect();
                if reversed {
                    face.reverse();
                }
                let mut cutter = Cutter::default();
                assert!(cutter.cut(&face, &points));
                let normal = turn * if reversed { Vec3::NEG_Z } else { Vec3::Z };
                assert!((area(&points, &cutter.triangles) - normal * 4.0).length() < 1e-4);
                assert!(cutter.triangles.iter().all(|t| area(&points, &[*t]).dot(normal) > -1e-5));
                // Every edge of the face is there once, and every edge inside it once in each direction.
                let mut edges = HashMap::new();
                for t in &cutter.triangles {
                    (0..3).for_each(|i| *edges.entry((t[i], t[(i + 1) % 3])).or_insert(0) += 1);
                }
                let border: HashSet<_> = (0..7).map(|i| (face[i], face[(i + 1) % 7])).collect();
                assert!(edges.values().all(|n| *n == 1));
                assert!(border.iter().all(|e| edges.contains_key(e)));
                assert!(edges.keys().all(|e| border.contains(e) != edges.contains_key(&(e.1, e.0))));
            }
        }
    }

    #[test]
    fn faces_that_cross_themselves_are_noticed() {
        let points = |list: &[(f32, f32)]| list.iter().map(|(x, y)| Vec3::new(*x, *y, 0.0)).collect::<Vec<_>>();
        let star: Vec<_> = (0..5).map(|i| (i as f32 * 0.8 * std::f32::consts::PI).sin_cos()).collect();
        for shape in [
            points(&[(0., 0.), (1., 1.), (1., 0.), (0., 1.)]),
            points(&[(0., 0.), (3., 3.), (3., 0.), (0., 1.)]),
            points(&star),
        ] {
            let face: Vec<u32> = (0..shape.len() as u32).collect();
            assert!(!Cutter::default().cut(&face, &shape), "{shape:?}");
        }
    }

    #[test]
    fn texture_options_are_skipped() {
        assert_eq!(texture("a b.png"), ("a b.png".into(), 1.0));
        assert_eq!(texture("-bm 0.5 -o 1 2 -clamp on -mm 0 1 x-y.png"), ("x-y.png".into(), 0.5));
        assert_eq!(texture("-"), ("-".into(), 1.0));
    }
}
