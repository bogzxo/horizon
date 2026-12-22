//! `ContentDecodeTests.AMapFindsItsTileSetsTemplatesAndImagesInOtherFoldersOfThePackage`: a map
//! read out of a package, nothing of it on the disk.
#![cfg(feature = "content")]

use horizon_content::MemorySource;
use horizon_tilemap::{TileMap, TileMapShape};

const TILESET: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<tileset version="1.10" name="stone" tilewidth="16" tileheight="16" tilecount="6" columns="3">
 <image source="../images/stone.png" width="48" height="32"/>
</tileset>"#;

const TEMPLATE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<template>
 <object type="light">
  <properties>
   <property name="light_radius" type="float" value="120"/>
  </properties>
  <point/>
 </object>
</template>"#;

const MAP: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<map version="1.10" orientation="orthogonal" renderorder="right-down" width="2" height="2" tilewidth="16" tileheight="16" infinite="0" nextlayerid="3" nextobjectid="2">
 <properties>
  <property name="next" type="file" value="../other/next.tmx"/>
 </properties>
 <tileset firstgid="1" source="../../shared/sets/stone.tsx"/>
 <layer id="1" name="ground" width="2" height="2">
  <data encoding="csv">
1,2,
3,4
</data>
 </layer>
 <objectgroup id="2" name="things">
  <object id="1" template="../../shared/objects/lamp.tx" x="8" y="8"/>
 </objectgroup>
</map>"#;

fn package() -> MemorySource {
    MemorySource::from_entries([
        ("Assets/maps/town/town.tmx", MAP.as_bytes().to_vec()),
        ("Assets/shared/sets/stone.tsx", TILESET.as_bytes().to_vec()),
        (
            "Assets/shared/objects/lamp.tx",
            TEMPLATE.as_bytes().to_vec(),
        ),
        ("Assets/shared/images/stone.png", vec![0u8; 8]),
    ])
    .unwrap()
}

#[test]
fn a_map_finds_its_tile_sets_templates_and_images_in_other_folders_of_the_package() {
    let map = TileMap::load_from_content(&package(), "Assets/maps/town/town.tmx").unwrap();

    assert!(
        map.image_paths()
            .any(|p| p == "Assets/shared/images/stone.png"),
        "{:?}",
        map.image_paths().collect::<Vec<_>>()
    );
    assert_eq!(map.objects.len(), 1);
    let lamp = &map.objects[0];
    assert_eq!(lamp.class, "light");
    assert_eq!(lamp.shape, TileMapShape::Point);
    assert_eq!(lamp.properties.get_float("light_radius", 0.0), 120.0);
    assert_eq!(
        map.properties.get_file("next").replace('\\', "/"),
        "Assets/maps/other/next.tmx"
    );
    assert_eq!(
        map.resolve_tile(1).unwrap().image_path,
        "Assets/shared/images/stone.png"
    );
}

#[test]
fn a_package_without_the_tile_set_says_so_rather_than_half_loading() {
    let mut source = package();
    assert!(source.remove("Assets/shared/sets/stone.tsx"));
    assert!(TileMap::load_from_content(&source, "Assets/maps/town/town.tmx").is_err());
}
