use crate::units::Body;

/// Osculating two-body orbital elements (G = 1).
#[derive(Clone, Copy, Debug, Default)]
pub struct Elements {
    pub mu: f64,
    pub semi_major: f64,
    pub eccentricity: f64,
    pub periapsis: f64,
    pub apoapsis: f64,
    pub period: f64,
    pub argument: f64,
    pub parameter: f64,
    pub bound: bool,
    pub speed_at_infinity: f64,
}

/// Index of the dominant heavier body that turns `body` fastest (`M / d^3`).
pub fn parent_index(bodies: &[Body], body_idx: usize) -> Option<usize> {
    let body = bodies.get(body_idx)?;
    let mut best = None;
    let mut best_pull = 0.0;
    for (i, other) in bodies.iter().enumerate() {
        if i == body_idx || other.mass < body.mass {
            continue;
        }
        let dx = other.x - body.x;
        let dy = other.y - body.y;
        let d2 = dx * dx + dy * dy;
        if d2 <= 0.0 {
            continue;
        }
        let pull = other.mass / (d2 * d2.sqrt());
        if pull > best_pull {
            best_pull = pull;
            best = Some(i);
        }
    }
    best
}

/// Effective orbital centre for `body_idx` (its parent or close binary barycentre).
pub fn centre_body(bodies: &[Body], body_idx: usize) -> Option<Body> {
    let p_idx = parent_index(bodies, body_idx)?;
    let body = &bodies[body_idx];
    let parent = &bodies[p_idx];

    let px = parent.x - body.x;
    let py = parent.y - body.y;
    let reach = 0.5 * (px * px + py * py).sqrt();
    let mut m = parent.mass;
    let mut x = parent.x * m;
    let mut y = parent.y * m;
    let mut vx = parent.vx * m;
    let mut vy = parent.vy * m;
    let mut name = parent.name.clone();
    let mut combined = false;

    for (i, other) in bodies.iter().enumerate() {
        if i == body_idx || i == p_idx || other.mass < body.mass {
            continue;
        }
        let dx = other.x - parent.x;
        let dy = other.y - parent.y;
        if dx * dx + dy * dy > reach * reach {
            continue;
        }
        m += other.mass;
        x += other.x * other.mass;
        y += other.y * other.mass;
        vx += other.vx * other.mass;
        vy += other.vy * other.mass;
        name.push_str(" + ");
        name.push_str(&other.name);
        combined = true;
    }

    if !combined {
        Some(parent.clone())
    } else {
        let mut out = Body::new(0, name, m, parent.color);
        out.x = x / m;
        out.y = y / m;
        out.vx = vx / m;
        out.vy = vy / m;
        out.radius = 0.0;
        Some(out)
    }
}

/// Compute osculating two-body elements of `body` around `parent`.
pub fn elements_of(body: &Body, parent: &Body) -> Elements {
    let mu = body.mass + parent.mass;
    let x = body.x - parent.x;
    let y = body.y - parent.y;
    let vx = body.vx - parent.vx;
    let vy = body.vy - parent.vy;
    let r = (x * x + y * y).sqrt();
    let v2 = vx * vx + vy * vy;
    if r <= 0.0 || mu <= 0.0 {
        return Elements::default();
    }

    let energy = 0.5 * v2 - mu / r;
    let h = x * vy - y * vx;
    let p = h * h / mu;

    let rv = x * vx + y * vy;
    let ex = ((v2 - mu / r) * x - rv * vx) / mu;
    let ey = ((v2 - mu / r) * y - rv * vy) / mu;
    let e = (ex * ex + ey * ey).sqrt();
    let argument = if e > 1e-12 { ey.atan2(ex) } else { y.atan2(x) };

    let bound = energy < 0.0;
    let a = if energy != 0.0 {
        -mu / (2.0 * energy)
    } else {
        f64::INFINITY
    };
    let periapsis = p / (1.0 + e);
    Elements {
        mu,
        semi_major: a,
        eccentricity: e,
        periapsis,
        apoapsis: if bound { a * (1.0 + e) } else { f64::INFINITY },
        period: if bound {
            2.0 * std::f64::consts::PI * (a * a * a / mu).sqrt()
        } else {
            f64::INFINITY
        },
        argument,
        parameter: p,
        bound,
        speed_at_infinity: if bound { 0.0 } else { (2.0 * energy).sqrt() },
    }
}

/// Bind two barycentric groups into a mutual Kepler orbit.
pub fn bind(
    inner: &mut [Body],
    outer: &mut [Body],
    periapsis: f64,
    e: f64,
    anomaly: f64,
    argument: f64,
) {
    let m1: f64 = inner.iter().map(|b| b.mass).sum();
    let m2: f64 = outer.iter().map(|b| b.mass).sum();
    let mu = m1 + m2;

    let p = periapsis * (1.0 + e);
    let r = p / (1.0 + e * anomaly.cos());
    let speed = (mu / p).sqrt();

    let lx = r * anomaly.cos();
    let ly = r * anomaly.sin();
    let lvx = -speed * anomaly.sin();
    let lvy = speed * (e + anomaly.cos());
    let (s, c) = argument.sin_cos();
    let (x, y) = (c * lx - s * ly, s * lx + c * ly);
    let (vx, vy) = (c * lvx - s * lvy, s * lvx + c * lvy);

    let f1 = -m2 / mu;
    let f2 = m1 / mu;
    for b in inner {
        b.x += f1 * x;
        b.y += f1 * y;
        b.vx += f1 * vx;
        b.vy += f1 * vy;
    }
    for b in outer {
        b.x += f2 * x;
        b.y += f2 * y;
        b.vx += f2 * vx;
        b.vy += f2 * vy;
    }
}

pub fn bind_ellipse(
    inner: &mut [Body],
    outer: &mut [Body],
    semi_major: f64,
    e: f64,
    anomaly: f64,
    argument: f64,
) {
    bind(inner, outer, semi_major * (1.0 - e), e, anomaly, argument);
}

/// Compute L1..L5 Lagrange points for `heavy` and `light`.
pub fn lagrange_points(heavy: &Body, light: &Body) -> Option<[(f64, f64); 5]> {
    let total = heavy.mass + light.mass;
    let dx = light.x - heavy.x;
    let dy = light.y - heavy.y;
    let d = (dx * dx + dy * dy).sqrt();
    if d <= 0.0 || total <= 0.0 {
        return None;
    }

    let mu = light.mass / total;
    let x1 = -mu;
    let x2 = 1.0 - mu;

    let balance = |x: f64| -> f64 {
        let a = x - x1;
        let b = x - x2;
        x - (1.0 - mu) * a / (a * a * a).abs() - mu * b / (b * b * b).abs()
    };

    let root = |mut low: f64, mut high: f64| -> f64 {
        for _ in 0..80 {
            let mid = 0.5 * (low + high);
            if balance(mid) < 0.0 {
                low = mid;
            } else {
                high = mid;
            }
        }
        0.5 * (low + high)
    };

    const EDGE: f64 = 1e-9;
    let l1 = root(x1 + EDGE, x2 - EDGE);
    let l2 = root(x2 + EDGE, x2 + 2.0);
    let l3 = root(x1 - 2.0, x1 - EDGE);

    let turn = dx * (light.vy - heavy.vy) - dy * (light.vx - heavy.vx);
    let side = if turn >= 0.0 { 1.0 } else { -1.0 };

    let ux = dx / d;
    let uy = dy / d;
    let nx = -uy * side;
    let ny = ux * side;
    let bx = (heavy.mass * heavy.x + light.mass * light.x) / total;
    let by = (heavy.mass * heavy.y + light.mass * light.y) / total;
    let at = |along: f64, across: f64| -> (f64, f64) {
        (
            bx + d * (along * ux + across * nx),
            by + d * (along * uy + across * ny),
        )
    };

    let height = 3.0_f64.sqrt() / 2.0;
    Some([
        at(l1, 0.0),
        at(l2, 0.0),
        at(l3, 0.0),
        at(0.5 - mu, height),
        at(0.5 - mu, -height),
    ])
}
