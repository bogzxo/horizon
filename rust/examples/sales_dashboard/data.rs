use horizon::prelude::Color;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Deal {
    pub account: String,
    pub region: String,
    pub stage: String,
    pub owner: String,
    pub acv_dollars: u64,
    pub probability: u8,
    pub close_date: String,
}

impl Deal {
    pub fn to_row(&self) -> Vec<String> {
        vec![
            self.account.clone(),
            self.region.clone(),
            self.stage.clone(),
            self.owner.clone(),
            format_dollars(self.acv_dollars),
            format!("{}%", self.probability),
            self.close_date.clone(),
        ]
    }
}

pub const REGIONS: [&str; 4] = ["Global", "North America", "EMEA", "APAC"];

pub const CHANNEL_SHARES: [(&str, f32, Color); 4] = [
    (
        "Enterprise Direct (48%)",
        0.48,
        Color::rgba(0.32, 0.64, 1.0, 1.0),
    ),
    ("Mid-Market (27%)", 0.27, Color::rgba(0.34, 0.84, 0.60, 1.0)),
    (
        "Self-Serve PLG (16%)",
        0.16,
        Color::rgba(0.96, 0.72, 0.30, 1.0),
    ),
    (
        "Channel Partners (9%)",
        0.09,
        Color::rgba(0.76, 0.52, 0.96, 1.0),
    ),
];

const BASE_MONTHLY: [f32; 12] = [
    290.0, 320.0, 355.0, 340.0, 390.0, 410.0, 385.0, 430.0, 465.0, 440.0, 495.0, 520.0,
];

#[derive(Clone, Debug)]
pub struct DashboardMetrics {
    pub arr_millions: f64,
    pub bookings_millions: f64,
    pub quota_progress: f32,
    pub win_rate_pct: f64,
    pub win_rate_ratio: f32,
    pub cycle_days: f64,
    pub monthly_values: [f32; 12],
    pub monthly_peaks: [f32; 12],
    pub monthly_top: f32,
    pub monthly_line: f32,
}

#[derive(Clone, Debug)]
pub struct SalesData {
    pub deals: Vec<Deal>,
    pub active_region: String,
    pub search_query: String,
    pub live_deal_counter: u32,
    rng_state: u64,
}

impl Default for SalesData {
    fn default() -> Self {
        Self::new()
    }
}

impl SalesData {
    pub fn new() -> Self {
        Self {
            deals: vec![
                deal(
                    "Vanguard Robotics",
                    "North America",
                    "Negotiation",
                    "M. Vance",
                    240_000,
                    80,
                    "2026-12-18",
                ),
                deal(
                    "Nordic Freight AG",
                    "EMEA",
                    "Proposal",
                    "E. Lindholm",
                    185_000,
                    65,
                    "2026-12-22",
                ),
                deal(
                    "Kestrel BioLabs",
                    "North America",
                    "Commit",
                    "J. Park",
                    310_000,
                    90,
                    "2026-12-12",
                ),
                deal(
                    "Kyoto Cloud Systems",
                    "APAC",
                    "Negotiation",
                    "H. Sato",
                    160_000,
                    75,
                    "2026-12-29",
                ),
                deal(
                    "Alpine Energy Grid",
                    "EMEA",
                    "Discovery",
                    "E. Lindholm",
                    125_000,
                    40,
                    "2027-01-15",
                ),
                deal(
                    "Meridian Logistics",
                    "North America",
                    "Closed-Won",
                    "M. Vance",
                    215_000,
                    100,
                    "2026-12-01",
                ),
                deal(
                    "Southern Cross FinTech",
                    "APAC",
                    "Proposal",
                    "H. Sato",
                    145_000,
                    60,
                    "2027-01-08",
                ),
                deal(
                    "Helios Semiconductors",
                    "North America",
                    "Commit",
                    "J. Park",
                    290_000,
                    85,
                    "2026-12-19",
                ),
            ],
            active_region: "Global".to_owned(),
            search_query: String::new(),
            live_deal_counter: 1,
            rng_state: 0x4E6F_7274_6853_7472,
        }
    }

    pub fn metrics(&self) -> DashboardMetrics {
        let weighted: f64 = self
            .deals
            .iter()
            .filter(|d| self.active_region == "Global" || d.region == self.active_region)
            .map(|d| d.acv_dollars as f64 * (d.probability as f64 / 100.0))
            .sum();

        let base_arr = match self.active_region.as_str() {
            "North America" => 2.64,
            "EMEA" => 1.38,
            "APAC" => 0.80,
            _ => 4.82,
        };
        let scale = if self.active_region == "Global" {
            1.0f32
        } else {
            (base_arr / 4.82) as f32
        };

        let bookings = 1.10 * scale as f64 + (weighted / 1_000_000.0) * 0.25;
        let quota_denom = 1.50 * scale.max(0.25) as f64;
        let quota_progress = (bookings / quota_denom).clamp(0.0, 1.0) as f32;
        let win_rate_pct = 34.6 * (0.94 + scale as f64 * 0.06);
        let win_rate_ratio = (0.346 * (0.94 + scale * 0.06)).clamp(0.0, 1.0);
        let cycle_days = 21.4 + (1.0 - scale as f64) * 4.0;

        let mut monthly_values = [0.0f32; 12];
        let mut monthly_peaks = [0.0f32; 12];
        for i in 0..12 {
            monthly_values[i] = BASE_MONTHLY[i] * scale;
            monthly_peaks[i] = BASE_MONTHLY[i] * scale * 1.06;
        }

        DashboardMetrics {
            arr_millions: base_arr,
            bookings_millions: bookings,
            quota_progress,
            win_rate_pct,
            win_rate_ratio,
            cycle_days,
            monthly_values,
            monthly_peaks,
            monthly_top: 580.0 * scale,
            monthly_line: 400.0 * scale,
        }
    }

    pub fn filtered_deals(&self) -> Vec<(usize, &Deal)> {
        let query = self.search_query.trim().to_ascii_lowercase();
        self.deals
            .iter()
            .enumerate()
            .filter(|(_, d)| self.active_region == "Global" || d.region == self.active_region)
            .filter(|(_, d)| {
                query.is_empty()
                    || d.account.to_ascii_lowercase().contains(&query)
                    || d.owner.to_ascii_lowercase().contains(&query)
            })
            .collect()
    }

    pub fn spawn_incoming_deal(&mut self) -> Deal {
        let amount_k = 45 + (self.next_u32() % 150) as u64;
        let acv_dollars = amount_k * 1000;
        let region = if self.active_region == "Global" {
            "North America".to_owned()
        } else {
            self.active_region.clone()
        };
        let account = format!("Apex Systems #{}", self.live_deal_counter);
        self.live_deal_counter += 1;
        let incoming = Deal {
            account,
            region,
            stage: "Commit".to_owned(),
            owner: "A. Rivera".to_owned(),
            acv_dollars,
            probability: 85,
            close_date: "2026-12-30".to_owned(),
        };
        self.deals.insert(0, incoming.clone());
        incoming
    }

    fn next_u32(&mut self) -> u32 {
        self.rng_state = self
            .rng_state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.rng_state >> 32) as u32
    }
}

fn deal(
    account: &str,
    region: &str,
    stage: &str,
    owner: &str,
    acv_dollars: u64,
    probability: u8,
    close_date: &str,
) -> Deal {
    Deal {
        account: account.to_owned(),
        region: region.to_owned(),
        stage: stage.to_owned(),
        owner: owner.to_owned(),
        acv_dollars,
        probability,
        close_date: close_date.to_owned(),
    }
}

pub fn format_dollars(amount: u64) -> String {
    let digits = amount.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    out.push('$');
    for (idx, ch) in digits.chars().enumerate() {
        if idx > 0 && (digits.len() - idx) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}
