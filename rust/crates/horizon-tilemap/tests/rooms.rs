use std::fs;
use std::path::PathBuf;

use glam::Vec2;
use horizon_tilemap::TileMapRooms;

fn temp_dir(name: &str) -> PathBuf {
    let mut p = std::env::temp_dir();
    let uniq = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    p.push(format!(
        "horizon-tilemap-tests-{name}-{}-{uniq}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    p
}

fn write_file(dir: &PathBuf, name: &str, content: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, content).unwrap();
    path
}

fn rows(width: i32, height: i32, f: impl Fn(i32, i32) -> i32) -> String {
    let mut out = Vec::new();
    for y in 0..height {
        let mut cols = Vec::new();
        for x in 0..width {
            cols.push(f(x, y).to_string());
        }
        out.push(cols.join(","));
    }
    out.join(",\n")
}

fn map_xml(width: i32, height: i32, name: &str, tiles: &str, objects: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<map version="1.10" orientation="orthogonal" renderorder="right-down" width="{width}" height="{height}" tilewidth="16" tileheight="16" infinite="0" nextlayerid="3" nextobjectid="3">
 <properties>
  <property name="name" value="{name}"/>
 </properties>
 <tileset firstgid="1" source="tiles.tsx"/>
 <layer id="1" name="walls" width="{width}" height="{height}">
  <properties>
   <property name="IsCollidable" type="bool" value="true"/>
  </properties>
  <data encoding="csv">
{tiles}
</data>
 </layer>
 <objectgroup id="2" name="things">
{objects}
 </objectgroup>
</map>
"#
    )
}

fn make_maps() -> (PathBuf, PathBuf) {
    let dir = temp_dir("rooms");
    write_file(
        &dir,
        "tiles.tsx",
        r#"<?xml version="1.0" encoding="UTF-8"?>
<tileset version="1.10" name="tiles" tilewidth="16" tileheight="16" tilecount="4" columns="2">
 <image source="tiles.png" width="32" height="32"/>
</tileset>
"#,
    );

    let street = map_xml(
        10,
        10,
        "Street",
        &rows(10, 10, |_x, y| if y == 0 { 1 } else { 0 }),
        r#"
  <object id="1" name="house" type="door" x="64" y="16" width="16" height="16">
   <properties>
    <property name="door" type="file" value="house.tmx"/>
    <property name="arrive" value="out"/>
    <property name="direction" value="up"/>
   </properties>
  </object>
  <object id="2" name="shed" type="door" x="128" y="48" width="16" height="16">
   <properties>
    <property name="door" type="file" value="house.tmx"/>
   </properties>
  </object>
"#,
    );
    let house = map_xml(
        6,
        4,
        "House",
        &rows(6, 4, |_x, y| if y == 0 { 2 } else { 0 }),
        r#"
  <object id="1" name="out" type="door" x="32" y="48" width="16" height="16">
   <properties>
    <property name="door" type="file" value="street.tmx"/>
    <property name="direction" value="down"/>
   </properties>
  </object>
"#,
    );
    let street_path = write_file(&dir, "street.tmx", &street);
    let _house_path = write_file(&dir, "house.tmx", &house);
    (dir, street_path)
}

#[test]
fn every_map_behind_a_door_is_read_and_every_door_knows_its_far_end() {
    let (_dir, street_path) = make_maps();
    let rooms = TileMapRooms::load(&street_path).unwrap();
    assert_eq!(rooms.rooms.len(), 2);
    assert_eq!(rooms.outside().name, "Street");
    assert_eq!(rooms.current, rooms.outside);

    let house = &rooms.rooms[1];
    assert_eq!(house.name, "House");
    assert_eq!(rooms.outside().doors.len(), 2);
    assert_eq!(house.doors.len(), 1);

    let front = rooms
        .outside()
        .doors
        .iter()
        .find(|d| d.name == "house")
        .unwrap();
    let shed = rooms
        .outside()
        .doors
        .iter()
        .find(|d| d.name == "shed")
        .unwrap();
    let mat = &house.doors[0];
    assert_eq!(front.leads_index, Some(1));
    assert_eq!(front.other_room_index, Some(1));
    assert_eq!(front.other_door_index, Some(0));
    assert_eq!(shed.other_room_index, Some(1));
    assert_eq!(shed.other_door_index, Some(0));
    assert_eq!(mat.other_room_index, Some(0));
    assert_eq!(
        mat.other_door_index,
        Some(
            rooms
                .outside()
                .doors
                .iter()
                .position(|d| d.name == "house")
                .unwrap()
        )
    );

    assert_eq!(front.direction, Vec2::new(0.0, 1.0));
    assert_eq!(mat.direction, Vec2::new(0.0, -1.0));
    assert_eq!(shed.direction, Vec2::ZERO);

    assert!((rooms.outside().map.opacity - 1.0).abs() < 0.001);
    assert!((house.map.opacity - 0.0).abs() < 0.001);
}

#[test]
fn directions_read_as_they_are_written() {
    assert_eq!(TileMapRooms::direction_of("Up"), Vec2::new(0.0, 1.0));
    assert_eq!(TileMapRooms::direction_of(" down "), Vec2::new(0.0, -1.0));
    assert_eq!(TileMapRooms::direction_of("left"), Vec2::new(-1.0, 0.0));
    assert_eq!(TileMapRooms::direction_of("east"), Vec2::new(1.0, 0.0));
    assert_eq!(TileMapRooms::direction_of(""), Vec2::ZERO);
    assert_eq!(TileMapRooms::direction_of("sideways"), Vec2::ZERO);
}

#[test]
fn resolve_is_relative_and_not_absolute() {
    assert_eq!(
        TileMapRooms::resolve("Assets/maps/town.tmx", "house.tmx"),
        "Assets/maps/house.tmx"
    );
    assert_eq!(
        TileMapRooms::resolve("Assets/maps/town.tmx", "../inside/house.tmx"),
        "Assets/inside/house.tmx"
    );
    assert_eq!(
        TileMapRooms::resolve("Assets\\maps\\town.tmx", ".\\house.tmx"),
        "Assets/maps/house.tmx"
    );
    assert_eq!(TileMapRooms::resolve("town.tmx", "house.tmx"), "house.tmx");
    assert_eq!(
        TileMapRooms::resolve("town.tmx", "../house.tmx"),
        "../house.tmx"
    );
}

#[test]
fn stepping_into_door_moves_to_house_and_back() {
    let (_dir, street_path) = make_maps();
    let mut rooms = TileMapRooms::load(&street_path).unwrap();
    rooms.fade_time = 0.2;
    let front_pos = rooms
        .outside()
        .doors
        .iter()
        .find(|d| d.name == "house")
        .unwrap()
        .position;
    let under = front_pos - Vec2::new(0.0, 20.0);
    assert!(rooms.walk(under).is_none());
    assert!(rooms.walk(under + Vec2::new(0.0, 8.0)).is_none());
    let through = rooms.walk(front_pos);
    assert!(through.is_some());
    let (room_idx, door_idx) = through.unwrap();
    assert_eq!(rooms.rooms[room_idx].doors[door_idx].name, "house");
    assert_eq!(rooms.current, 1); // house

    // standing there doesn't go straight back out
    let mat_landing = rooms.rooms[1].doors[0].landing(rooms.rooms[1].map.tile_size);
    assert!(rooms.walk(mat_landing).is_none());
    assert!(rooms.walk(mat_landing + Vec2::new(2.0, 0.0)).is_none());
    assert_eq!(rooms.current, 1);

    // stepping down onto mat goes back
    let mat_pos = rooms.rooms[1].doors[0].position;
    let back = rooms.walk(mat_pos);
    assert!(back.is_some());
    assert_eq!(rooms.current, 0);
}

#[test]
fn fades_update_over_time() {
    let (_dir, street_path) = make_maps();
    let mut rooms = TileMapRooms::load(&street_path).unwrap();
    rooms.fade_time = 0.2;
    let front_pos = rooms
        .outside()
        .doors
        .iter()
        .find(|d| d.name == "house")
        .unwrap()
        .position;
    rooms.walk(front_pos - Vec2::new(0.0, 10.0));
    rooms.walk(front_pos);
    // partway
    tick(&mut rooms, 0.1);
    assert!(rooms.rooms[1].map.opacity > 0.01 && rooms.rooms[1].map.opacity < 0.99);
    assert!(rooms.rooms[0].map.opacity > rooms.dim + 0.01 && rooms.rooms[0].map.opacity < 0.99);
    tick(&mut rooms, 0.3);
    assert!((rooms.rooms[1].map.opacity - 1.0).abs() < 0.05);
    assert!((rooms.rooms[0].map.opacity - rooms.dim).abs() < 0.05);
}

fn tick(rooms: &mut TileMapRooms, seconds: f32) {
    let step = 1.0 / 120.0;
    let mut t = 0.0;
    while t < seconds {
        rooms.update_state(step);
        t += step;
    }
}
