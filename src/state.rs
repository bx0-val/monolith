use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::blocker::EnforcementReport;
use crate::sudoku::{
    compute_technique_hint_with_notes, generate_classic_for_tier, generate_killer_sudoku,
    DifficultyTier, PublicChallenge, PuzzleChallenge, TechniqueHint,
};

pub const DEFAULT_STANDARD_MINS: u64 = 10;
pub const DEFAULT_STRETCH_MINS: u64 = 20;
pub const DEFAULT_KILLER_MINS: u64 = 30;
#[allow(dead_code)]
pub const STANDARD_UNLOCK_SECS: u64 = DEFAULT_STANDARD_MINS * 60;
#[allow(dead_code)]
pub const STRETCH_UNLOCK_SECS: u64 = DEFAULT_STRETCH_MINS * 60;
#[allow(dead_code)]
pub const KILLER_UNLOCK_SECS: u64 = DEFAULT_KILLER_MINS * 60;
pub const MAX_BANKED_SECONDS: u64 = 4 * 60 * 60; // 4 hour cap (14,400s)
pub const MAX_CLASSIC_TIER: u8 = 3; // Classic caps at Tier III · Sharp; Stretch reaches Tier IV · Diabolical
pub const CURRENT_RANK_VERSION: u8 = 2;

pub fn tier_rank_up_threshold(tier: u8) -> u32 {
    match tier {
        1 => 5, // 5 Classic solves (or mix with Stretch +2) for Tier I -> Tier II
        2 => 8, // 8 Classic solves (or 4 Stretch solves) for Tier II -> Tier III
        _ => 0, // Tier III is max Classic rank
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RankChange {
    Unchanged,
    Promoted,
    Demoted,
}

/// Compute rank progress delta for a solved Classic or Stretch puzzle.
/// - Classic: clean (0 hints) = +1; with hints = -1 per distinct hint (capped at -3).
/// - Stretch: clean (0 hints) = +2; 1 hint = 0 (neutral); 2 hints = -1; 3+ hints = -2.
pub fn rank_delta_for_solve(is_stretch: bool, hints_used: u32) -> i32 {
    if is_stretch {
        match hints_used {
            0 => 2,
            1 => 0,
            2 => -1,
            _ => -2,
        }
    } else if hints_used == 0 {
        1
    } else {
        -(hints_used.min(3) as i32)
    }
}

fn hint_board_fingerprint(grid: &[u8], notes: &[u16]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &v in grid {
        h ^= v as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    for &n in notes {
        h ^= n as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

const MAX_SINGLE_TICK_DRAIN_SECS: u64 = 15;
const PERIODIC_SAVE_SECS: u64 = 10;
const ACTIVITY_WINDOW_SECS: u64 = 10;
const MEANINGFUL_BYTES_PER_WINDOW: u64 = 24 * 1024;
const MEANINGFUL_CONNS_PER_WINDOW: u64 = 3;
const TAB_CLOSED_IDLE_SECS: u64 = 20;
const TAB_CLOSED_MAX_REFUND_SECS: u64 = 20;
const BG_TAB_IDLE_SECS: u64 = 60;
const BG_TAB_MAX_REFUND_SECS: u64 = 30;
const MIN_VISITED_SESSION_CHARGE_SECS: u64 = 10;

fn default_sites() -> Vec<String> {
    vec!["instagram.com".to_string(), "x.com".to_string()]
}

fn default_skill_tier() -> u8 {
    1
}

fn default_stretch() -> PuzzleChallenge {
    generate_classic_for_tier(DifficultyTier::Tier2Focused)
}

fn default_standard_mins() -> u64 {
    DEFAULT_STANDARD_MINS
}

fn default_stretch_mins() -> u64 {
    DEFAULT_STRETCH_MINS
}

fn default_killer_mins() -> u64 {
    DEFAULT_KILLER_MINS
}

pub fn validate_allowances(standard: u64, stretch: u64, killer: u64) -> Result<(u64, u64, u64), String> {
    if !(1..=60).contains(&standard) {
        return Err("Standard allowance must be between 1 and 60 minutes.".to_string());
    }
    if !(5..=120).contains(&stretch) {
        return Err("Stretch allowance must be between 5 and 120 minutes.".to_string());
    }
    if !(10..=180).contains(&killer) {
        return Err("Killer allowance must be between 10 and 180 minutes.".to_string());
    }
    if standard > stretch || stretch > killer {
        return Err("Harder puzzles must award at least as much time as easier ones (Standard ≤ Stretch ≤ Killer).".to_string());
    }
    Ok((standard, stretch, killer))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PuzzleDraft {
    pub values: Vec<u8>,
    pub notes: Vec<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistedState {
    #[serde(default)]
    pub unlocked_until: u64,
    #[serde(default)]
    pub banked_seconds: u64,
    #[serde(default)]
    pub setup_completed: bool,
    #[serde(default = "default_standard_mins")]
    pub reward_standard_mins: u64,
    #[serde(default = "default_stretch_mins")]
    pub reward_stretch_mins: u64,
    #[serde(default = "default_killer_mins")]
    pub reward_killer_mins: u64,
    #[serde(default = "default_sites")]
    pub blocked_sites: Vec<String>,
    #[serde(default = "default_skill_tier")]
    pub skill_tier: u8,
    #[serde(default)]
    pub tier_solves: u32,
    #[serde(default)]
    pub rank_version: u8,
    #[serde(default)]
    pub puzzle_hints: HashMap<String, u32>,
    pub access_classic: PuzzleChallenge,
    #[serde(default = "default_stretch")]
    pub access_stretch: PuzzleChallenge,
    pub access_killer: PuzzleChallenge,
    pub disable_challenge: PuzzleChallenge,
    #[serde(default)]
    pub drafts: HashMap<String, PuzzleDraft>,
    pub puzzles_solved: u64,
    pub unlock_sessions: u64,
}

#[derive(Debug, Default)]
pub struct TrafficMeter {
    pub total_bytes: AtomicU64,
    pub total_conns: AtomicU64,
    pub active_conns: AtomicUsize,
}

impl TrafficMeter {
    pub fn snapshot(&self) -> (u64, u64, usize) {
        (
            self.total_bytes.load(Ordering::Relaxed),
            self.total_conns.load(Ordering::Relaxed),
            self.active_conns.load(Ordering::Relaxed),
        )
    }

    pub fn record_bytes(&self, n: u64) {
        self.total_bytes.fetch_add(n, Ordering::Relaxed);
    }

    pub fn record_conn_open(&self) {
        self.total_conns.fetch_add(1, Ordering::Relaxed);
        self.active_conns.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_conn_close(&self) {
        self.active_conns.fetch_sub(1, Ordering::Relaxed);
    }
}

#[derive(Debug, Clone)]
pub struct ActiveSession {
    pub last_tick: Instant,
    pub last_persisted: Instant,
    #[allow(dead_code)]
    pub started_at: Instant,
    pub session_initial_bank: u64,
    pub net_drained: u64,
    pub saw_passthrough: bool,
    pub last_meaningful_activity: Instant,
    pub zero_conns_since: Option<Instant>,
    pub window_start: Instant,
    pub window_start_bytes: u64,
    pub window_start_conns: u64,
    pub session_start_bytes: u64,
    pub session_start_conns: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionTick {
    Locked,
    Active,
    Expired,
    AutoBankedSleep,
    AutoBankedIdle { refunded_secs: u64 },
}

impl SessionTick {
    pub fn is_locked(self) -> bool {
        !matches!(self, SessionTick::Active)
    }
}

pub struct AppState {
    pub data: PersistedState,
    pub state_path: PathBuf,
    pub is_service: bool,
    pub enforcement: EnforcementReport,
    pub sites_version: u64,
    pub active_session: Option<ActiveSession>,
    pub locked_flag: Arc<AtomicBool>,
    pub traffic_meter: Arc<TrafficMeter>,
    pub last_expired_at: Option<Instant>,
    pub seen_hint_fingerprints: HashMap<String, HashSet<u64>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PublicStateResponse {
    pub locked: bool,
    pub session_active: bool,
    pub banked_seconds: u64,
    pub auto_bank_active: bool,
    pub recently_expired: bool,
    pub remaining_seconds: u64,
    pub is_service: bool,
    pub no_ca: bool,
    pub skill_tier: u8,
    pub skill_label: String,
    pub tier_solves: u32,
    pub tier_next_threshold: u32,
    pub classic_hints_used: u32,
    pub stretch_hints_used: u32,
    pub wfp_active: bool,
    pub wfp_filter_count: usize,
    pub hosts_active: bool,
    pub killed_connections: usize,
    pub last_error: Option<String>,
    pub puzzles_solved: u64,
    pub unlock_sessions: u64,
    pub blocked_sites: Vec<String>,
    pub setup_completed: bool,
    pub reward_standard_mins: u64,
    pub reward_stretch_mins: u64,
    pub reward_killer_mins: u64,
    pub access_classic: PublicChallenge,
    pub access_stretch: PublicChallenge,
    pub access_killer: PublicChallenge,
    pub disable_challenge: PublicChallenge,
    pub drafts: HashMap<String, PuzzleDraft>,
}

pub enum SolveOutcome {
    UnlockedAccess(u64, RankChange), // (minutes, rank_change)
    RemovedSite(String),
    UpdatedAllowances(u64, u64, u64),
    DisabledUtility,
}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn normalize_domain(raw: &str) -> Result<String, String> {
    let mut s = raw.trim().to_lowercase();
    if let Some(rest) = s.strip_prefix("https://") {
        s = rest.to_string();
    } else if let Some(rest) = s.strip_prefix("http://") {
        s = rest.to_string();
    }
    if let Some((host, _)) = s.split_once('/') {
        s = host.to_string();
    }
    if let Some((host, _)) = s.split_once(':') {
        s = host.to_string();
    }
    if let Some(rest) = s.strip_prefix("www.") {
        s = rest.to_string();
    }
    let s = s.trim_matches('.').to_string();

    if s.is_empty()
        || !s.contains('.')
        || s.len() > 128
        || s == "localhost"
        || !s
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-')
    {
        return Err("Enter a valid domain such as reddit.com or tiktok.com.".to_string());
    }

    if s == "twitter.com" {
        return Ok("x.com".to_string());
    }
    Ok(s)
}

impl AppState {
    fn migrate_persisted_state(data: &mut PersistedState, now: u64) {
        if data.banked_seconds == 0 && data.unlocked_until > now {
            data.banked_seconds = (data.unlocked_until - now).min(MAX_BANKED_SECONDS);
        }
        if data.unlocked_until != 0 {
            data.unlocked_until = 0;
        }
        data.banked_seconds = data.banked_seconds.min(MAX_BANKED_SECONDS);
        // Existing users upgrading from < v0.9.0 shouldn't be interrupted by first-launch setup.
        if !data.setup_completed
            && (data.puzzles_solved > 0 || data.unlock_sessions > 0 || data.banked_seconds > 0)
        {
            data.setup_completed = true;
        }
        if validate_allowances(
            data.reward_standard_mins,
            data.reward_stretch_mins,
            data.reward_killer_mins,
        )
        .is_err()
        {
            data.reward_standard_mins = DEFAULT_STANDARD_MINS;
            data.reward_stretch_mins = DEFAULT_STRETCH_MINS;
            data.reward_killer_mins = DEFAULT_KILLER_MINS;
        }
        // One-time recalibration for pre-v0.9.4 saves whose ranks were inflated before
        // slower climbing, Classic tier capping, and hint penalties existed.
        if data.rank_version < CURRENT_RANK_VERSION {
            data.rank_version = CURRENT_RANK_VERSION;
            data.skill_tier = 1;
            data.tier_solves = 0;
            data.puzzle_hints.clear();
            for old_id in [
                data.access_classic.id.clone(),
                data.access_stretch.id.clone(),
                data.disable_challenge.id.clone(),
            ] {
                data.drafts.remove(&old_id);
            }
            let tier = DifficultyTier::Tier1Foundations;
            data.access_classic = generate_classic_for_tier(tier);
            data.access_stretch = generate_classic_for_tier(tier.next());
            data.disable_challenge = generate_classic_for_tier(tier.next());
        }
        if data.skill_tier == 0 {
            data.skill_tier = 1;
        } else if data.skill_tier > MAX_CLASSIC_TIER {
            data.skill_tier = MAX_CLASSIC_TIER;
            data.tier_solves = 0;
        } else if data.skill_tier == MAX_CLASSIC_TIER {
            data.tier_solves = 0;
        }
        if data.access_classic.difficulty_label.contains("EXTREME")
            || data.access_classic.difficulty_label.contains("DIABOLICAL")
            || data.access_classic.difficulty_label.contains("Tier IV")
        {
            data.drafts.remove(&data.access_classic.id);
            data.access_classic =
                generate_classic_for_tier(DifficultyTier::from_u8(data.skill_tier));
        }
        let diabolical_label = DifficultyTier::Tier4Diabolical.name();
        for ch in [&mut data.access_stretch, &mut data.disable_challenge] {
            if matches!(
                ch.difficulty_label.as_str(),
                "EXTREME · TIER V" | "DIABOLICAL · TIER IV" | "HARD · TIER III"
            ) {
                ch.difficulty_label = diabolical_label.to_string();
            }
        }
    }

    pub fn load_or_init(is_service: bool) -> Self {
        let state_path = if is_service {
            #[cfg(windows)]
            let dir = PathBuf::from(r"C:\ProgramData\Monolith");
            #[cfg(not(windows))]
            let dir = PathBuf::from("/var/lib/monolith");
            let _ = fs::create_dir_all(&dir);
            dir.join("state.json")
        } else {
            std::env::temp_dir().join("monolith-dev-state.json")
        };

        let mut data = if let Ok(raw) = fs::read_to_string(&state_path) {
            serde_json::from_str::<PersistedState>(&raw).unwrap_or_else(|_| Self::fresh_state())
        } else {
            Self::fresh_state()
        };

        Self::migrate_persisted_state(&mut data, now_unix());

        let st = Self {
            data,
            state_path,
            is_service,
            enforcement: EnforcementReport::default(),
            sites_version: 1,
            active_session: None,
            locked_flag: Arc::new(AtomicBool::new(true)),
            traffic_meter: Arc::new(TrafficMeter::default()),
            last_expired_at: None,
            seen_hint_fingerprints: HashMap::new(),
        };
        st.save();
        st
    }

    fn fresh_state() -> PersistedState {
        // Start at Tier 1 (Foundations / Rank Setter): solvable with singles, challenging enough to pause scrolling
        let tier = DifficultyTier::Tier1Foundations;
        PersistedState {
            unlocked_until: 0,
            banked_seconds: 0,
            setup_completed: false,
            reward_standard_mins: DEFAULT_STANDARD_MINS,
            reward_stretch_mins: DEFAULT_STRETCH_MINS,
            reward_killer_mins: DEFAULT_KILLER_MINS,
            blocked_sites: default_sites(),
            skill_tier: tier.as_u8(),
            tier_solves: 0,
            rank_version: CURRENT_RANK_VERSION,
            puzzle_hints: HashMap::new(),
            access_classic: generate_classic_for_tier(tier),
            access_stretch: generate_classic_for_tier(tier.next()),
            access_killer: generate_killer_sudoku(),
            disable_challenge: generate_classic_for_tier(tier.next()),
            drafts: HashMap::new(),
            puzzles_solved: 0,
            unlock_sessions: 0,
        }
    }

    pub fn save(&self) {
        if let Ok(json) = serde_json::to_string_pretty(&self.data) {
            let _ = fs::write(&self.state_path, json);
            #[cfg(unix)]
            if self.is_service {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&self.state_path, fs::Permissions::from_mode(0o600));
            }
        }
    }

    pub fn is_session_active(&self) -> bool {
        self.active_session.is_some() && self.data.banked_seconds > 0
    }

    pub fn start_session(&mut self) -> Result<u64, String> {
        self.start_session_at(Instant::now())
    }

    fn start_session_at(&mut self, now: Instant) -> Result<u64, String> {
        if self.data.banked_seconds == 0 {
            return Err("No banked time available. Solve a puzzle to earn time.".to_string());
        }
        if self.active_session.is_some() {
            self.locked_flag.store(false, Ordering::Release);
            return Ok(self.data.banked_seconds);
        }

        let (bytes, conns, active_conns) = self.traffic_meter.snapshot();
        self.active_session = Some(ActiveSession {
            last_tick: now,
            last_persisted: now,
            started_at: now,
            session_initial_bank: self.data.banked_seconds,
            net_drained: 0,
            saw_passthrough: false,
            last_meaningful_activity: now,
            zero_conns_since: if active_conns == 0 { Some(now) } else { None },
            window_start: now,
            window_start_bytes: bytes,
            window_start_conns: conns,
            session_start_bytes: bytes,
            session_start_conns: conns,
        });
        self.locked_flag.store(false, Ordering::Release);
        self.last_expired_at = None;
        self.data.unlock_sessions += 1;
        self.save();
        Ok(self.data.banked_seconds)
    }

    pub fn pause_and_bank(&mut self) -> u64 {
        self.pause_and_bank_at(Instant::now())
    }

    fn pause_and_bank_at(&mut self, now: Instant) -> u64 {
        if let Some(sess) = self.active_session.as_mut() {
            let elapsed = now.saturating_duration_since(sess.last_tick).as_secs();
            if elapsed > 0 && elapsed <= MAX_SINGLE_TICK_DRAIN_SECS {
                let drain = elapsed.min(self.data.banked_seconds);
                self.data.banked_seconds -= drain;
                sess.net_drained = sess.net_drained.saturating_add(drain);
            }
            self.active_session = None;
            self.locked_flag.store(true, Ordering::Release);
            self.save();
        } else {
            self.locked_flag.store(true, Ordering::Release);
        }
        self.data.banked_seconds
    }

    pub fn earn_time(&mut self, secs: u64) {
        self.earn_time_at(secs, Instant::now());
    }

    fn earn_time_at(&mut self, secs: u64, now: Instant) {
        let new_bank = self
            .data
            .banked_seconds
            .saturating_add(secs)
            .min(MAX_BANKED_SECONDS);
        self.data.banked_seconds = new_bank;

        if let Some(sess) = self.active_session.as_mut() {
            sess.session_initial_bank = sess
                .session_initial_bank
                .saturating_add(secs)
                .min(MAX_BANKED_SECONDS);
            self.locked_flag.store(false, Ordering::Release);
            self.last_expired_at = None;
            self.save();
        } else if new_bank > 0 {
            let _ = self.start_session_at(now);
        } else {
            self.save();
        }
    }

    pub fn tick_session(&mut self) -> SessionTick {
        self.tick_session_at(Instant::now())
    }

    fn tick_session_at(&mut self, now: Instant) -> SessionTick {
        let Some(mut sess) = self.active_session.take() else {
            self.locked_flag.store(true, Ordering::Release);
            return SessionTick::Locked;
        };

        let elapsed = now.saturating_duration_since(sess.last_tick).as_secs();

        // OS sleep / hibernate detection (>15s single-tick jump): drain 0s and auto-bank immediately
        if elapsed > MAX_SINGLE_TICK_DRAIN_SECS {
            self.locked_flag.store(true, Ordering::Release);
            self.save();
            return SessionTick::AutoBankedSleep;
        }

        // Drain whole monotonic seconds
        if elapsed > 0 {
            let drain = elapsed.min(self.data.banked_seconds);
            self.data.banked_seconds -= drain;
            sess.net_drained = sess.net_drained.saturating_add(drain);
            sess.last_tick += Duration::from_secs(elapsed);
        }

        if self.data.banked_seconds == 0 {
            self.locked_flag.store(true, Ordering::Release);
            self.last_expired_at = Some(now);
            self.save();
            return SessionTick::Expired;
        }

        let mut need_save = false;
        if now.saturating_duration_since(sess.last_persisted).as_secs() >= PERIODIC_SAVE_SECS {
            sess.last_persisted = now;
            need_save = true;
        }

        // TrafficMeter auto-bank heuristics (only active once passthrough traffic is observed)
        let (bytes, conns, active_conns) = self.traffic_meter.snapshot();
        if !sess.saw_passthrough
            && (bytes > sess.session_start_bytes
                || conns > sess.session_start_conns
                || active_conns > 0)
        {
            sess.saw_passthrough = true;
            sess.last_meaningful_activity = now;
            sess.window_start = now;
            sess.window_start_bytes = bytes;
            sess.window_start_conns = conns;
        }

        if active_conns == 0 {
            if sess.zero_conns_since.is_none() {
                sess.zero_conns_since = Some(now);
            }
        } else {
            sess.zero_conns_since = None;
        }

        if sess.saw_passthrough {
            let window_bytes = bytes.saturating_sub(sess.window_start_bytes);
            let window_conns = conns.saturating_sub(sess.window_start_conns);
            let meaningful = window_bytes >= MEANINGFUL_BYTES_PER_WINDOW
                || window_conns >= MEANINGFUL_CONNS_PER_WINDOW;

            if meaningful {
                sess.last_meaningful_activity = now;
                sess.window_start = now;
                sess.window_start_bytes = bytes;
                sess.window_start_conns = conns;
            } else if now.saturating_duration_since(sess.window_start).as_secs()
                >= ACTIVITY_WINDOW_SECS
            {
                sess.window_start = now;
                sess.window_start_bytes = bytes;
                sess.window_start_conns = conns;
            }

            let idle_secs = now
                .saturating_duration_since(sess.last_meaningful_activity)
                .as_secs();

            // 1) Tab closed: active_conns == 0 for >= 20s and idle >= 20s -> auto-bank & refund up to 20s (min 10s charge)
            let zero_conns_idle = active_conns == 0
                && sess
                    .zero_conns_since
                    .is_some_and(|t| now.saturating_duration_since(t).as_secs() >= TAB_CLOSED_IDLE_SECS)
                && idle_secs >= TAB_CLOSED_IDLE_SECS;

            if zero_conns_idle {
                let refundable_cap = sess.net_drained.saturating_sub(MIN_VISITED_SESSION_CHARGE_SECS);
                let refund = TAB_CLOSED_MAX_REFUND_SECS.min(refundable_cap);
                self.data.banked_seconds = self
                    .data
                    .banked_seconds
                    .saturating_add(refund)
                    .min(MAX_BANKED_SECONDS);
                self.locked_flag.store(true, Ordering::Release);
                self.save();
                return SessionTick::AutoBankedIdle {
                    refunded_secs: refund,
                };
            }

            // 2) Background tab open: active_conns > 0 and idle >= 60s -> auto-bank & refund up to 30s (min 10s charge)
            if active_conns > 0 && idle_secs >= BG_TAB_IDLE_SECS {
                let refundable_cap = sess.net_drained.saturating_sub(MIN_VISITED_SESSION_CHARGE_SECS);
                let refund = BG_TAB_MAX_REFUND_SECS.min(refundable_cap);
                self.data.banked_seconds = self
                    .data
                    .banked_seconds
                    .saturating_add(refund)
                    .min(MAX_BANKED_SECONDS);
                self.locked_flag.store(true, Ordering::Release);
                self.save();
                return SessionTick::AutoBankedIdle {
                    refunded_secs: refund,
                };
            }
        }

        self.active_session = Some(sess);
        self.locked_flag.store(false, Ordering::Release);
        if need_save {
            self.save();
        }
        SessionTick::Active
    }

    pub fn check_timer_and_lock_state(&mut self) -> bool {
        self.tick_session().is_locked()
    }

    pub fn remaining_seconds(&self) -> u64 {
        if self.is_session_active() {
            self.data.banked_seconds
        } else {
            0
        }
    }

    pub fn update_enforcement(&mut self, report: EnforcementReport) {
        self.enforcement = report;
    }

    pub fn save_draft(&mut self, id: &str, values: Vec<u8>, notes: Vec<u16>) -> Result<(), String> {
        if values.len() != 81 || notes.len() != 81 {
            return Err("Draft must contain 81 cells.".to_string());
        }
        let valid_id = id == self.data.access_classic.id
            || id == self.data.access_stretch.id
            || id == self.data.access_killer.id
            || id == self.data.disable_challenge.id;
        if !valid_id {
            return Ok(());
        }
        self.data
            .drafts
            .insert(id.to_string(), PuzzleDraft { values, notes });
        let active_ids = [
            self.data.access_classic.id.clone(),
            self.data.access_stretch.id.clone(),
            self.data.access_killer.id.clone(),
            self.data.disable_challenge.id.clone(),
        ];
        self.data.drafts.retain(|k, _| active_ids.contains(k));
        self.save();
        Ok(())
    }

    pub fn get_hint(
        &mut self,
        target: &str,
        grid: &[u8],
        notes: &[u16],
    ) -> Result<TechniqueHint, String> {
        let ch = match target {
            "access_classic" => &self.data.access_classic,
            "access_stretch" => &self.data.access_stretch,
            "access_killer" => &self.data.access_killer,
            "disable" | "remove_site" | "update_allowances" => &self.data.disable_challenge,
            _ => return Err("Unknown puzzle target.".to_string()),
        };
        let ch_id = ch.id.clone();
        let is_ranked = matches!(target, "access_classic" | "access_stretch");
        let hint = compute_technique_hint_with_notes(ch, grid, notes);
        if is_ranked && hint.technique != "Complete" {
            let fp = hint_board_fingerprint(grid, notes);
            if self
                .seen_hint_fingerprints
                .entry(ch_id.clone())
                .or_default()
                .insert(fp)
            {
                *self.data.puzzle_hints.entry(ch_id).or_insert(0) += 1;
                let classic_id = self.data.access_classic.id.clone();
                let stretch_id = self.data.access_stretch.id.clone();
                self.data
                    .puzzle_hints
                    .retain(|k, _| k == &classic_id || k == &stretch_id);
                self.save();
            }
        }
        Ok(hint)
    }

    fn clear_puzzle_tracking(&mut self, id: &str) {
        self.data.puzzle_hints.remove(id);
        self.seen_hint_fingerprints.remove(id);
        self.data.drafts.remove(id);
    }

    pub fn add_site(&mut self, raw: &str) -> Result<String, String> {
        let domain = normalize_domain(raw)?;
        if self.data.blocked_sites.contains(&domain) {
            return Err(format!("{} is already locked.", domain));
        }
        self.data.blocked_sites.push(domain.clone());
        self.data.blocked_sites.sort();
        self.sites_version += 1;
        self.save();
        Ok(domain)
    }

    fn current_tier(&self) -> DifficultyTier {
        DifficultyTier::from_u8(self.data.skill_tier)
    }

    fn apply_rank_delta(&mut self, delta: i32) -> RankChange {
        if delta == 0 {
            return RankChange::Unchanged;
        }
        if delta > 0 {
            if self.data.skill_tier >= MAX_CLASSIC_TIER {
                self.data.tier_solves = 0;
                return RankChange::Unchanged;
            }
            let threshold = tier_rank_up_threshold(self.data.skill_tier);
            if threshold == 0 {
                return RankChange::Unchanged;
            }
            self.data.tier_solves = self.data.tier_solves.saturating_add(delta as u32);
            if self.data.tier_solves >= threshold {
                self.data.skill_tier = (self.data.skill_tier + 1).min(MAX_CLASSIC_TIER);
                self.data.tier_solves = 0;
                return RankChange::Promoted;
            }
            return RankChange::Unchanged;
        }

        // Negative delta: hints lowered rank progress (and can demote a tier)
        let drop = delta.unsigned_abs();
        if self.data.skill_tier >= MAX_CLASSIC_TIER {
            self.data.skill_tier = MAX_CLASSIC_TIER - 1;
            let prev_threshold = tier_rank_up_threshold(self.data.skill_tier);
            self.data.tier_solves = prev_threshold.saturating_sub(1 + drop);
            return RankChange::Demoted;
        }
        if self.data.tier_solves >= drop {
            self.data.tier_solves -= drop;
            RankChange::Unchanged
        } else if self.data.skill_tier > 1 {
            let overflow = drop - self.data.tier_solves;
            self.data.skill_tier -= 1;
            let prev_threshold = tier_rank_up_threshold(self.data.skill_tier);
            self.data.tier_solves = prev_threshold.saturating_sub(1 + overflow);
            RankChange::Demoted
        } else {
            self.data.tier_solves = 0;
            RankChange::Unchanged
        }
    }

    pub fn complete_setup(
        &mut self,
        standard: u64,
        stretch: u64,
        killer: u64,
    ) -> Result<(u64, u64, u64), String> {
        if self.data.setup_completed {
            return Err("Initial setup is already complete.".to_string());
        }
        let (s, st, k) = validate_allowances(standard, stretch, killer)?;
        self.data.reward_standard_mins = s;
        self.data.reward_stretch_mins = st;
        self.data.reward_killer_mins = k;
        self.data.setup_completed = true;
        self.save();
        Ok((s, st, k))
    }

    pub fn tighten_allowances(
        &mut self,
        standard: u64,
        stretch: u64,
        killer: u64,
    ) -> Result<(u64, u64, u64), String> {
        let (s, st, k) = validate_allowances(standard, stretch, killer)?;
        if s > self.data.reward_standard_mins
            || st > self.data.reward_stretch_mins
            || k > self.data.reward_killer_mins
        {
            return Err("Raising allowances requires solving a Diabolical Sudoku.".to_string());
        }
        self.data.reward_standard_mins = s;
        self.data.reward_stretch_mins = st;
        self.data.reward_killer_mins = k;
        self.data.setup_completed = true;
        self.save();
        Ok((s, st, k))
    }

    pub fn submit_solution(
        &mut self,
        target: &str,
        grid: &[u8],
        remove_domain: Option<&str>,
        allowances: Option<(u64, u64, u64)>,
    ) -> Result<SolveOutcome, String> {
        match target {
            "access_classic" => {
                if self.data.access_classic.verify_solution(grid) {
                    self.data.puzzles_solved += 1;
                    let old_id = self.data.access_classic.id.clone();
                    let hints_used = self.data.puzzle_hints.remove(&old_id).unwrap_or(0);
                    self.clear_puzzle_tracking(&old_id);
                    let delta = rank_delta_for_solve(false, hints_used);
                    let rank_change = self.apply_rank_delta(delta);
                    let tier = self.current_tier();
                    self.data.access_classic = generate_classic_for_tier(tier);
                    if rank_change != RankChange::Unchanged {
                        let old_stretch = self.data.access_stretch.id.clone();
                        let old_disable = self.data.disable_challenge.id.clone();
                        self.clear_puzzle_tracking(&old_stretch);
                        self.clear_puzzle_tracking(&old_disable);
                        self.data.access_stretch = generate_classic_for_tier(tier.next());
                        self.data.disable_challenge = generate_classic_for_tier(tier.next());
                    }
                    let mins = self.data.reward_standard_mins;
                    self.earn_time(mins * 60);
                    Ok(SolveOutcome::UnlockedAccess(mins, rank_change))
                } else {
                    Err("Solution is invalid. Check every row, column, and 3×3 box.".to_string())
                }
            }
            "access_stretch" => {
                if self.data.access_stretch.verify_solution(grid) {
                    self.data.puzzles_solved += 1;
                    let old_id = self.data.access_stretch.id.clone();
                    let hints_used = self.data.puzzle_hints.remove(&old_id).unwrap_or(0);
                    self.clear_puzzle_tracking(&old_id);
                    let delta = rank_delta_for_solve(true, hints_used);
                    let rank_change = self.apply_rank_delta(delta);
                    let tier = self.current_tier();
                    self.data.access_stretch = generate_classic_for_tier(tier.next());
                    if rank_change != RankChange::Unchanged {
                        let old_classic = self.data.access_classic.id.clone();
                        let old_disable = self.data.disable_challenge.id.clone();
                        self.clear_puzzle_tracking(&old_classic);
                        self.clear_puzzle_tracking(&old_disable);
                        self.data.access_classic = generate_classic_for_tier(tier);
                        self.data.disable_challenge = generate_classic_for_tier(tier.next());
                    }
                    let mins = self.data.reward_stretch_mins;
                    self.earn_time(mins * 60);
                    Ok(SolveOutcome::UnlockedAccess(mins, rank_change))
                } else {
                    Err("Solution is invalid. Check every row, column, and 3×3 box.".to_string())
                }
            }
            "access_killer" => {
                if self.data.access_killer.verify_solution(grid) {
                    self.data.puzzles_solved += 1;
                    let old_id = self.data.access_killer.id.clone();
                    self.clear_puzzle_tracking(&old_id);
                    self.data.access_killer = generate_killer_sudoku();
                    let mins = self.data.reward_killer_mins;
                    self.earn_time(mins * 60);
                    Ok(SolveOutcome::UnlockedAccess(mins, RankChange::Unchanged))
                } else {
                    Err("Solution violates Sudoku or cage sum rules.".to_string())
                }
            }
            "remove_site" => {
                let Some(dom) = remove_domain else {
                    return Err("No site specified for removal.".to_string());
                };
                let normalized = normalize_domain(dom)?;
                if !self.data.blocked_sites.contains(&normalized) {
                    return Err(format!("{} is not in the locked list.", normalized));
                }
                if self.data.disable_challenge.verify_solution(grid) {
                    self.data.blocked_sites.retain(|s| s != &normalized);
                    self.data.puzzles_solved += 1;
                    let tier = self.current_tier();
                    self.data.disable_challenge = generate_classic_for_tier(tier.next());
                    self.sites_version += 1;
                    self.save();
                    Ok(SolveOutcome::RemovedSite(normalized))
                } else {
                    Err("Solution is invalid. Site remains locked.".to_string())
                }
            }
            "update_allowances" => {
                let Some((raw_s, raw_st, raw_k)) = allowances else {
                    return Err("No allowances provided.".to_string());
                };
                let (s, st, k) = validate_allowances(raw_s, raw_st, raw_k)?;
                if self.data.disable_challenge.verify_solution(grid) {
                    self.data.reward_standard_mins = s;
                    self.data.reward_stretch_mins = st;
                    self.data.reward_killer_mins = k;
                    self.data.setup_completed = true;
                    self.data.puzzles_solved += 1;
                    let tier = self.current_tier();
                    self.data.disable_challenge = generate_classic_for_tier(tier.next());
                    self.save();
                    Ok(SolveOutcome::UpdatedAllowances(s, st, k))
                } else {
                    Err("Solution is invalid. Allowances unchanged.".to_string())
                }
            }
            "disable" => {
                if self.data.disable_challenge.verify_solution(grid) {
                    self.data.puzzles_solved += 1;
                    self.data.unlocked_until = 0;
                    self.active_session = None;
                    self.locked_flag.store(true, Ordering::Release);
                    self.save();
                    Ok(SolveOutcome::DisabledUtility)
                } else {
                    Err("Solution is invalid. Monolith remains active.".to_string())
                }
            }
            _ => Err("Unknown challenge target.".to_string()),
        }
    }

    pub fn to_public(&self) -> PublicStateResponse {
        let session_active = self.is_session_active();
        let banked_seconds = self.data.banked_seconds;
        let auto_bank_active = self
            .active_session
            .as_ref()
            .is_some_and(|s| s.saw_passthrough);
        let recently_expired = !session_active
            && banked_seconds == 0
            && self
                .last_expired_at
                .is_some_and(|t| t.elapsed() < Duration::from_secs(180));
        let tier = self.current_tier();
        let tier_next_threshold = tier_rank_up_threshold(tier.as_u8());
        PublicStateResponse {
            locked: !session_active,
            session_active,
            banked_seconds,
            auto_bank_active,
            recently_expired,
            remaining_seconds: self.remaining_seconds(),
            is_service: self.is_service,
            no_ca: crate::tls::is_no_ca_mode(self.is_service),
            skill_tier: tier.as_u8(),
            skill_label: tier.name().to_string(),
            tier_solves: self.data.tier_solves,
            tier_next_threshold,
            classic_hints_used: self
                .data
                .puzzle_hints
                .get(&self.data.access_classic.id)
                .copied()
                .unwrap_or(0),
            stretch_hints_used: self
                .data
                .puzzle_hints
                .get(&self.data.access_stretch.id)
                .copied()
                .unwrap_or(0),
            wfp_active: self.enforcement.wfp_active,
            wfp_filter_count: self.enforcement.wfp_filter_count,
            hosts_active: self.enforcement.hosts_active,
            killed_connections: self.enforcement.killed_connections,
            last_error: self.enforcement.last_error.clone(),
            puzzles_solved: self.data.puzzles_solved,
            unlock_sessions: self.data.unlock_sessions,
            blocked_sites: self.data.blocked_sites.clone(),
            setup_completed: self.data.setup_completed,
            reward_standard_mins: self.data.reward_standard_mins,
            reward_stretch_mins: self.data.reward_stretch_mins,
            reward_killer_mins: self.data.reward_killer_mins,
            access_classic: self.data.access_classic.to_public(),
            access_stretch: self.data.access_stretch.to_public(),
            access_killer: self.data.access_killer.to_public(),
            disable_challenge: self.data.disable_challenge.to_public(),
            drafts: self.data.drafts.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_test_state(tag: &str) -> (AppState, PathBuf) {
        let tmp = std::env::temp_dir().join(format!(
            "monolith-test-{}-{}.json",
            tag,
            now_unix()
        ));
        let st = AppState {
            data: AppState::fresh_state(),
            state_path: tmp.clone(),
            is_service: false,
            enforcement: EnforcementReport::default(),
            sites_version: 1,
            active_session: None,
            locked_flag: Arc::new(AtomicBool::new(true)),
            traffic_meter: Arc::new(TrafficMeter::default()),
            last_expired_at: None,
            seen_hint_fingerprints: HashMap::new(),
        };
        (st, tmp)
    }

    #[test]
    fn end_to_end_ranked_unlock_hint_remove_and_disable_flows() {
        let (mut st, tmp) = make_test_state("e2e");

        assert_eq!(st.data.skill_tier, 1);
        assert!(st.check_timer_and_lock_state());

        // Hint engine works on empty/partial board (and records 1 hint on access_classic)
        let classic_puzzle = st.data.access_classic.puzzle.clone();
        let hint = st.get_hint("access_classic", &classic_puzzle, &[]).unwrap();
        assert!(!hint.technique.is_empty());
        assert!(!hint.message.is_empty());

        // 1. Solve hinted Standard (Tier I) -> penalty -1 floored at 0/5, then clean solve -> 1/5
        let classic_sol = st.data.access_classic.solution.clone();
        let res = st.submit_solution("access_classic", &classic_sol, None, None);
        assert!(matches!(
            res,
            Ok(SolveOutcome::UnlockedAccess(10, RankChange::Unchanged))
        ));
        assert_eq!(st.data.skill_tier, 1);
        assert_eq!(st.data.tier_solves, 0);
        let _ = st.pause_and_bank();

        let classic_sol2 = st.data.access_classic.solution.clone();
        let res = st.submit_solution("access_classic", &classic_sol2, None, None);
        assert!(matches!(
            res,
            Ok(SolveOutcome::UnlockedAccess(10, RankChange::Unchanged))
        ));
        assert_eq!(st.data.skill_tier, 1);
        assert_eq!(st.data.tier_solves, 1);
        assert!(st.is_session_active());
        assert!(!st.locked_flag.load(Ordering::Acquire));
        assert!(st.remaining_seconds() >= (2 * STANDARD_UNLOCK_SECS) - 4);
        assert!(st.remaining_seconds() <= 2 * STANDARD_UNLOCK_SECS);

        // 2. Pause & Bank + Solve Stretch twice (+2 each -> 3/5, then 5/5) -> promotes to Tier 2!
        let banked_after_pause = st.pause_and_bank();
        assert!(!st.is_session_active());
        assert!(st.locked_flag.load(Ordering::Acquire));
        assert!(banked_after_pause >= STANDARD_UNLOCK_SECS - 2);

        let stretch_sol = st.data.access_stretch.solution.clone();
        let res = st.submit_solution("access_stretch", &stretch_sol, None, None);
        assert!(matches!(
            res,
            Ok(SolveOutcome::UnlockedAccess(20, RankChange::Unchanged))
        ));
        assert_eq!(st.data.skill_tier, 1);
        assert_eq!(st.data.tier_solves, 3);

        let _ = st.pause_and_bank();
        let stretch_sol2 = st.data.access_stretch.solution.clone();
        let res = st.submit_solution("access_stretch", &stretch_sol2, None, None);
        assert!(matches!(
            res,
            Ok(SolveOutcome::UnlockedAccess(20, RankChange::Promoted))
        ));
        assert_eq!(st.data.skill_tier, 2);
        assert_eq!(st.data.tier_solves, 0);
        assert!(st.remaining_seconds() >= banked_after_pause + (2 * STRETCH_UNLOCK_SECS) - 4);

        // 3. Pause & Bank + Solve Killer -> stacks +30 minutes, does not change Classic rank
        let banked_after_stretch = st.pause_and_bank();
        let killer_sol = st.data.access_killer.solution.clone();
        let res = st.submit_solution("access_killer", &killer_sol, None, None);
        assert!(matches!(
            res,
            Ok(SolveOutcome::UnlockedAccess(30, RankChange::Unchanged))
        ));
        assert_eq!(st.data.skill_tier, 2);
        assert!(st.remaining_seconds() >= banked_after_stretch + KILLER_UNLOCK_SECS - 2);

        // 4. Add & Remove site
        assert_eq!(st.add_site("reddit.com"), Ok("reddit.com".to_string()));
        let disable_sol = st.data.disable_challenge.solution.clone();
        let res = st.submit_solution("remove_site", &disable_sol, Some("reddit.com"), None);
        assert!(matches!(res, Ok(SolveOutcome::RemovedSite(ref d)) if d == "reddit.com"));

        // 5. Disable
        let final_sol = st.data.disable_challenge.solution.clone();
        let res = st.submit_solution("disable", &final_sol, None, None);
        assert!(matches!(res, Ok(SolveOutcome::DisabledUtility)));
        assert!(st.locked_flag.load(Ordering::Acquire));

        let _ = fs::remove_file(tmp);
    }

    #[test]
    fn test_first_launch_setup_and_ratchet_allowances() {
        let (mut st, tmp) = make_test_state("allowances");
        assert!(!st.data.setup_completed);
        assert_eq!(st.data.reward_standard_mins, 10);
        assert_eq!(st.data.reward_stretch_mins, 20);
        assert_eq!(st.data.reward_killer_mins, 30);

        // Invalid ordering rejected
        assert!(st.complete_setup(30, 20, 10).is_err());

        // First-launch setup locks in custom allowances (5 / 15 / 60)
        assert_eq!(st.complete_setup(5, 15, 60), Ok((5, 15, 60)));
        assert!(st.data.setup_completed);
        assert!(st.complete_setup(10, 20, 30).is_err()); // Cannot re-run setup

        // Solving classic awards the custom 5 minutes
        let sol = st.data.access_classic.solution.clone();
        let res = st.submit_solution("access_classic", &sol, None, None);
        assert!(matches!(
            res,
            Ok(SolveOutcome::UnlockedAccess(5, RankChange::Unchanged))
        ));
        assert!(st.remaining_seconds() <= 5 * 60 && st.remaining_seconds() >= 5 * 60 - 2);
        let _ = st.pause_and_bank();

        // Tightening (5 / 10 / 45) is instant
        assert_eq!(st.tighten_allowances(5, 10, 45), Ok((5, 10, 45)));

        // Loosening (15 / 30 / 90) is rejected without solving Diabolical Sudoku
        assert!(st.tighten_allowances(15, 30, 90).is_err());

        // Solving Diabolical Sudoku unlocks raising allowances
        let gate_sol = st.data.disable_challenge.solution.clone();
        let res = st.submit_solution("update_allowances", &gate_sol, None, Some((15, 30, 90)));
        assert!(matches!(res, Ok(SolveOutcome::UpdatedAllowances(15, 30, 90))));
        assert_eq!(st.data.reward_standard_mins, 15);
        assert_eq!(st.data.reward_stretch_mins, 30);
        assert_eq!(st.data.reward_killer_mins, 90);

        let _ = fs::remove_file(tmp);
    }

    #[test]
    fn test_banking_and_stacking() {
        let (mut st, tmp) = make_test_state("bank-stack");
        let t0 = Instant::now();

        // Locked empty: cannot start session
        assert!(st.start_session_at(t0).is_err());
        let pub0 = st.to_public();
        assert!(pub0.locked);
        assert!(!pub0.session_active);
        assert_eq!(pub0.banked_seconds, 0);
        assert_eq!(pub0.remaining_seconds, 0);

        // Earn 10 min -> starts active session
        st.earn_time_at(STANDARD_UNLOCK_SECS, t0);
        assert!(st.is_session_active());
        assert_eq!(st.data.banked_seconds, 600);
        assert!(!st.locked_flag.load(Ordering::Acquire));

        // Drain 10s, then pause & bank
        assert_eq!(st.tick_session_at(t0 + Duration::from_secs(10)), SessionTick::Active);
        assert_eq!(st.data.banked_seconds, 590);
        let saved = st.pause_and_bank_at(t0 + Duration::from_secs(12));
        assert_eq!(saved, 588);
        assert!(!st.is_session_active());
        assert!(st.locked_flag.load(Ordering::Acquire));
        let pub_banked = st.to_public();
        assert!(pub_banked.locked);
        assert!(!pub_banked.session_active);
        assert_eq!(pub_banked.banked_seconds, 588);
        assert_eq!(pub_banked.remaining_seconds, 0);

        // Resume banked time without solving a puzzle
        assert_eq!(st.start_session_at(t0 + Duration::from_secs(100)), Ok(588));
        assert!(st.is_session_active());
        assert!(!st.locked_flag.load(Ordering::Acquire));

        // Stack another 20 min while active
        st.earn_time_at(STRETCH_UNLOCK_SECS, t0 + Duration::from_secs(100));
        assert_eq!(st.data.banked_seconds, 588 + 1200);

        let _ = fs::remove_file(tmp);
    }

    #[test]
    fn test_bank_cap_at_4h() {
        let (mut st, tmp) = make_test_state("cap-4h");
        let t0 = Instant::now();

        st.earn_time_at(MAX_BANKED_SECONDS - 100, t0);
        assert_eq!(st.data.banked_seconds, MAX_BANKED_SECONDS - 100);

        // Earning another 30m caps cleanly at 4h (14,400s)
        st.earn_time_at(KILLER_UNLOCK_SECS, t0);
        assert_eq!(st.data.banked_seconds, MAX_BANKED_SECONDS);

        let _ = fs::remove_file(tmp);
    }

    #[test]
    fn test_legacy_unlocked_until_migration() {
        let mut data = AppState::fresh_state();
        let now = 1_700_000_000;
        data.unlocked_until = now + 450;
        data.banked_seconds = 0;

        AppState::migrate_persisted_state(&mut data, now);
        assert_eq!(data.banked_seconds, 450);
        assert_eq!(data.unlocked_until, 0);

        // Legacy unlocked_until exceeding 4h gets capped at MAX_BANKED_SECONDS
        let mut big = AppState::fresh_state();
        big.unlocked_until = now + 99_999;
        big.banked_seconds = 0;
        AppState::migrate_persisted_state(&mut big, now);
        assert_eq!(big.banked_seconds, MAX_BANKED_SECONDS);
        assert_eq!(big.unlocked_until, 0);

        // Expired legacy unlocked_until migrates to 0
        let mut expired = AppState::fresh_state();
        expired.unlocked_until = now - 50;
        expired.banked_seconds = 0;
        AppState::migrate_persisted_state(&mut expired, now);
        assert_eq!(expired.banked_seconds, 0);
        assert_eq!(expired.unlocked_until, 0);
    }

    #[test]
    fn test_os_sleep_drains_zero_and_auto_banks() {
        let (mut st, tmp) = make_test_state("os-sleep");
        let t0 = Instant::now();

        st.earn_time_at(600, t0);
        assert_eq!(st.tick_session_at(t0 + Duration::from_secs(5)), SessionTick::Active);
        assert_eq!(st.data.banked_seconds, 595);

        // Simulate OS sleep/hibernate jump of 300s (>15s): drains 0s and auto-banks
        let tick = st.tick_session_at(t0 + Duration::from_secs(305));
        assert_eq!(tick, SessionTick::AutoBankedSleep);
        assert_eq!(st.data.banked_seconds, 595);
        assert!(!st.is_session_active());
        assert!(st.locked_flag.load(Ordering::Acquire));

        let _ = fs::remove_file(tmp);
    }

    #[test]
    fn test_tab_closed_auto_bank_refund_and_min_charge() {
        let (mut st, tmp) = make_test_state("tab-closed");
        let t0 = Instant::now();

        st.earn_time_at(600, t0);

        // User visits site for 25s (active connection + meaningful bytes)
        st.traffic_meter.record_conn_open();
        st.traffic_meter.record_bytes(40 * 1024);
        assert_eq!(st.tick_session_at(t0 + Duration::from_secs(10)), SessionTick::Active);
        assert!(st.to_public().auto_bank_active);

        st.traffic_meter.record_bytes(40 * 1024);
        assert_eq!(st.tick_session_at(t0 + Duration::from_secs(20)), SessionTick::Active);
        assert_eq!(st.data.banked_seconds, 580);

        // User closes tab at t=25s -> active_conns drops to 0
        st.traffic_meter.record_conn_close();
        assert_eq!(st.tick_session_at(t0 + Duration::from_secs(25)), SessionTick::Active);
        assert_eq!(st.data.banked_seconds, 575);

        // Tick every 5s while idle with 0 active conns; at t=45s (20s after zero_conns_since=25s and >=20s since last meaningful=20s)
        assert_eq!(st.tick_session_at(t0 + Duration::from_secs(30)), SessionTick::Active);
        assert_eq!(st.tick_session_at(t0 + Duration::from_secs(35)), SessionTick::Active);
        assert_eq!(st.tick_session_at(t0 + Duration::from_secs(40)), SessionTick::Active);
        let tick = st.tick_session_at(t0 + Duration::from_secs(45));
        // Total drained = 45s; refund up to 20s (min 10s charge -> 45 - 10 = 35 >= 20 -> refund 20s)
        assert_eq!(tick, SessionTick::AutoBankedIdle { refunded_secs: 20 });
        assert_eq!(st.data.banked_seconds, 575); // 600 - 45 + 20 = 575
        assert!(!st.is_session_active());
        assert!(st.locked_flag.load(Ordering::Acquire));

        // Verify minimum 10s session charge floor: quick 2s visit then close tab
        let t1 = t0 + Duration::from_secs(100);
        assert_eq!(st.start_session_at(t1), Ok(575));
        st.traffic_meter.record_conn_open();
        st.traffic_meter.record_bytes(30 * 1024);
        assert_eq!(st.tick_session_at(t1 + Duration::from_secs(2)), SessionTick::Active);
        st.traffic_meter.record_conn_close();
        assert_eq!(st.tick_session_at(t1 + Duration::from_secs(3)), SessionTick::Active);
        assert_eq!(st.tick_session_at(t1 + Duration::from_secs(13)), SessionTick::Active);
        let tick2 = st.tick_session_at(t1 + Duration::from_secs(23));
        // Total drained = 23s; min 10s charge -> max refund = 13s (not 20s!)
        assert_eq!(tick2, SessionTick::AutoBankedIdle { refunded_secs: 13 });
        assert_eq!(st.data.banked_seconds, 565); // 575 - 23 + 13 = 565 (net 10s charged)

        let _ = fs::remove_file(tmp);
    }

    #[test]
    fn test_background_tab_auto_bank_refund_and_heartbeat_filtering() {
        let (mut st, tmp) = make_test_state("bg-tab");
        let t0 = Instant::now();

        st.earn_time_at(600, t0);

        // User opens tab and actively loads page
        st.traffic_meter.record_conn_open();
        st.traffic_meter.record_bytes(64 * 1024);
        assert_eq!(st.tick_session_at(t0 + Duration::from_secs(10)), SessionTick::Active);
        assert_eq!(st.data.banked_seconds, 590);

        // Tab left open in background for 60s with small 2 KB heartbeats every 10s (< 24 KB threshold)
        for step in 1..=6 {
            let now = t0 + Duration::from_secs(10 + step * 10);
            st.traffic_meter.record_bytes(2 * 1024);
            let tick = st.tick_session_at(now);
            if step < 6 {
                assert_eq!(tick, SessionTick::Active);
            } else {
                // At t=70s (60s idle with active_conns > 0), auto-banks & refunds 30s
                assert_eq!(tick, SessionTick::AutoBankedIdle { refunded_secs: 30 });
            }
        }
        // Drained 70s, refunded 30s -> 560s left
        assert_eq!(st.data.banked_seconds, 560);
        assert!(!st.is_session_active());
        assert!(st.locked_flag.load(Ordering::Acquire));

        let _ = fs::remove_file(tmp);
    }

    #[test]
    fn test_doh_no_passthrough_never_auto_banks_or_refunds() {
        let (mut st, tmp) = make_test_state("doh-no-pt");
        let t0 = Instant::now();

        st.earn_time_at(600, t0);

        // Zero passthrough traffic (simulating --no-ca mode or browser DoH bypassing hosts)
        for step in 1..=12 {
            let now = t0 + Duration::from_secs(step * 10);
            let tick = st.tick_session_at(now);
            assert_eq!(tick, SessionTick::Active);
            assert!(!st.to_public().auto_bank_active);
        }

        // After 120s of normal ticks with no passthrough, still active with exact 480s remaining (no kick, no refund)
        assert!(st.is_session_active());
        assert_eq!(st.data.banked_seconds, 480);
        assert!(!st.locked_flag.load(Ordering::Acquire));

        let _ = fs::remove_file(tmp);
    }

    #[test]
    fn test_adaptive_rank_slower_climb_cap_and_migration() {
        let (mut st, tmp) = make_test_state("rank-cap");
        assert_eq!(st.to_public().tier_next_threshold, 5);

        // Tier I -> Tier II requires 5 Classic solves
        for expected in 1..=4 {
            let sol = st.data.access_classic.solution.clone();
            let res = st.submit_solution("access_classic", &sol, None, None);
            assert!(matches!(
                res,
                Ok(SolveOutcome::UnlockedAccess(10, RankChange::Unchanged))
            ));
            assert_eq!(st.data.skill_tier, 1);
            assert_eq!(st.data.tier_solves, expected);
        }
        // Killer adds 0 progress to Classic rank
        let ksol = st.data.access_killer.solution.clone();
        assert!(matches!(
            st.submit_solution("access_killer", &ksol, None, None),
            Ok(SolveOutcome::UnlockedAccess(30, RankChange::Unchanged))
        ));
        assert_eq!(st.data.skill_tier, 1);
        assert_eq!(st.data.tier_solves, 4);

        // 5th Classic solve promotes to Tier II
        let sol5 = st.data.access_classic.solution.clone();
        assert!(matches!(
            st.submit_solution("access_classic", &sol5, None, None),
            Ok(SolveOutcome::UnlockedAccess(10, RankChange::Promoted))
        ));
        assert_eq!(st.data.skill_tier, 2);
        assert_eq!(st.data.tier_solves, 0);
        assert_eq!(st.to_public().tier_next_threshold, 8);

        // Tier II -> Tier III requires 4 Stretch solves (8 points)
        for step in 1..=3 {
            let ssol = st.data.access_stretch.solution.clone();
            assert!(matches!(
                st.submit_solution("access_stretch", &ssol, None, None),
                Ok(SolveOutcome::UnlockedAccess(20, RankChange::Unchanged))
            ));
            assert_eq!(st.data.skill_tier, 2);
            assert_eq!(st.data.tier_solves, step * 2);
        }
        let ssol4 = st.data.access_stretch.solution.clone();
        assert!(matches!(
            st.submit_solution("access_stretch", &ssol4, None, None),
            Ok(SolveOutcome::UnlockedAccess(20, RankChange::Promoted))
        ));
        assert_eq!(st.data.skill_tier, 3);
        assert_eq!(st.data.tier_solves, 0);
        assert_eq!(st.to_public().tier_next_threshold, 0);
        assert_eq!(st.data.access_classic.difficulty_label, "Tier III · Sharp");
        assert_eq!(
            st.data.access_stretch.difficulty_label,
            "Tier IV · Diabolical"
        );

        // Further Classic or Stretch solves never raise skill_tier above 3
        let csol = st.data.access_classic.solution.clone();
        assert!(matches!(
            st.submit_solution("access_classic", &csol, None, None),
            Ok(SolveOutcome::UnlockedAccess(10, RankChange::Unchanged))
        ));
        let ssol_cap = st.data.access_stretch.solution.clone();
        assert!(matches!(
            st.submit_solution("access_stretch", &ssol_cap, None, None),
            Ok(SolveOutcome::UnlockedAccess(20, RankChange::Unchanged))
        ));
        assert_eq!(st.data.skill_tier, 3);

        // Legacy pre-v0.9.4 state (rank_version == 0) resets once to Tier I (0/5) while preserving banked_seconds, puzzles_solved, and blocked_sites
        let mut legacy = AppState::fresh_state();
        legacy.rank_version = 0;
        legacy.skill_tier = 3;
        legacy.tier_solves = 2;
        legacy.banked_seconds = 1234;
        legacy.puzzles_solved = 9;
        legacy.blocked_sites = vec!["reddit.com".to_string(), "x.com".to_string()];
        legacy.access_classic.difficulty_label = "EXTREME · TIER V".to_string();
        legacy.access_stretch.difficulty_label = "EXTREME · TIER V".to_string();
        AppState::migrate_persisted_state(&mut legacy, now_unix());
        assert_eq!(legacy.rank_version, CURRENT_RANK_VERSION);
        assert_eq!(legacy.skill_tier, 1);
        assert_eq!(legacy.tier_solves, 0);
        assert_eq!(legacy.banked_seconds, 1234);
        assert_eq!(legacy.puzzles_solved, 9);
        assert_eq!(
            legacy.blocked_sites,
            vec!["reddit.com".to_string(), "x.com".to_string()]
        );
        assert_eq!(
            legacy.access_classic.difficulty_label,
            "Tier I · Foundations"
        );
        assert_eq!(legacy.access_stretch.difficulty_label, "Tier II · Focused");

        // Re-running migrate_persisted_state on a rank_version == 2 save preserves earned rank
        legacy.skill_tier = 2;
        legacy.tier_solves = 3;
        AppState::migrate_persisted_state(&mut legacy, now_unix());
        assert_eq!(legacy.skill_tier, 2);
        assert_eq!(legacy.tier_solves, 3);

        let _ = fs::remove_file(tmp);
    }

    #[test]
    fn test_hints_lower_rank_demote_and_dedupe() {
        let (mut st, tmp) = make_test_state("hint-demote");

        // Promote to Tier III (Max)
        st.data.skill_tier = 3;
        st.data.tier_solves = 0;
        st.data.access_classic = generate_classic_for_tier(DifficultyTier::Tier3Sharp);
        st.data.access_stretch = generate_classic_for_tier(DifficultyTier::Tier4Diabolical);

        // Duplicate hint calls on identical (grid, notes) only count once
        let board = st.data.access_classic.puzzle.clone();
        let _ = st.get_hint("access_classic", &board, &[]).unwrap();
        let _ = st.get_hint("access_classic", &board, &[]).unwrap();
        assert_eq!(st.to_public().classic_hints_used, 1);

        // Calling get_hint on a completely filled valid board ("Complete") does not increment hints
        let full_sol = st.data.access_classic.solution.clone();
        let complete_hint = st.get_hint("access_classic", &full_sol, &[]).unwrap();
        assert_eq!(complete_hint.technique, "Complete");
        assert_eq!(st.to_public().classic_hints_used, 1);

        // Solving Classic at Tier III with 1 hint demotes to Tier II (6/8) and regenerates Classic/Stretch
        let res = st.submit_solution("access_classic", &full_sol, None, None);
        assert!(matches!(
            res,
            Ok(SolveOutcome::UnlockedAccess(10, RankChange::Demoted))
        ));
        assert_eq!(st.data.skill_tier, 2);
        assert_eq!(st.data.tier_solves, 6);
        assert_eq!(st.data.access_classic.difficulty_label, "Tier II · Focused");
        assert_eq!(st.data.access_stretch.difficulty_label, "Tier III · Sharp");
        assert_eq!(st.to_public().classic_hints_used, 0);

        // At Tier II (6/8), Stretch with 1 hint is neutral (0 delta -> stays 6/8)
        let s_board = st.data.access_stretch.puzzle.clone();
        let _ = st.get_hint("access_stretch", &s_board, &[]).unwrap();
        assert_eq!(st.to_public().stretch_hints_used, 1);
        let s_sol = st.data.access_stretch.solution.clone();
        assert!(matches!(
            st.submit_solution("access_stretch", &s_sol, None, None),
            Ok(SolveOutcome::UnlockedAccess(20, RankChange::Unchanged))
        ));
        assert_eq!(st.data.skill_tier, 2);
        assert_eq!(st.data.tier_solves, 6);

        // At Tier II (6/8), Stretch with 2 hints drops progress by -1 -> 5/8
        let mut s_board2 = st.data.access_stretch.puzzle.clone();
        let _ = st.get_hint("access_stretch", &s_board2, &[]).unwrap();
        if let Some(empty_idx) = s_board2.iter().position(|&v| v == 0) {
            s_board2[empty_idx] = st.data.access_stretch.solution[empty_idx];
        }
        let _ = st.get_hint("access_stretch", &s_board2, &[]).unwrap();
        assert_eq!(st.to_public().stretch_hints_used, 2);
        let s_sol2 = st.data.access_stretch.solution.clone();
        assert!(matches!(
            st.submit_solution("access_stretch", &s_sol2, None, None),
            Ok(SolveOutcome::UnlockedAccess(20, RankChange::Unchanged))
        ));
        assert_eq!(st.data.skill_tier, 2);
        assert_eq!(st.data.tier_solves, 5);

        // At Tier II (0/8), Classic with 2 hints demotes to Tier I (2/5) and regenerates Classic/Stretch
        st.data.tier_solves = 0;
        let mut c_board = st.data.access_classic.puzzle.clone();
        let _ = st.get_hint("access_classic", &c_board, &[]).unwrap();
        if let Some(empty_idx) = c_board.iter().position(|&v| v == 0) {
            c_board[empty_idx] = st.data.access_classic.solution[empty_idx];
        }
        let _ = st.get_hint("access_classic", &c_board, &[]).unwrap();
        let c_sol = st.data.access_classic.solution.clone();
        assert!(matches!(
            st.submit_solution("access_classic", &c_sol, None, None),
            Ok(SolveOutcome::UnlockedAccess(10, RankChange::Demoted))
        ));
        assert_eq!(st.data.skill_tier, 1);
        assert_eq!(st.data.tier_solves, 2);
        assert_eq!(
            st.data.access_classic.difficulty_label,
            "Tier I · Foundations"
        );
        assert_eq!(st.data.access_stretch.difficulty_label, "Tier II · Focused");

        let _ = fs::remove_file(tmp);
    }
}
