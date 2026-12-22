use horizon::prelude::Vec4;

use crate::orbits::{bind, bind_ellipse, lagrange_points};
use crate::units::{
    AU, Body, BodyKind, EARTH_MASS, EARTH_RADIUS, G_SI, JUPITER_MASS, LIGHT_SPEED, SOLAR_MASS,
    SOLAR_RADIUS, UnitSystem, star_color_from_temperature,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Preset {
    #[default]
    FigureEight,
    Lagrange,
    Chaotic,
    Pythagorean,
    Butterfly,
    SunEarthMoon,
    Trojans,
    AlphaCentauri,
    Kepler16,
    HillsEjection,
}

#[derive(Clone, Copy, Debug)]
pub struct PresetInfo {
    pub preset: Preset,
    pub key: &'static str,
    pub label: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub units: Option<UnitSystem>,
    pub time_scale: f64,
}

const RED: Vec4 = Vec4::new(1.0, 0.42, 0.12, 1.0);
const GREEN: Vec4 = Vec4::new(0.95, 0.9, 0.25, 1.0);
const BLUE: Vec4 = Vec4::new(0.3, 0.7, 1.0, 1.0);

/// Deterministic PRNG for reproducible preset initialization across native and Wasm.
pub struct DeterministicRng(u64);

impl DeterministicRng {
    pub fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    pub fn next_f64(&mut self) -> f64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        ((x >> 11) as f64) / ((1u64 << 53) as f64)
    }
}

pub fn all_presets() -> Vec<PresetInfo> {
    vec![
        PresetInfo {
            preset: Preset::FigureEight,
            key: "1",
            label: "Eight",
            title: "Figure-eight",
            description: "Three equal masses chasing each other round one figure eight (Chenciner and Montgomery 2000). Stable, and found in a computer first.",
            units: None,
            time_scale: 1.0,
        },
        PresetInfo {
            preset: Preset::Lagrange,
            key: "2",
            label: "Lagrange",
            title: "Lagrange's triangle",
            description: "An equilateral triangle turning rigidly (1772). Exact, but unstable for equal masses: the rounding of the numbers grows until it breaks up.",
            units: None,
            time_scale: 1.0,
        },
        PresetInfo {
            preset: Preset::Chaotic,
            key: "3",
            label: "Chaos",
            title: "Random start",
            description: "Three bodies thrown together at random. Almost every three body system ends like this: a close binary and one body flung away.",
            units: None,
            time_scale: 1.0,
        },
        PresetInfo {
            preset: Preset::Pythagorean,
            key: "4",
            label: "Pythag",
            title: "Burrau's problem",
            description: "Masses 3, 4 and 5 at rest on a 3-4-5 triangle (1913). Decades of close passes later, 4 and 5 leave as a binary and 3 is thrown out the other way.",
            units: None,
            time_scale: 2.0,
        },
        PresetInfo {
            preset: Preset::Butterfly,
            key: "5",
            label: "Flutter",
            title: "Butterfly I",
            description: "A periodic orbit of equal masses found by Suvakov and Dmitrasinovic (2013), period 6.24.",
            units: None,
            time_scale: 1.0,
        },
        PresetInfo {
            preset: Preset::SunEarthMoon,
            key: "6",
            label: "Moon",
            title: "Sun, Earth and Moon",
            description: "The real masses and orbits. A year is 6.3 time units. Follow the Earth (click it, then H) to see the Moon go round it, and how its path round the Sun never loops.",
            units: Some(UnitSystem::solar()),
            time_scale: 1.0,
        },
        PresetInfo {
            preset: Preset::Trojans,
            key: "7",
            label: "Trojans",
            title: "Jupiter's Trojans",
            description: "The Sun, Jupiter and asteroids led and trailed by it 60 degrees round its orbit, at L4 and L5. Press O for the frame turning with Jupiter: they wander on tadpoles about the points.",
            units: Some(UnitSystem::solar()),
            time_scale: 8.0,
        },
        PresetInfo {
            preset: Preset::AlphaCentauri,
            key: "8",
            label: "A Cen",
            title: "Alpha Centauri A and B",
            description: "The nearest stars, 1.08 and 0.91 Suns, on an 80 year ellipse 11 to 36 AU apart, with an Earth-like planet in A's habitable zone. B pulls at it every pass.",
            units: Some(UnitSystem::solar()),
            time_scale: 16.0,
        },
        PresetInfo {
            preset: Preset::Kepler16,
            key: "9",
            label: "Kepler",
            title: "Kepler-16, a real Tatooine",
            description: "An orange and a red dwarf 0.22 AU apart, and a Saturn-sized planet going round both every 229 days (Doyle et al. 2011).",
            units: Some(UnitSystem::solar()),
            time_scale: 1.0,
        },
        PresetInfo {
            preset: Preset::HillsEjection,
            key: "0",
            label: "Hole",
            title: "Sagittarius A* splits a binary",
            description: "Two 3 Sun stars bound together fall at the 4.3 million Sun black hole in the centre of the Galaxy. Tides pull them apart: one is caught on a tight orbit, the other leaves at thousands of km/s (Hills 1988).",
            units: Some(UnitSystem::galactic_centre()),
            time_scale: 4.0,
        },
    ]
}

pub fn preset_info(preset: Preset) -> PresetInfo {
    all_presets()
        .into_iter()
        .find(|info| info.preset == preset)
        .expect("preset info exists")
}

pub fn parse_preset(name: &str) -> Option<Preset> {
    let trimmed = name.trim();
    let variant_name = |p: Preset| match p {
        Preset::FigureEight => "FigureEight",
        Preset::Lagrange => "Lagrange",
        Preset::Chaotic => "Chaotic",
        Preset::Pythagorean => "Pythagorean",
        Preset::Butterfly => "Butterfly",
        Preset::SunEarthMoon => "SunEarthMoon",
        Preset::Trojans => "Trojans",
        Preset::AlphaCentauri => "AlphaCentauri",
        Preset::Kepler16 => "Kepler16",
        Preset::HillsEjection => "HillsEjection",
    };
    all_presets()
        .into_iter()
        .find(|info| {
            info.key == trimmed
                || variant_name(info.preset).eq_ignore_ascii_case(trimmed)
                || info.label.eq_ignore_ascii_case(trimmed)
        })
        .map(|info| info.preset)
}

pub fn create_preset(preset: Preset, next_id: &mut impl FnMut() -> u64, seed: u64) -> Vec<Body> {
    let mut rng = DeterministicRng::new(seed);
    match preset {
        Preset::FigureEight => figure_eight(next_id),
        Preset::Lagrange => lagrange(next_id),
        Preset::Chaotic => chaotic(next_id, &mut rng),
        Preset::Pythagorean => pythagorean(next_id),
        Preset::Butterfly => butterfly(next_id),
        Preset::SunEarthMoon => sun_earth_moon(next_id),
        Preset::Trojans => trojans(next_id, &mut rng),
        Preset::AlphaCentauri => alpha_centauri(next_id),
        Preset::Kepler16 => kepler16(next_id),
        Preset::HillsEjection => hills_ejection(next_id),
    }
}

fn classic(id: u64, name: &str, mass: f64, color: Vec4) -> Body {
    Body::new(id, name, mass, color)
}

fn figure_eight(next_id: &mut impl FnMut() -> u64) -> Vec<Body> {
    const X: f64 = 0.97000436;
    const Y: f64 = -0.24308753;
    const VX: f64 = 0.4662036850;
    const VY: f64 = 0.4323657300;
    let mut a = classic(next_id(), "A", 1.0, RED);
    a.x = X;
    a.y = Y;
    a.vx = VX;
    a.vy = VY;
    let mut b = classic(next_id(), "B", 1.0, GREEN);
    b.x = -X;
    b.y = -Y;
    b.vx = VX;
    b.vy = VY;
    let mut c = classic(next_id(), "C", 1.0, BLUE);
    c.vx = -2.0 * VX;
    c.vy = -2.0 * VY;
    vec![a, b, c]
}

fn lagrange(next_id: &mut impl FnMut() -> u64) -> Vec<Body> {
    const SIDE: f64 = 2.0;
    const M: f64 = 1.0;
    let r = SIDE / 3.0_f64.sqrt();
    let omega = (3.0 * M / (SIDE * SIDE * SIDE)).sqrt();
    let cols = [RED, GREEN, BLUE];
    let mut bodies = Vec::with_capacity(3);
    for (i, &col) in cols.iter().enumerate() {
        let a = (i as f64) * 2.0 * std::f64::consts::PI / 3.0 + std::f64::consts::FRAC_PI_2;
        let name = ((b'A' + i as u8) as char).to_string();
        let mut b = classic(next_id(), &name, M, col);
        b.x = r * a.cos();
        b.y = r * a.sin();
        b.vx = -omega * r * a.sin();
        b.vy = omega * r * a.cos();
        bodies.push(b);
    }
    bodies
}

fn chaotic(next_id: &mut impl FnMut() -> u64, rng: &mut DeterministicRng) -> Vec<Body> {
    let cols = [RED, GREEN, BLUE];
    let mut bodies = Vec::with_capacity(3);
    for (i, &col) in cols.iter().enumerate() {
        let m = 0.8 + rng.next_f64() * 0.8;
        let a = rng.next_f64() * std::f64::consts::TAU;
        let d = 0.6 + rng.next_f64() * 1.2;
        let va = rng.next_f64() * std::f64::consts::TAU;
        let sp = 0.2 + rng.next_f64() * 0.5;
        let name = ((b'A' + i as u8) as char).to_string();
        let mut b = classic(next_id(), &name, m, col);
        b.x = d * a.cos();
        b.y = d * a.sin();
        b.vx = sp * va.cos();
        b.vy = sp * va.sin();
        bodies.push(b);
    }
    bodies
}

fn pythagorean(next_id: &mut impl FnMut() -> u64) -> Vec<Body> {
    let mut a = classic(next_id(), "3", 3.0, RED);
    a.x = 1.0;
    a.y = 3.0;
    let mut b = classic(next_id(), "4", 4.0, GREEN);
    b.x = -2.0;
    b.y = -1.0;
    let mut c = classic(next_id(), "5", 5.0, BLUE);
    c.x = 1.0;
    c.y = -1.0;
    vec![a, b, c]
}

fn butterfly(next_id: &mut impl FnMut() -> u64) -> Vec<Body> {
    const VX: f64 = 0.30689;
    const VY: f64 = 0.12551;
    let mut a = classic(next_id(), "A", 1.0, RED);
    a.x = -1.0;
    a.vx = VX;
    a.vy = VY;
    let mut b = classic(next_id(), "B", 1.0, GREEN);
    b.x = 1.0;
    b.vx = VX;
    b.vy = VY;
    let mut c = classic(next_id(), "C", 1.0, BLUE);
    c.vx = -2.0 * VX;
    c.vy = -2.0 * VY;
    vec![a, b, c]
}

fn star(id: u64, name: &str, suns: f64, radius_suns: f64, kelvin: f64, luminosity: f64) -> Body {
    let mut b = Body::new(id, name, suns, star_color_from_temperature(kelvin));
    b.kind = BodyKind::Star;
    b.radius = radius_suns * SOLAR_RADIUS / AU;
    b.luminosity = luminosity;
    b
}

fn rock(id: u64, name: &str, kind: BodyKind, kg: f64, metres: f64, color: Vec4) -> Body {
    let mut b = Body::new(id, name, kg / SOLAR_MASS, color);
    b.kind = kind;
    b.radius = metres / AU;
    b
}

fn sun_earth_moon(next_id: &mut impl FnMut() -> u64) -> Vec<Body> {
    let sun = star(next_id(), "Sun", 1.0, 1.0, 5772.0, 1.0);
    let earth = rock(
        next_id(),
        "Earth",
        BodyKind::Planet,
        EARTH_MASS,
        EARTH_RADIUS,
        Vec4::new(0.35, 0.6, 1.0, 1.0),
    );
    let moon = rock(
        next_id(),
        "Moon",
        BodyKind::Moon,
        7.342e22,
        1.7374e6,
        Vec4::new(0.78, 0.77, 0.75, 1.0),
    );
    let mut inner_sun = [sun];
    let mut pair_em = [earth, moon];
    let (e_slice, m_slice) = pair_em.split_at_mut(1);
    bind_ellipse(e_slice, m_slice, 3.844e8 / AU, 0.0549, 0.0, 0.3);
    bind_ellipse(&mut inner_sun, &mut pair_em, 1.0, 0.0167, 0.0, 1.8);
    vec![inner_sun[0].clone(), pair_em[0].clone(), pair_em[1].clone()]
}

fn trojans(next_id: &mut impl FnMut() -> u64, rng: &mut DeterministicRng) -> Vec<Body> {
    let sun = star(next_id(), "Sun", 1.0, 1.0, 5772.0, 1.0);
    let jupiter = rock(
        next_id(),
        "Jupiter",
        BodyKind::Planet,
        JUPITER_MASS,
        6.9911e7,
        Vec4::new(0.92, 0.78, 0.6, 1.0),
    );
    let mut sun_arr = [sun];
    let mut jup_arr = [jupiter];
    bind_ellipse(&mut sun_arr, &mut jup_arr, 5.2038, 0.0489, 0.0, 0.0);
    let sun = sun_arr[0].clone();
    let jupiter = jup_arr[0].clone();

    let points = lagrange_points(&sun, &jupiter).expect("Sun-Jupiter L-points");
    let names = [
        "Hektor",
        "Achilles",
        "Agamemnon",
        "Patroclus",
        "Aeneas",
        "Anchises",
        "Priamus",
        "Troilus",
    ];
    let jx = jupiter.x - sun.x;
    let jy = jupiter.y - sun.y;
    let omega = (jx * (jupiter.vy - sun.vy) - jy * (jupiter.vx - sun.vx)) / (jx * jx + jy * jy);
    let cx = (sun.x * sun.mass + jupiter.x * jupiter.mass) / (sun.mass + jupiter.mass);
    let cy = (sun.y * sun.mass + jupiter.y * jupiter.mass) / (sun.mass + jupiter.mass);
    let cvx = (sun.vx * sun.mass + jupiter.vx * jupiter.mass) / (sun.mass + jupiter.mass);
    let cvy = (sun.vy * sun.mass + jupiter.vy * jupiter.mass) / (sun.mass + jupiter.mass);

    let mut bodies = vec![sun, jupiter];
    for (i, &name) in names.iter().enumerate() {
        let (px, py) = points[if i < 4 { 3 } else { 4 }];
        let radius = (60.0 + 80.0 * rng.next_f64()) * 1000.0;
        let mass = 1500.0 * 4.0 / 3.0 * std::f64::consts::PI * radius * radius * radius;
        let mut a = rock(
            next_id(),
            name,
            BodyKind::Asteroid,
            mass,
            radius,
            Vec4::new(0.72, 0.66, 0.6, 1.0),
        );
        let d = (px * px + py * py).sqrt();
        let ux = px / d;
        let uy = py / d;
        let along = (rng.next_f64() - 0.5) * 0.7;
        let across = (rng.next_f64() - 0.5) * 0.06;
        a.x = px + ux * across - uy * along;
        a.y = py + uy * across + ux * along;
        a.vx = cvx - omega * (a.y - cy);
        a.vy = cvy + omega * (a.x - cx);
        bodies.push(a);
    }
    bodies
}

fn alpha_centauri(next_id: &mut impl FnMut() -> u64) -> Vec<Body> {
    let a = star(next_id(), "Alpha Cen A", 1.0788, 1.2175, 5801.0, 1.5059);
    let b = star(next_id(), "Alpha Cen B", 0.9092, 0.8591, 5178.0, 0.4981);
    let planet = rock(
        next_id(),
        "Planet",
        BodyKind::Planet,
        EARTH_MASS,
        EARTH_RADIUS,
        Vec4::new(0.35, 0.65, 1.0, 1.0),
    );
    let mut ap = [a, planet];
    let (a_sl, p_sl) = ap.split_at_mut(1);
    bind_ellipse(a_sl, p_sl, 1.23, 0.0, 0.0, 0.0);
    let mut b_arr = [b];
    bind_ellipse(&mut ap, &mut b_arr, 23.3, 0.524, 2.6, 0.4);
    vec![ap[0].clone(), b_arr[0].clone(), ap[1].clone()]
}

fn kepler16(next_id: &mut impl FnMut() -> u64) -> Vec<Body> {
    let a = star(next_id(), "Kepler-16 A", 0.6897, 0.6489, 4450.0, 0.148);
    let b = star(next_id(), "Kepler-16 B", 0.20255, 0.22623, 3311.0, 0.0054);
    let planet = rock(
        next_id(),
        "Kepler-16b",
        BodyKind::Planet,
        0.333 * JUPITER_MASS,
        0.7538 * 6.9911e7,
        Vec4::new(0.85, 0.75, 0.6, 1.0),
    );
    let mut ab = [a, b];
    let (a_sl, b_sl) = ab.split_at_mut(1);
    bind_ellipse(a_sl, b_sl, 0.22431, 0.15944, 0.0, 4.6);
    let mut pl = [planet];
    bind_ellipse(&mut ab, &mut pl, 0.7048, 0.0069, 0.0, 5.4);
    vec![ab[0].clone(), ab[1].clone(), pl[0].clone()]
}

fn hills_ejection(next_id: &mut impl FnMut() -> u64) -> Vec<Body> {
    const L: f64 = 10.0 * AU;
    const M: f64 = 1.0e6 * SOLAR_MASS;
    let schwarzschild = 2.0 * G_SI * 4.297e6 * SOLAR_MASS / (LIGHT_SPEED * LIGHT_SPEED);
    let mut hole = Body::new(next_id(), "Sgr A*", 4.297, Vec4::new(1.0, 0.6, 0.25, 1.0));
    hole.kind = BodyKind::BlackHole;
    hole.radius = schwarzschild / L;

    let mut b_star = |name: &str| {
        let mut s = Body::new(
            next_id(),
            name,
            3.0 * SOLAR_MASS / M,
            star_color_from_temperature(12500.0),
        );
        s.kind = BodyKind::Star;
        s.radius = 2.5 * SOLAR_RADIUS / L;
        s.luminosity = 80.0;
        s
    };
    let s1 = b_star("Star 1");
    let s2 = b_star("Star 2");

    let mut pair = [s1, s2];
    let (s1_sl, s2_sl) = pair.split_at_mut(1);
    bind(s1_sl, s2_sl, 0.05, 0.0, 0.0, 1.5);
    let mut hole_arr = [hole];
    bind(&mut hole_arr, &mut pair, 1.2, 1.0, -2.25, 0.0);
    vec![hole_arr[0].clone(), pair[0].clone(), pair[1].clone()]
}
