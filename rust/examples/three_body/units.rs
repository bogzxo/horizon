use horizon::prelude::Vec4;

/// What a body is, which controls how it is drawn and described in the inspector.
/// Physics treats all bodies identically as point masses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BodyKind {
    #[default]
    Body,
    Star,
    Planet,
    Moon,
    Asteroid,
    Craft,
    BlackHole,
}

impl BodyKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Body => "Body",
            Self::Star => "Star",
            Self::Planet => "Planet",
            Self::Moon => "Moon",
            Self::Asteroid => "Asteroid",
            Self::Craft => "Craft",
            Self::BlackHole => "BlackHole",
        }
    }

    pub fn display_label(self) -> &'static str {
        match self {
            Self::BlackHole => "Black hole",
            Self::Body => "Body",
            Self::Star => "Star",
            Self::Planet => "Planet",
            Self::Moon => "Moon",
            Self::Asteroid => "Asteroid",
            Self::Craft => "Craft",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        let s = text.trim();
        if s.eq_ignore_ascii_case("Body") {
            Some(Self::Body)
        } else if s.eq_ignore_ascii_case("Star") {
            Some(Self::Star)
        } else if s.eq_ignore_ascii_case("Planet") {
            Some(Self::Planet)
        } else if s.eq_ignore_ascii_case("Moon") {
            Some(Self::Moon)
        } else if s.eq_ignore_ascii_case("Asteroid") {
            Some(Self::Asteroid)
        } else if s.eq_ignore_ascii_case("Craft") {
            Some(Self::Craft)
        } else if s.eq_ignore_ascii_case("BlackHole") {
            Some(Self::BlackHole)
        } else {
            None
        }
    }
}

/// One gravitating body in G = 1 simulation units.
#[derive(Clone, Debug)]
pub struct Body {
    pub id: u64,
    pub name: String,
    pub kind: BodyKind,
    pub mass: f64,
    pub x: f64,
    pub y: f64,
    pub vx: f64,
    pub vy: f64,
    pub color: Vec4,
    pub radius: f64,
    pub luminosity: f64,
    pub prev_x: f64,
    pub prev_y: f64,
    pub escaped: bool,
    pub escape_speed: f64,
}

impl Body {
    pub fn new(id: u64, name: impl Into<String>, mass: f64, color: Vec4) -> Self {
        Self {
            id,
            name: name.into(),
            kind: BodyKind::Body,
            mass,
            x: 0.0,
            y: 0.0,
            vx: 0.0,
            vy: 0.0,
            color,
            radius: Self::default_radius(mass),
            luminosity: 0.0,
            prev_x: 0.0,
            prev_y: 0.0,
            escaped: false,
            escape_speed: 0.0,
        }
    }

    pub fn shines(&self) -> bool {
        matches!(self.kind, BodyKind::Body | BodyKind::Star)
    }

    /// Radius a body of no known size gets, from its mass (cube root prevents heavy bodies swallowing the screen).
    pub fn default_radius(mass: f64) -> f64 {
        (0.05 * mass.max(0.0).cbrt()).max(0.03)
    }
}

pub const G_SI: f64 = 6.67430e-11;
pub const LIGHT_SPEED: f64 = 2.99792458e8;
pub const AU: f64 = 1.495978707e11;
pub const SOLAR_MASS: f64 = 1.98847e30;
pub const SOLAR_RADIUS: f64 = 6.957e8;
pub const JUPITER_MASS: f64 = 1.89813e27;
pub const EARTH_MASS: f64 = 5.9722e24;
pub const EARTH_RADIUS: f64 = 6.371e6;
pub const DAY: f64 = 86400.0;
pub const YEAR: f64 = 365.25 * DAY;

/// Physical scale mapping for G = 1 units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UnitSystem {
    pub name: &'static str,
    pub metres: f64,
    pub kilograms: f64,
    pub seconds: f64,
}

impl UnitSystem {
    pub const fn new(name: &'static str, metres: f64, kilograms: f64, seconds: f64) -> Self {
        Self {
            name,
            metres,
            kilograms,
            seconds,
        }
    }

    pub fn from_scale(name: &'static str, metres: f64, kilograms: f64) -> Self {
        let seconds = (metres * metres * metres / (G_SI * kilograms)).sqrt();
        Self {
            name,
            metres,
            kilograms,
            seconds,
        }
    }

    pub fn solar() -> Self {
        Self::from_scale("AU and solar masses", AU, SOLAR_MASS)
    }

    pub fn earth() -> Self {
        Self::from_scale("Earth radii and Earth masses", EARTH_RADIUS, EARTH_MASS)
    }

    pub fn galactic_centre() -> Self {
        Self::from_scale(
            "10 AU and million solar masses",
            10.0 * AU,
            1.0e6 * SOLAR_MASS,
        )
    }

    pub fn named(name: &str) -> Option<Self> {
        let s = name.trim();
        for u in [Self::solar(), Self::earth(), Self::galactic_centre()] {
            if u.name.eq_ignore_ascii_case(s) {
                return Some(u);
            }
        }
        None
    }

    pub fn metres_per_second(self) -> f64 {
        self.metres / self.seconds
    }

    /// Classify a thrown mass when units are active into star, planet, or asteroid.
    pub fn classify(self, mass: f64) -> (BodyKind, f64, f64, Vec4) {
        let kg = mass * self.kilograms;
        let suns = kg / SOLAR_MASS;
        let earths = kg / EARTH_MASS;

        if suns >= 0.08 {
            let radius = SOLAR_RADIUS * suns.powf(0.8);
            let temperature = (5772.0 * suns.powf(0.5)).clamp(2600.0, 30000.0);
            return (
                BodyKind::Star,
                radius / self.metres,
                suns.powf(3.5),
                star_color_from_temperature(temperature),
            );
        }

        if earths >= 0.0005 {
            let radii = if earths < 2.0 {
                earths.powf(0.28)
            } else {
                (1.21 * (earths / 2.0).powf(0.55)).min(11.2)
            };
            let color = if earths < 2.0 {
                Vec4::new(0.45, 0.65, 1.0, 1.0)
            } else {
                Vec4::new(0.9, 0.75, 0.55, 1.0)
            };
            return (
                BodyKind::Planet,
                radii * EARTH_RADIUS / self.metres,
                0.0,
                color,
            );
        }

        let metres = (3.0 * kg / (4.0 * std::f64::consts::PI * 2000.0)).cbrt();
        (
            BodyKind::Asteroid,
            metres / self.metres,
            0.0,
            Vec4::new(0.75, 0.72, 0.68, 1.0),
        )
    }
}

pub fn format_time(units: Option<UnitSystem>, time: f64) -> String {
    let Some(u) = units else {
        return if time.abs() < 0.1 {
            format!("{time:.4}")
        } else {
            format!("{time:.2}")
        };
    };
    let seconds = time * u.seconds;
    let days = seconds / DAY;
    if days.abs() < 1.0 {
        return format!("{:.1} h", seconds / 3600.0);
    }
    if days.abs() < 730.0 {
        return format!("{days:.1} d");
    }
    let years = seconds / YEAR;
    if years.abs() < 1000.0 {
        format!("{years:.2} yr")
    } else {
        format!("{} yr", format_grouped_int(years.round() as i64))
    }
}

pub fn format_length(units: Option<UnitSystem>, length: f64) -> String {
    let Some(u) = units else {
        return format!("{length:.3}");
    };
    let metres = length * u.metres;
    let au = metres / AU;
    if au.abs() >= 1000.0 {
        return format!("{} AU", format_grouped_int(au.round() as i64));
    }
    if au.abs() >= 0.01 {
        return format!("{au:.3} AU");
    }
    let km = metres / 1000.0;
    if km.abs() >= 100.0 {
        format!("{} km", format_grouped_int(km.round() as i64))
    } else {
        format!("{km:.1} km")
    }
}

pub fn format_speed(units: Option<UnitSystem>, speed: f64) -> String {
    let Some(u) = units else {
        return format!("{speed:.3}");
    };
    let ms = speed * u.metres_per_second();
    let kms = ms / 1000.0;
    if kms.abs() < 1.0 {
        return format!("{ms:.0} m/s");
    }
    let light = if ms.abs() >= 0.01 * LIGHT_SPEED {
        format!(" ({:.1}% of light)", ms / LIGHT_SPEED * 100.0)
    } else {
        String::new()
    };
    let base = if kms.abs() >= 1000.0 {
        format!("{} km/s", format_grouped_int(kms.round() as i64))
    } else {
        format!("{kms:.2} km/s")
    };
    format!("{base}{light}")
}

pub fn format_mass(units: Option<UnitSystem>, mass: f64) -> String {
    let Some(u) = units else {
        return format!("{mass:.3}");
    };
    let kg = mass * u.kilograms;
    let suns = kg / SOLAR_MASS;
    if suns >= 1.0e5 {
        return format!("{:.2} million Suns", suns / 1.0e6);
    }
    if suns >= 0.01 {
        return format!("{suns:.3} Suns");
    }
    let jupiters = kg / JUPITER_MASS;
    if jupiters >= 0.05 {
        return format!("{jupiters:.2} Jupiters");
    }
    let earths = kg / EARTH_MASS;
    if earths >= 0.001 {
        return format!("{earths:.3} Earths");
    }
    if kg >= 1.0e7 {
        return format!("{kg:.1e} kg");
    }
    format!("{:.1} t", kg / 1000.0)
}

pub fn format_grouped_int(value: i64) -> String {
    let sign = if value < 0 { "-" } else { "" };
    let digits = value.unsigned_abs().to_string();
    let bytes = digits.as_bytes();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    out.push_str(sign);
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(b as char);
    }
    out
}

/// Tanner Helland's black-body color fit for temperatures in 1000..40000 K.
pub fn star_color_from_temperature(kelvin: f64) -> Vec4 {
    let t = kelvin.clamp(1000.0, 40000.0) / 100.0;
    let (r, g, b) = if t <= 66.0 {
        let r = 255.0;
        let g = 99.4708025861 * t.ln() - 161.1195681661;
        let b = if t <= 19.0 {
            0.0
        } else {
            138.5177312231 * (t - 10.0).ln() - 305.0447927307
        };
        (r, g, b)
    } else {
        let r = 329.698727446 * (t - 60.0).powf(-0.1332047592);
        let g = 288.1221695283 * (t - 60.0).powf(-0.0755148492);
        let b = 255.0;
        (r, g, b)
    };
    Vec4::new(
        (r / 255.0).clamp(0.0, 1.0) as f32,
        (g / 255.0).clamp(0.0, 1.0) as f32,
        (b / 255.0).clamp(0.0, 1.0) as f32,
        1.0,
    )
}
