use crate::nbody::{Integrator, NBodySystem};
use crate::orbits::{bind_ellipse, elements_of};
use crate::presets::Preset;
use crate::scenario::{BUNDLED_SCENARIOS, BodyData, ScenarioData, parse_hidl_scenario};
use crate::units::{Body, DAY};

/// Deterministic physics & scenario self-check matching `ThreeBody.Simulation.SelfCheck`.
pub fn run_verify() -> i32 {
    let mut failed = 0i32;
    let mut check = |what: &str, error: f64, allowed: f64| {
        let ok = error <= allowed;
        if !ok {
            failed += 1;
        }
        println!(
            "{}  {what}  ({error:.2e}, allowed {allowed:.2e})",
            if ok { "ok  " } else { "FAIL" }
        );
    };

    for (name, src) in BUNDLED_SCENARIOS {
        let ok = parse_hidl_scenario(src).is_some_and(|s| s.bodies.len() == 3);
        if cfg!(feature = "assets") {
            check(
                &format!("Read bundled HIDL scenario {name}"),
                if ok { 0.0 } else { 1.0 },
                0.0,
            );
        }
    }

    // Two bodies on a very long ellipse come back after one period.
    {
        let mut a = Body::new(1, "A", 1.0, Default::default());
        a.radius = 1e-9;
        let mut b = Body::new(2, "B", 0.5, Default::default());
        b.radius = 1e-9;
        let mut a_arr = [a];
        let mut b_arr = [b];
        bind_ellipse(&mut a_arr, &mut b_arr, 1.0, 0.95, 0.0, 0.0);
        let sim = load_bodies(&[a_arr[0].clone(), b_arr[0].clone()]);
        let (x, y) = (sim.bodies()[1].x, sim.bodies()[1].y);
        let mut sim = sim;
        sim.run_to(10.0 * 2.0 * std::f64::consts::PI / 1.5_f64.sqrt());
        check(
            "Kepler ellipse, e = 0.95, closes after 10 periods",
            dist(&sim.bodies()[1], x, y),
            1e-6,
        );
        check("  and keeps its energy", sim.energy_drift().abs(), 1e-10);
    }

    // Figure-eight is periodic, 6.32591398 time units.
    {
        let mut sim = NBodySystem::new(Preset::FigureEight);
        let (x, y) = (sim.bodies()[0].x, sim.bodies()[0].y);
        sim.run_to(6.32591398 * 20.0);
        check(
            "Figure-eight closes after 20 periods",
            dist(&sim.bodies()[0], x, y),
            1e-4,
        );
        check("  and keeps its energy", sim.energy_drift().abs(), 1e-10);
        check(
            "  and its angular momentum of zero",
            sim.angular_momentum.abs(),
            1e-10,
        );
    }

    // Burrau's Pythagorean problem.
    {
        let mut sim = NBodySystem::new(Preset::Pythagorean);
        sim.run_to(80.0);
        let gone: Vec<&str> = sim
            .bodies()
            .iter()
            .filter(|b| b.escaped)
            .map(|b| b.name.as_str())
            .collect();
        check(
            "Pythagorean problem throws out mass 3 and keeps 4 and 5 as a binary",
            if gone == ["3"] { 0.0 } else { 1.0 },
            0.5,
        );
        check(
            "  with the energy kept through every close pass",
            sim.energy_drift().abs(),
            1e-7,
        );
        let pair = elements_of(&sim.bodies()[1], &sim.bodies()[2]);
        check(
            "  the binary bound",
            if pair.bound { 0.0 } else { 1.0 },
            0.5,
        );
    }

    // Time reversal on Yoshida4.
    {
        let mut sim = NBodySystem::new(Preset::Pythagorean);
        sim.integrator = Integrator::Yoshida4;
        sim.run_to(10.0);
        sim.reverse_time();
        sim.run_to(20.0);
        check(
            "Time reversed, the Pythagorean problem returns to rest on its triangle",
            dist(&sim.bodies()[0], 1.0, 3.0),
            1e-6,
        );
    }

    // Sun-Earth-Moon orbital periods and stability.
    {
        let mut sim = NBodySystem::new(Preset::SunEarthMoon);
        let units = sim.units.expect("solar units");
        let year = elements_of(&sim.bodies()[1], &sim.bodies()[0]).period * units.seconds / DAY;
        let month = elements_of(&sim.bodies()[2], &sim.bodies()[1]).period * units.seconds / DAY;
        check("Earth's year in days", (year - 365.25).abs(), 1.5);
        check("The Moon's month in days", (month - 27.32).abs(), 1.0);
        sim.run_to(2.0 * std::f64::consts::PI * 5.0);
        check(
            "  five years on, energy kept",
            sim.energy_drift().abs(),
            1e-10,
        );
        let still = elements_of(&sim.bodies()[2], &sim.bodies()[1]);
        check(
            "  and the Moon still the Earth's",
            if still.bound && still.semi_major * units.metres < 4.2e8 {
                0.0
            } else {
                1.0
            },
            0.5,
        );
    }

    // Hills mechanism ejection.
    {
        let mut sim = NBodySystem::new(Preset::HillsEjection);
        sim.run_to(80.0);
        let units = sim.units.expect("galactic units");
        let out: Vec<&Body> = sim.bodies().iter().filter(|b| b.escaped).collect();
        let kms = if out.len() == 1 {
            out[0].escape_speed * units.metres_per_second() / 1000.0
        } else {
            0.0
        };
        check(
            "Hills mechanism: one star leaves at over 1000 km/s",
            if kms > 1000.0 { 0.0 } else { 1.0 },
            0.5,
        );
    }

    if failed == 0 {
        println!("All checks passed.");
        0
    } else {
        println!("{failed} check(s) FAILED.");
        1
    }
}

fn load_bodies(bodies: &[Body]) -> NBodySystem {
    let mut data = ScenarioData {
        integrator: Integrator::Regularized.as_str().to_owned(),
        ..Default::default()
    };
    for b in bodies {
        data.bodies.push(BodyData {
            name: b.name.clone(),
            mass: b.mass,
            x: b.x,
            y: b.y,
            vx: b.vx,
            vy: b.vy,
            radius: b.radius,
            ..Default::default()
        });
    }
    let mut sim = NBodySystem::new(Preset::FigureEight);
    sim.load_scenario(&data);
    sim
}

fn dist(b: &Body, x: f64, y: f64) -> f64 {
    let dx = b.x - x;
    let dy = b.y - y;
    (dx * dx + dy * dy).sqrt()
}
