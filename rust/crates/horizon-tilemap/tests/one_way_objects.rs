//! Which colliders of a tile map are platforms (landed on from above, passed through every other way),
//! loaded through the real parser (`TileMap::parse_xml_with`, templates and tile sets from memory).
//!
//! C# reference, `Horizon/Rendering/2D/Tiling/TileMap.cs` `BuildColliders`:
//!
//! * the tiles of a collidable layer that says `OneWay` come back as platforms, merged among
//!   themselves and never with a wall (`Merge(solid, .., oneWay: false)`, `Merge(platforms, ..,
//!   oneWay: true)`), and the same for the tiles that are solid by their own `collidable` property;
//! * the rectangles of a collidable object layer come back as `new TileMapBox(found.Min,
//!   found.Size)`, so **never** one way: C# reads `OneWay` of the layer only for tiles and not at
//!   all on an object;
//! * `TileMapLayer.IsOneWay = properties.GetBool("OneWay")`, `TileMapProperties.GetBool` takes a
//!   bool, an int (non zero) or a string `bool.TryParse` accepts, names do not mind their case, and
//!   an object's properties are its own over its template's over its tile's.
//!
//! The Rust object branch is wider on purpose and these tests pin what it is: an object is a
//! platform if its layer says `OneWay` **or** the object does (`OneWay` read as the layer's
//! property is, from its own, its template's or its tile's properties). The object's flag can make
//! a platform of a wall but cannot make a wall of a platform layer. The C# has no such thing, so a
//! map that sets it on an object layer is solid in C# and a platform here, see
//! `docs/coverage/tilemap-one-way.md`. No map that ships has the property on an object layer.

use std::path::PathBuf;

use glam::Vec2;
use horizon_tilemap::{
    TileCollisionShape, TileMap, TileMapBox, TileMapCollider, TileMapError, TileMapObject,
};

// ---------------------------------------------------------------------------------------------
// The map of objects
// ---------------------------------------------------------------------------------------------

/// Every object is 16 x 16 in a row of its own layer, 16 pixels from the one before it, so the
/// box of an object is told from the others by where it is. Names say what is under test.
const OBJECT_MAP: &str = r##"<?xml version="1.0" encoding="UTF-8"?>
<map version="1.10" orientation="orthogonal" renderorder="right-down" width="16" height="8" tilewidth="16" tileheight="16" infinite="0" nextlayerid="9" nextobjectid="60">
 <tileset firstgid="1" name="ledge" tilewidth="16" tileheight="16" tilecount="2" columns="2">
  <image source="ledge.png" width="32" height="16"/>
  <tile id="0">
   <properties>
    <property name="OneWay" type="bool" value="true"/>
   </properties>
  </tile>
 </tileset>
 <objectgroup id="1" name="plain">
  <properties>
   <property name="IsCollidable" type="bool" value="true"/>
  </properties>
  <object id="1" name="default" x="0" y="0" width="16" height="16"/>
  <object id="2" name="bool_true" x="16" y="0" width="16" height="16">
   <properties><property name="OneWay" type="bool" value="true"/></properties>
  </object>
  <object id="3" name="bool_false" x="32" y="0" width="16" height="16">
   <properties><property name="OneWay" type="bool" value="false"/></properties>
  </object>
  <object id="4" name="int_one" x="48" y="0" width="16" height="16">
   <properties><property name="OneWay" type="int" value="1"/></properties>
  </object>
  <object id="5" name="int_zero" x="64" y="0" width="16" height="16">
   <properties><property name="OneWay" type="int" value="0"/></properties>
  </object>
  <object id="6" name="string_true" x="80" y="0" width="16" height="16">
   <properties><property name="OneWay" value="True"/></properties>
  </object>
  <object id="7" name="string_garbage" x="96" y="0" width="16" height="16">
   <properties><property name="OneWay" value="yes"/></properties>
  </object>
  <object id="8" name="lower_case" x="112" y="0" width="16" height="16">
   <properties><property name="oneway" type="bool" value="true"/></properties>
  </object>
  <object id="9" name="float_one" x="128" y="0" width="16" height="16">
   <properties><property name="OneWay" type="float" value="1"/></properties>
  </object>
  <object id="25" name="int_neg_one" x="144" y="0" width="16" height="16">
   <properties><property name="OneWay" type="int" value="-1"/></properties>
  </object>
  <object id="26" name="string_false" x="160" y="0" width="16" height="16">
   <properties><property name="OneWay" value="False"/></properties>
  </object>
  <object id="27" name="one_way_platform_ignored" x="176" y="0" width="16" height="16">
   <properties><property name="OneWayPlatform" type="bool" value="true"/></properties>
  </object>
 </objectgroup>
 <objectgroup id="2" name="platforms">
  <properties>
   <property name="IsCollidable" type="bool" value="true"/>
   <property name="OneWay" type="bool" value="true"/>
  </properties>
  <object id="10" name="layer_says" x="0" y="16" width="16" height="16"/>
  <object id="11" name="layer_wins" x="16" y="16" width="16" height="16">
   <properties><property name="OneWay" type="bool" value="false"/></properties>
  </object>
 </objectgroup>
 <objectgroup id="3" name="inert">
  <properties>
   <property name="OneWay" type="bool" value="true"/>
  </properties>
  <object id="12" name="not_collidable" x="0" y="32" width="16" height="16">
   <properties><property name="OneWay" type="bool" value="true"/></properties>
  </object>
 </objectgroup>
 <objectgroup id="4" name="templated">
  <properties>
   <property name="IsCollidable" type="bool" value="true"/>
  </properties>
  <object id="13" name="tpl_default" template="one_way.tx" x="0" y="48"/>
  <object id="14" name="tpl_override_false" template="one_way.tx" x="16" y="48">
   <properties><property name="OneWay" type="bool" value="false"/></properties>
  </object>
  <object id="15" name="tpl_plain" template="plain.tx" x="32" y="48"/>
  <object id="16" name="tpl_plain_true" template="plain.tx" x="48" y="48">
   <properties><property name="OneWay" type="bool" value="true"/></properties>
  </object>
 </objectgroup>
 <objectgroup id="5" name="tiles_as_objects">
  <properties>
   <property name="IsCollidable" type="bool" value="true"/>
  </properties>
  <object id="17" name="tile_inherits" gid="1" x="0" y="80" width="16" height="16"/>
  <object id="18" name="tile_overrides" gid="1" x="16" y="80" width="16" height="16">
   <properties><property name="OneWay" type="bool" value="false"/></properties>
  </object>
  <object id="19" name="tile_plain" gid="2" x="32" y="80" width="16" height="16"/>
  <object id="28" name="tpl_tile_false" template="plain_false.tx" gid="1" x="48" y="80" width="16" height="16"/>
  <object id="29" name="tpl_tile_true" template="plain_false.tx" gid="1" x="64" y="80" width="16" height="16">
   <properties><property name="OneWay" type="bool" value="true"/></properties>
  </object>
 </objectgroup>
 <group id="7" name="one_way_group">
  <properties>
   <property name="OneWay" type="bool" value="true"/>
  </properties>
  <objectgroup id="8" name="child_plain">
   <properties>
    <property name="IsCollidable" type="bool" value="true"/>
   </properties>
   <object id="30" name="group_does_not_propagate" x="0" y="112" width="16" height="16"/>
  </objectgroup>
 </group>
 <objectgroup id="6" name="shapes">
  <properties>
   <property name="IsCollidable" type="bool" value="true"/>
  </properties>
  <object id="20" name="ellipse" x="0" y="96" width="16" height="16">
   <properties><property name="OneWay" type="bool" value="true"/></properties>
   <ellipse/>
  </object>
  <object id="21" name="polygon" x="32" y="96">
   <properties><property name="OneWay" type="bool" value="true"/></properties>
   <polygon points="0,0 16,0 16,16"/>
  </object>
  <object id="22" name="polyline" x="64" y="96">
   <properties><property name="OneWay" type="bool" value="true"/></properties>
   <polyline points="0,0 16,16"/>
  </object>
  <object id="23" name="point" x="96" y="104">
   <properties><property name="OneWay" type="bool" value="true"/></properties>
   <point/>
  </object>
  <object id="24" name="turned" x="128" y="96" width="32" height="16" rotation="90">
   <properties><property name="OneWay" type="bool" value="true"/></properties>
  </object>
 </objectgroup>
</map>
"##;

/// What the loader is given for `one_way.tx` and `plain.tx`, a template is the object with what
/// Tiled saved of it (the size here and a property of its own).
fn read_external(path: &str) -> Result<String, TileMapError> {
    let body = if path.ends_with("one_way.tx") {
        r#"<?xml version="1.0" encoding="UTF-8"?>
<template>
 <object name="from_template" width="16" height="16">
  <properties>
   <property name="OneWay" type="bool" value="true"/>
  </properties>
 </object>
</template>
"#
    } else if path.ends_with("plain_false.tx") {
        r#"<?xml version="1.0" encoding="UTF-8"?>
<template>
 <object name="from_template" width="16" height="16">
  <properties>
   <property name="OneWay" type="bool" value="false"/>
  </properties>
 </object>
</template>
"#
    } else if path.ends_with("plain.tx") {
        r#"<?xml version="1.0" encoding="UTF-8"?>
<template>
 <object name="from_template" width="16" height="16"/>
</template>
"#
    } else {
        return Err(TileMapError::Io(format!("{path}: not part of the test")));
    };
    Ok(body.to_owned())
}

fn parse(xml: &str) -> TileMap {
    TileMap::parse_xml_with(xml, "maps", "maps/test.tmx", &mut read_external)
        .expect("the test map is a map")
}

fn object<'a>(map: &'a TileMap, name: &str) -> &'a TileMapObject {
    map.find_object(name)
        .unwrap_or_else(|| panic!("object '{name}' is in the map"))
}

/// The one box that sits where `object` does, and whether it is a platform. `None` for an object
/// that gave no box, a panic for one that gave two.
fn flag_of(boxes: &[TileMapBox], object: &TileMapObject) -> Option<bool> {
    let found: Vec<&TileMapBox> = boxes
        .iter()
        .filter(|b| {
            b.min.distance(object.min()) < 0.01 && b.size.distance(object.size) < 0.01
        })
        .collect();
    assert!(
        found.len() <= 1,
        "{}: {} boxes where it is",
        object.name,
        found.len()
    );
    found.first().map(|b| b.one_way)
}

/// Each rectangle or tile object of the map and whether it is a platform, the first nine objects
/// of the layer `plain` first.
const RECTANGLES: [(&str, bool); 24] = [
    // No property is not one way, a property of the object is read as a bool, an int or a
    // string, whatever its case, the way `TileMapProperties.GetBool` of C# does.
    ("default", false),
    ("bool_true", true),
    ("bool_false", false),
    ("int_one", true),
    ("int_zero", false),
    ("int_neg_one", true),
    ("string_true", true),
    ("string_false", false),
    ("string_garbage", false),
    ("lower_case", true),
    // A float is not one of the three C# reads, so it is not a flag.
    ("float_one", false),
    // `OneWayPlatform` is not a tile map property in C# or Rust.
    ("one_way_platform_ignored", false),
    // The layer says it, and an object cannot take that back.
    ("layer_says", true),
    ("layer_wins", true),
    // A parent group's `OneWay` is not inherited by a child object layer.
    ("group_does_not_propagate", false),
    // A template's property is the object's own unless the object says otherwise.
    ("tpl_default", true),
    ("tpl_override_false", false),
    ("tpl_plain", false),
    ("tpl_plain_true", true),
    // The property of a tile is what its object has when neither template nor object says.
    ("tile_inherits", true),
    ("tile_overrides", false),
    ("tile_plain", false),
    ("tpl_tile_false", false),
    ("tpl_tile_true", true),
];

#[test]
fn an_object_is_a_platform_by_its_own_or_its_templates_or_its_tiles_one_way_or_by_its_layer() {
    let map = parse(OBJECT_MAP);
    let boxes = map.build_colliders(None);
    for (name, platform) in RECTANGLES {
        assert_eq!(
            flag_of(&boxes, object(&map, name)),
            Some(platform),
            "{name}"
        );
    }
}

#[test]
fn only_rectangles_and_tiles_of_collidable_layers_are_boxes_and_a_turned_one_is_its_bounds() {
    let map = parse(OBJECT_MAP);
    let boxes = map.build_colliders(None);
    // The 18 above and the turned rectangle. Nothing for the ellipse, the polygon, the polyline,
    // the point (C# only takes `Rectangle` and `Tile`) and nothing for the object of a layer
    // that is not collidable, even with `OneWay` of its own and on its layer.
    assert_eq!(boxes.len(), RECTANGLES.len() + 1, "{boxes:#?}");
    assert_eq!(flag_of(&boxes, object(&map, "not_collidable")), None);

    // C# gives `found.Min` and `found.Size` of an object turned or not, here the box that goes
    // round the turned one (a quarter turn of 32 x 16 is 16 x 32 about the same middle). That is
    // a Rust extension for something C# does not look at: `Rotation` is on the object.
    let turned = object(&map, "turned");
    assert!((turned.rotation_degrees_ccw + 90.0).abs() < 1e-3);
    let bounds = boxes
        .iter()
        .find(|b| (b.min + b.size * 0.5).distance(turned.position) < 0.01)
        .expect("the turned rectangle has a box about its middle");
    assert!(bounds.size.distance(Vec2::new(16.0, 32.0)) < 0.01, "{bounds:?}");
    assert!(bounds.one_way, "its own OneWay is read as the others' are");
}

#[test]
fn the_detailed_colliders_say_the_same_and_keep_the_shapes_the_boxes_do_not() {
    let map = parse(OBJECT_MAP);
    let colliders = map.build_colliders_detailed(None);

    // The rectangles and tiles are `Rect`s that sit where the boxes do and carry the same flag.
    for (name, platform) in RECTANGLES {
        let obj = object(&map, name);
        let found: Vec<&TileMapCollider> = colliders
            .iter()
            .filter(|c| {
                c.layer_name == obj.layer_name
                    && matches!(
                        c.shape,
                        TileCollisionShape::Rect { min, size }
                            if min.distance(obj.min()) < 0.01 && size.distance(obj.size) < 0.01
                    )
            })
            .collect();
        assert_eq!(found.len(), 1, "{name}");
        assert_eq!(found[0].one_way, platform, "{name}");
    }
    assert!(
        colliders.iter().all(|c| c.layer_name != "inert"),
        "a layer that is not collidable has no collider"
    );

    // The shapes: the ellipse, the polygon, the polyline and the turned rectangle (as the four
    // corners it has), in the order of the file, all with their own `OneWay`; the point is none.
    let shapes: Vec<&TileMapCollider> = colliders
        .iter()
        .filter(|c| c.layer_name == "shapes")
        .collect();
    assert_eq!(shapes.len(), 4, "{shapes:#?}");
    assert!(shapes.iter().all(|c| c.one_way));
    assert!(matches!(shapes[0].shape, TileCollisionShape::Ellipse { .. }));
    assert!(matches!(&shapes[1].shape, TileCollisionShape::Polygon(p) if p.len() == 3));
    assert!(matches!(&shapes[2].shape, TileCollisionShape::Polyline(p) if p.len() == 2));
    assert!(matches!(&shapes[3].shape, TileCollisionShape::Polygon(p) if p.len() == 4));
}

// ---------------------------------------------------------------------------------------------
// The tiles
// ---------------------------------------------------------------------------------------------

/// 6 x 4 tiles of 16: a wall of three on the top row and one on the second, a ledge of three
/// right under the wall (a layer that says `OneWay`), a layer that says `OneWay` but is not
/// collidable (its tile of the tile set that says `collidable` is solid anyway, the other is
/// nothing).
const TILE_MAP: &str = r##"<?xml version="1.0" encoding="UTF-8"?>
<map version="1.10" orientation="orthogonal" renderorder="right-down" width="6" height="4" tilewidth="16" tileheight="16" infinite="0" nextlayerid="6" nextobjectid="1">
 <tileset firstgid="1" name="tiles" tilewidth="16" tileheight="16" tilecount="2" columns="2">
  <image source="tiles.png" width="32" height="16"/>
  <tile id="1">
   <properties>
    <property name="collidable" type="bool" value="true"/>
   </properties>
  </tile>
 </tileset>
 <layer id="1" name="walls" width="6" height="4">
  <properties><property name="IsCollidable" type="bool" value="true"/></properties>
  <data encoding="csv">
1,1,1,0,0,0,
0,0,0,1,0,0,
0,0,0,0,0,0,
0,0,0,0,0,0
</data>
 </layer>
 <layer id="2" name="ledges" width="6" height="4">
  <properties>
   <property name="IsCollidable" type="bool" value="true"/>
   <property name="OneWay" type="bool" value="true"/>
  </properties>
  <data encoding="csv">
0,0,0,0,0,0,
1,1,1,0,0,0,
0,0,0,0,0,0,
0,0,0,0,0,0
</data>
 </layer>
 <layer id="3" name="ghost" width="6" height="4">
  <properties>
   <property name="OneWay" type="bool" value="true"/>
  </properties>
  <data encoding="csv">
0,0,0,0,0,0,
0,0,0,0,0,0,
1,1,0,0,0,0,
2,2,0,0,0,0
</data>
 </layer>
</map>
"##;

fn rect(min_x: f32, min_y: f32, width: f32, height: f32, one_way: bool) -> TileMapBox {
    TileMapBox {
        min: Vec2::new(min_x, min_y),
        size: Vec2::new(width, height),
        one_way,
    }
}

#[test]
fn the_tiles_of_a_one_way_layer_are_platforms_merged_among_themselves_and_never_with_a_wall() {
    let map = parse(TILE_MAP);
    let boxes = map.build_colliders(None);
    // The map is 64 high and the world counts up, so the top row's bottom edge is at 48. The wall
    // of three on it and the ledge of three right under it do not become one box of two rows, and
    // the tile of the wall layer beside the ledge on its row is a wall of its own.
    let expected = [
        rect(0.0, 48.0, 48.0, 16.0, false),
        rect(48.0, 32.0, 16.0, 16.0, false),
        rect(0.0, 32.0, 48.0, 16.0, true),
        // The layer `ghost` is not collidable, but it has a tile that says `collidable` and that is
        // as solid as a tile of a collidable layer is, a platform here as the layer says `OneWay`.
        // The other tile (the row above) is not solid at all.
        rect(0.0, 0.0, 32.0, 16.0, true),
    ];
    assert_eq!(boxes.len(), expected.len(), "{boxes:#?}");
    for want in expected {
        assert!(boxes.contains(&want), "{want:?} is not in {boxes:#?}");
    }
}

// ---------------------------------------------------------------------------------------------
// The maps that ship
// ---------------------------------------------------------------------------------------------

#[test]
fn nothing_of_the_town_of_the_c_sharp_checks_is_a_platform() {
    // The extension for objects changes no map that is there: the town of
    // `Horizon.Testing/Assets/examples/checks/tilemap` has no layer or object with `OneWay`, so
    // what C# makes of it (nothing is one way) is what Rust makes of it.
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../Horizon.Testing/Assets/examples/checks/tilemap/town.tmx");
    let map = TileMap::load(path).expect("town.tmx loads");
    let boxes = map.build_colliders(None);
    assert!(!boxes.is_empty());
    assert!(boxes.iter().all(|b| !b.one_way), "{boxes:#?}");
    assert!(
        map.build_colliders_detailed(None)
            .iter()
            .all(|c| !c.one_way)
    );
}
