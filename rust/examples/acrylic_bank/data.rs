use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use horizon::WakeHandle;

#[cfg(not(target_arch = "wasm32"))]
pub type Waker = Arc<dyn Fn() + Send + Sync>;
#[cfg(target_arch = "wasm32")]
pub type Waker = std::rc::Rc<dyn Fn()>;

#[cfg(not(target_arch = "wasm32"))]
pub fn waker_for(handle: WakeHandle) -> Waker {
    let handle = Mutex::new(handle);
    Arc::new(move || {
        if let Ok(h) = handle.lock() {
            h.wake();
        }
    })
}

#[cfg(target_arch = "wasm32")]
pub fn waker_for(handle: WakeHandle) -> Waker {
    std::rc::Rc::new(move || handle.wake())
}

#[cfg(not(target_arch = "wasm32"))]
fn run_after(delay: Duration, job: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || {
        std::thread::sleep(delay);
        job();
    });
}

#[cfg(target_arch = "wasm32")]
fn run_after(delay: Duration, job: impl FnOnce() + 'static) {
    use wasm_bindgen::JsCast;
    let Some(window) = web_sys::window() else {
        return job();
    };
    let callback = wasm_bindgen::closure::Closure::once_into_js(job);
    let millis = delay.as_millis().min(i32::MAX as u128) as i32;
    let _ = window
        .set_timeout_with_callback_and_timeout_and_arguments_0(callback.unchecked_ref(), millis);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transaction {
    pub date: String,
    pub counterparty: String,
    pub category: String,
    pub status: String,
    pub amount_cents: i64,
    pub ref_code: String,
}

impl Transaction {
    pub fn new(
        date: impl Into<String>,
        counterparty: impl Into<String>,
        category: impl Into<String>,
        status: impl Into<String>,
        amount_cents: i64,
        ref_code: impl Into<String>,
    ) -> Self {
        Self {
            date: date.into(),
            counterparty: counterparty.into(),
            category: category.into(),
            status: status.into(),
            amount_cents,
            ref_code: ref_code.into(),
        }
    }

    pub fn amount_formatted(&self) -> String {
        format_cents_signed(self.amount_cents)
    }

    pub fn to_row(&self) -> Vec<String> {
        vec![
            self.date.clone(),
            self.counterparty.clone(),
            self.category.clone(),
            self.status.clone(),
            self.amount_formatted(),
        ]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LedgerFilter {
    #[default]
    All,
    Credits,
    Debits,
    Pending,
}

impl LedgerFilter {
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Credits => "Credits",
            Self::Debits => "Debits",
            Self::Pending => "Pending",
        }
    }

    pub fn matches(self, tx: &Transaction) -> bool {
        match self {
            Self::All => true,
            Self::Credits => tx.amount_cents > 0,
            Self::Debits => tx.amount_cents < 0,
            Self::Pending => tx.status == "Pending",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Account {
    pub name: String,
    pub balance_cents: i64,
}

pub struct BankData {
    pub accounts: Vec<Account>,
    pub transactions: Vec<Transaction>,
    pub filter: LedgerFilter,
    pub daily_outflows: [f32; 12],
    next_ref: u32,
}

impl Default for BankData {
    fn default() -> Self {
        Self::new()
    }
}

impl BankData {
    pub fn new() -> Self {
        Self {
            accounts: vec![
                Account {
                    name: "Operating Checking (...4821)".to_string(),
                    balance_cents: 4_892_045,
                },
                Account {
                    name: "Treasury Vault (...9104)".to_string(),
                    balance_cents: 7_800_000,
                },
                Account {
                    name: "Equities Reserve (...3310)".to_string(),
                    balance_cents: 2_200_000,
                },
            ],
            transactions: vec![
                Transaction::new(
                    "2026-12-04",
                    "Stripe Treasury Payout",
                    "Income",
                    "Settled",
                    1_845_000,
                    "TX-90481",
                ),
                Transaction::new(
                    "2026-12-03",
                    "AWS Cloud Services",
                    "Infrastructure",
                    "Settled",
                    -214_050,
                    "TX-90477",
                ),
                Transaction::new(
                    "2026-12-03",
                    "Meridian Treasury Yield",
                    "Interest",
                    "Settled",
                    61_285,
                    "TX-90462",
                ),
                Transaction::new(
                    "2026-12-02",
                    "Linear Orbit Inc.",
                    "Software",
                    "Settled",
                    -38_400,
                    "TX-90451",
                ),
                Transaction::new(
                    "2026-12-02",
                    "Wire Transfer - Zurich",
                    "Wire",
                    "Pending",
                    -425_000,
                    "TX-90440",
                ),
                Transaction::new(
                    "2026-12-01",
                    "Payroll Direct Deposit",
                    "Income",
                    "Settled",
                    920_000,
                    "TX-90425",
                ),
                Transaction::new(
                    "2026-11-30",
                    "Harbour Co-Working",
                    "Operations",
                    "Settled",
                    -165_000,
                    "TX-90418",
                ),
                Transaction::new(
                    "2026-11-29",
                    "Apple Developer Program",
                    "Software",
                    "Settled",
                    -9_900,
                    "TX-90402",
                ),
                Transaction::new(
                    "2026-11-28",
                    "Global Equities Dividend",
                    "Income",
                    "Settled",
                    142_010,
                    "TX-90390",
                ),
            ],
            filter: LedgerFilter::All,
            daily_outflows: [
                1200.0, 840.0, 2900.0, 1450.0, 4100.0, 980.0, 1650.0, 2240.0, 3680.0, 1920.0,
                2140.0, 4250.0,
            ],
            next_ref: 91_000,
        }
    }

    pub fn account_names(&self) -> Vec<String> {
        self.accounts.iter().map(|a| a.name.clone()).collect()
    }

    pub fn total_cents(&self) -> i64 {
        self.accounts.iter().map(|a| a.balance_cents).sum()
    }

    pub fn vault_cents(&self) -> i64 {
        self.accounts.get(1).map_or(0, |a| a.balance_cents)
    }

    pub fn filtered_transactions(&self) -> Vec<(usize, &Transaction)> {
        self.transactions
            .iter()
            .enumerate()
            .filter(|(_, tx)| self.filter.matches(tx))
            .collect()
    }

    pub fn submit_transfer(
        &mut self,
        from_idx: usize,
        to_idx: usize,
        amount_usd: f64,
        memo: &str,
    ) -> Result<Transaction, &'static str> {
        let cents = (amount_usd.max(0.0) * 100.0).round() as i64;
        if from_idx == to_idx
            || cents <= 0
            || from_idx >= self.accounts.len()
            || to_idx >= self.accounts.len()
        {
            return Err("Choose two different accounts and a positive amount.");
        }
        if self.accounts[from_idx].balance_cents < cents {
            return Err("Insufficient balance in the source account.");
        }
        self.accounts[from_idx].balance_cents -= cents;
        self.accounts[to_idx].balance_cents += cents;

        let to_label = self.accounts[to_idx]
            .name
            .split(' ')
            .next()
            .unwrap_or("Account");
        let label = if memo.trim().is_empty() {
            format!("Internal transfer to {to_label}")
        } else {
            memo.trim().to_string()
        };
        self.next_ref += 7;
        Ok(Transaction::new(
            utc_date(),
            label,
            "Transfer",
            "Settled",
            -cents,
            format!("TX-{}", self.next_ref),
        ))
    }
}

#[derive(Clone, Default)]
pub struct SettlementQueue {
    completed: Arc<Mutex<VecDeque<Transaction>>>,
}

impl SettlementQueue {
    pub fn schedule(&self, tx: Transaction, waker: Option<Waker>) {
        let queue = self.completed.clone();
        run_after(Duration::from_millis(450), move || {
            if let Ok(mut guard) = queue.lock() {
                guard.push_back(tx);
            }
            if let Some(wake) = waker {
                wake();
            }
        });
    }

    pub fn drain(&self) -> Vec<Transaction> {
        self.completed
            .lock()
            .map(|mut q| q.drain(..).collect())
            .unwrap_or_default()
    }
}

pub fn format_cents_plain(cents: i64) -> String {
    let abs = cents.unsigned_abs();
    let whole = abs / 100;
    let frac = abs % 100;
    let sign = if cents < 0 { "-" } else { "" };
    format!("{sign}${}.{frac:02}", with_commas(whole))
}

pub fn format_cents_signed(cents: i64) -> String {
    let abs = cents.unsigned_abs();
    let whole = abs / 100;
    let frac = abs % 100;
    let sign = if cents >= 0 { "+" } else { "-" };
    format!("{sign}${}.{frac:02}", with_commas(whole))
}

pub fn format_cents_whole(cents: i64) -> String {
    let abs = cents.unsigned_abs();
    let whole = (abs + 50) / 100;
    let sign = if cents < 0 { "-" } else { "" };
    format!("{sign}${}", with_commas(whole))
}

fn with_commas(n: u64) -> String {
    let s = n.to_string();
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(b as char);
    }
    out
}

pub fn utc_hms() -> String {
    let secs = web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
        % 86_400;
    format!(
        "{:02}:{:02}:{:02}",
        secs / 3600,
        (secs / 60) % 60,
        secs % 60
    )
}

pub fn utc_date() -> String {
    let days = (web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
        / 86_400) as i64;
    // Civil calendar conversion from Unix epoch days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    format!("{year:04}-{m:02}-{d:02}")
}
