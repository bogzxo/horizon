use std::collections::HashMap;

use glam::Vec4;

/// Custom properties from a Tiled map/layer/object/tile.
/// Names are case-insensitive. Getters return a default when missing or mistyped.
#[derive(Clone, Debug, Default)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct TileMapProperties {
    #[serde(serialize_with = "serialize_ordered")]
    entries: HashMap<String, PropertyValue>,
    directory: String,
}

#[derive(Clone, Debug)]
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) enum PropertyValue {
    String(String),
    Int(i64),
    Float(f32),
    Bool(bool),
    Color(Vec4),
    File(String),
    Object(i64),
    Class(#[serde(serialize_with = "serialize_ordered")] HashMap<String, PropertyValue>),
}

impl TileMapProperties {
    pub fn empty() -> Self {
        Self::default()
    }

    pub(crate) fn new(entries: HashMap<String, PropertyValue>, directory: String) -> Self {
        Self { entries, directory }
    }

    pub(crate) fn with_fallback(
        mut entries: HashMap<String, PropertyValue>,
        directory: String,
        fallback: &TileMapProperties,
    ) -> Self {
        // fallback values are used when the object doesn't specify its own.
        let mut merged = fallback.entries.clone();
        for (k, v) in entries.drain() {
            // Names are case-insensitive (C# keeps them in an `OrdinalIgnoreCase` dictionary), so
            // an own `oneway` replaces the `OneWay` of a template or tile instead of sitting next to it.
            merged.retain(|existing, _| !existing.eq_ignore_ascii_case(&k));
            merged.insert(k, v);
        }
        Self {
            entries: merged,
            directory,
        }
    }

    fn get(&self, name: &str) -> Option<&PropertyValue> {
        if let Some(v) = self.entries.get(name) {
            return Some(v);
        }
        // case-insensitive fallback
        let lower = name.to_ascii_lowercase();
        self.entries
            .iter()
            .find(|(k, _)| k.to_ascii_lowercase() == lower)
            .map(|(_, v)| v)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.entries.keys().map(String::as_str)
    }

    pub fn has(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    pub fn get_string(&self, name: &str, otherwise: &str) -> String {
        match self.get(name) {
            Some(PropertyValue::String(s)) | Some(PropertyValue::File(s)) => s.clone(),
            Some(PropertyValue::Bool(b)) => if *b { "true" } else { "false" }.to_owned(),
            Some(PropertyValue::Int(n)) => n.to_string(),
            Some(PropertyValue::Float(n)) => format_float(*n),
            Some(PropertyValue::Object(n)) => n.to_string(),
            Some(PropertyValue::Color(c)) => format_color(*c),
            Some(PropertyValue::Class(_)) => otherwise.to_owned(),
            None => otherwise.to_owned(),
        }
    }

    pub fn try_get_string(&self, name: &str) -> Option<String> {
        if self.has(name) {
            Some(self.get_string(name, ""))
        } else {
            None
        }
    }

    pub fn get_bool(&self, name: &str, otherwise: bool) -> bool {
        match self.get(name) {
            Some(PropertyValue::Bool(b)) => *b,
            Some(PropertyValue::Int(n)) => *n != 0,
            Some(PropertyValue::String(s)) => match s.trim().to_ascii_lowercase().as_str() {
                "true" => true,
                "false" => false,
                _ => otherwise,
            },
            _ => otherwise,
        }
    }

    pub fn get_float(&self, name: &str, otherwise: f32) -> f32 {
        self.try_get_float(name).unwrap_or(otherwise)
    }

    pub fn get_int(&self, name: &str, otherwise: i32) -> i32 {
        self.try_get_float(name)
            .map(|v| v as i32)
            .unwrap_or(otherwise)
    }

    pub fn try_get_float(&self, name: &str) -> Option<f32> {
        match self.get(name) {
            Some(PropertyValue::Float(n)) => Some(*n),
            Some(PropertyValue::Int(n)) => Some(*n as f32),
            Some(PropertyValue::String(s)) => s.trim().parse::<f32>().ok(),
            _ => None,
        }
    }

    pub fn get_color(&self, name: &str, otherwise: Vec4) -> Vec4 {
        match self.get(name) {
            Some(PropertyValue::Color(c)) => *c,
            Some(PropertyValue::String(s)) => parse_color(s).unwrap_or(otherwise),
            _ => otherwise,
        }
    }

    /// Resolves a file property path relative to the map/tileset directory.
    /// Returns empty string if missing.
    pub fn get_file(&self, name: &str) -> String {
        let file = self.get_string(name, "");
        if file.is_empty() {
            return String::new();
        }
        resolve_path(&self.directory, &file)
    }

    pub fn get_object(&self, name: &str) -> i32 {
        match self.get(name) {
            Some(PropertyValue::Object(n)) => *n as i32,
            _ => self.get_int(name, 0),
        }
    }

    pub fn get_class(&self, name: &str) -> TileMapProperties {
        match self.get(name) {
            Some(PropertyValue::Class(members)) => {
                TileMapProperties::new(members.clone(), self.directory.clone())
            }
            _ => TileMapProperties::empty(),
        }
    }
}

pub(crate) fn resolve_path(directory: &str, file: &str) -> String {
    let file = file.replace('\\', "/");
    let base = directory.replace('\\', "/");
    let joined = if base.is_empty() {
        file
    } else {
        format!("{base}/{file}")
    };
    tidy_path(&joined)
}

/// Fold `.` and `..` segments and normalize slashes without touching the filesystem.
/// Preserves a leading slash.
pub fn tidy_path(path: &str) -> String {
    let replaced = path.replace('\\', "/");
    let is_abs = replaced.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in replaced.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            if let Some(last) = parts.last() {
                if *last != ".." {
                    parts.pop();
                    continue;
                }
            }
            // keep leading .. for relative paths
            if !is_abs {
                parts.push("..");
            }
            continue;
        }
        parts.push(part);
    }
    let joined = parts.join("/");
    if is_abs { format!("/{joined}") } else { joined }
}

pub(crate) fn format_float(v: f32) -> String {
    // keep it simple and stable
    if (v - v.round()).abs() < 0.000001 {
        format!("{}", v as i64)
    } else {
        let mut s = format!("{v}");
        // trim excessive precision noise a bit
        if s.contains('.') {
            while s.ends_with('0') {
                s.pop();
            }
            if s.ends_with('.') {
                s.pop();
            }
        }
        s
    }
}

fn format_color(c: Vec4) -> String {
    let a = (c.w.clamp(0.0, 1.0) * 255.0).round() as u8;
    let r = (c.x.clamp(0.0, 1.0) * 255.0).round() as u8;
    let g = (c.y.clamp(0.0, 1.0) * 255.0).round() as u8;
    let b = (c.z.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{a:02x}{r:02x}{g:02x}{b:02x}")
}

pub(crate) fn parse_color(s: &str) -> Option<Vec4> {
    let s = s.trim();
    let hex = s.strip_prefix('#')?;
    match hex.len() {
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()? as f32 / 255.0;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()? as f32 / 255.0;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()? as f32 / 255.0;
            Some(Vec4::new(r, g, b, 1.0))
        }
        8 => {
            let a = u8::from_str_radix(&hex[0..2], 16).ok()? as f32 / 255.0;
            let r = u8::from_str_radix(&hex[2..4], 16).ok()? as f32 / 255.0;
            let g = u8::from_str_radix(&hex[4..6], 16).ok()? as f32 / 255.0;
            let b = u8::from_str_radix(&hex[6..8], 16).ok()? as f32 / 255.0;
            Some(Vec4::new(r, g, b, a))
        }
        _ => None,
    }
}

pub(crate) fn parse_properties(
    node: roxmltree::Node<'_, '_>,
    directory: &str,
) -> HashMap<String, PropertyValue> {
    let mut out = HashMap::new();
    let Some(props) = node.children().find(|n| n.has_tag_name("properties")) else {
        return out;
    };
    for p in props.children().filter(|n| n.has_tag_name("property")) {
        let Some(name) = p.attribute("name") else {
            continue;
        };
        let prop_type = p.attribute("type").unwrap_or("string");
        let raw_value = p.attribute("value");
        let value = match prop_type {
            "bool" => {
                PropertyValue::Bool(parse_bool(raw_value.unwrap_or(p.text().unwrap_or("false"))))
            }
            "int" => PropertyValue::Int(raw_value.unwrap_or("0").parse().unwrap_or(0)),
            "float" => PropertyValue::Float(raw_value.unwrap_or("0").parse().unwrap_or(0.0)),
            "color" => PropertyValue::Color(
                parse_color(raw_value.unwrap_or("#00000000")).unwrap_or(Vec4::ZERO),
            ),
            "file" => PropertyValue::File(raw_value.unwrap_or("").to_owned()),
            "object" => PropertyValue::Object(raw_value.unwrap_or("0").parse().unwrap_or(0)),
            "class" => {
                let mut members = HashMap::new();
                // class properties may have nested <properties>
                if let Some(inner) = p.children().find(|n| n.has_tag_name("properties")) {
                    for m in inner.children().filter(|n| n.has_tag_name("property")) {
                        if let Some(mname) = m.attribute("name") {
                            // simple nested parse
                            let mtype = m.attribute("type").unwrap_or("string");
                            let mval = m.attribute("value").unwrap_or("");
                            members.insert(mname.to_owned(), parse_scalar(mtype, mval, directory));
                        }
                    }
                }
                PropertyValue::Class(members)
            }
            _ => {
                // string or enum or default: value attr or text content
                let v = raw_value
                    .map(str::to_owned)
                    .or_else(|| p.text().map(str::to_owned))
                    .unwrap_or_default();
                PropertyValue::String(v)
            }
        };
        // store with original name; lookup is case-insensitive
        out.insert(name.to_owned(), value);
    }
    out
}

fn parse_scalar(prop_type: &str, raw: &str, _directory: &str) -> PropertyValue {
    match prop_type {
        "bool" => PropertyValue::Bool(parse_bool(raw)),
        "int" => PropertyValue::Int(raw.parse().unwrap_or(0)),
        "float" => PropertyValue::Float(raw.parse().unwrap_or(0.0)),
        "color" => PropertyValue::Color(parse_color(raw).unwrap_or(Vec4::ZERO)),
        "file" => PropertyValue::File(raw.to_owned()),
        "object" => PropertyValue::Object(raw.parse().unwrap_or(0)),
        _ => PropertyValue::String(raw.to_owned()),
    }
}

pub(crate) fn parse_bool(s: &str) -> bool {
    matches!(s.trim().to_ascii_lowercase().as_str(), "true" | "1")
}

pub(crate) fn attr_f32(node: roxmltree::Node<'_, '_>, name: &str, default: f32) -> f32 {
    node.attribute(name)
        .and_then(|v| v.parse::<f32>().ok())
        .unwrap_or(default)
}

pub(crate) fn attr_i32(node: roxmltree::Node<'_, '_>, name: &str, default: i32) -> i32 {
    node.attribute(name)
        .and_then(|v| v.parse::<i32>().ok())
        .unwrap_or(default)
}

pub(crate) fn attr_u32(node: roxmltree::Node<'_, '_>, name: &str, default: u32) -> u32 {
    node.attribute(name)
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(default)
}

pub(crate) fn attr_bool(node: roxmltree::Node<'_, '_>, name: &str, default: bool) -> bool {
    node.attribute(name).map(parse_bool).unwrap_or(default)
}


pub(crate) fn serialize_ordered<K: Ord + serde::Serialize, V: serde::Serialize, S: serde::Serializer>(
    map: &HashMap<K, V>, serializer: S,
) -> Result<S::Ok, S::Error> {
    let ordered: std::collections::BTreeMap<_, _> = map.iter().collect();
    serde::Serialize::serialize(&ordered, serializer)
}
