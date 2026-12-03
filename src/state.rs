use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::blocker::EnforcementReport;
use crate::sudoku::{
    compute_technique_hint, generate_classic_for_tier, generate_killer_sudoku, DifficultyTier,
    PublicChallenge, PuzzleChallenge, TechniqueHint,
};

pub const STANDARD_UNLOCK_SECS: u64 = 10 * 60; // 10 minutes (current rank)
pub const STRETCH_UNLOCK_SECS: u64 = 20 * 60;  // 20 minutes (+1 tier stretch)
pub const KILLER_UNLOCK_SECS: u64 = 30 * 60;   // 30 minutes (Killer Sudoku)

fn default_sites() -> Vec<String> {
    vec!["instagram.com".to_string(), "x.com".to_string()]
}

fn default_skill_tier() -> u8 {
    1
}

fn default_stretch() -> PuzzleChallenge {
    generate_classic_for_tier(DifficultyTier::Tier2Focused)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PuzzleDraft {
    pub values: Vec<u8>,
    pub notes: Vec<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistedState {
    pub unlocked_until: u64,
    #[serde(default = "default_sites")]
    pub blocked_sites: Vec<String>,
    #[serde(default = "default_skill_tier")]
    pub skill_tier: u8,
    #[serde(default)]
    pub tier_solves: u32,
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

pub struct AppState {
    pub data: PersistedState,
    pub state_path: PathBuf,
    pub is_service: bool,
    pub enforcement: EnforcementReport,
    pub sites_version: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PublicStateResponse {
    pub locked: bool,
    pub remaining_seconds: u64,
    pub is_service: bool,
    pub no_ca: bool,
    pub skill_tier: u8,
    pub skill_label: String,
    pub wfp_active: bool,
    pub wfp_filter_count: usize,
    pub hosts_active: bool,
    pub killed_connections: usize,
    pub last_error: Option<String>,
    pub puzzles_solved: u64,
    pub unlock_sessions: u64,
    pub blocked_sites: Vec<String>,
    pub access_classic: PublicChallenge,
    pub access_stretch: PublicChallenge,
    pub access_killer: PublicChallenge,
    pub disable_challenge: PublicChallenge,
    pub drafts: HashMap<String, PuzzleDraft>,
}

pub enum SolveOutcome {
    UnlockedAccess(u64, bool), // (minutes, ranked_up)
    RemovedSite(String),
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

        let data = if let Ok(raw) = fs::read_to_string(&state_path) {
            serde_json::from_str::<PersistedState>(&raw).unwrap_or_else(|_| Self::fresh_state())
        } else {
            Self::fresh_state()
        };

        let st = Self {
            data,
            state_path,
            is_service,
            enforcement: EnforcementReport::default(),
            sites_version: 1,
        };
        st.save();
        st
    }

    fn fresh_state() -> PersistedState {
        // Start at Tier 1 (Foundations / Rank Setter): solvable with singles, challenging enough to pause scrolling
        let tier = DifficultyTier::Tier1Foundations;
        PersistedState {
            unlocked_until: 0,
            blocked_sites: default_sites(),
            skill_tier: tier.as_u8(),
            tier_solves: 0,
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

    pub fn check_timer_and_lock_state(&mut self) -> bool {
        let now = now_unix();
        if self.data.unlocked_until > now {
            false
        } else {
            if self.data.unlocked_until != 0 {
                self.data.unlocked_until = 0;
                self.save();
            }
            true
        }
    }

    pub fn remaining_seconds(&self) -> u64 {
        let now = now_unix();
        self.data.unlocked_until.saturating_sub(now)
    }

    pub fn update_enforcement(&mut self, report: EnforcementReport) {
        self.enforcement = report;
    }

    pub fn relock_now(&mut self) {
        self.data.unlocked_until = 0;
        self.save();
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

    pub fn get_hint(&self, target: &str, grid: &[u8]) -> Result<TechniqueHint, String> {
        let ch = match target {
            "access_classic" => &self.data.access_classic,
            "access_stretch" => &self.data.access_stretch,
            "access_killer" => &self.data.access_killer,
            "disable" | "remove_site" => &self.data.disable_challenge,
            _ => return Err("Unknown puzzle target.".to_string()),
        };
        Ok(compute_technique_hint(ch, grid))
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

    fn maybe_rank_up(&mut self, solved_stretch: bool) -> bool {
        if self.data.skill_tier >= 4 {
            return false;
        }
        self.data.tier_solves += 1;
        // Promote immediately on a Stretch solve, or after 2 solves at Tier I (Rank Setter), or 3 solves at Tier II/III
        let threshold = if self.data.skill_tier == 1 { 2 } else { 3 };
        if solved_stretch || self.data.tier_solves >= threshold {
            self.data.skill_tier = (self.data.skill_tier + 1).min(4);
            self.data.tier_solves = 0;
            true
        } else {
            false
        }
    }

    pub fn submit_solution(
        &mut self,
        target: &str,
        grid: &[u8],
        remove_domain: Option<&str>,
    ) -> Result<SolveOutcome, String> {
        match target {
            "access_classic" => {
                if self.data.access_classic.verify_solution(grid) {
                    self.data.unlocked_until = now_unix() + STANDARD_UNLOCK_SECS;
                    self.data.puzzles_solved += 1;
                    self.data.unlock_sessions += 1;
                    let ranked_up = self.maybe_rank_up(false);
                    let tier = self.current_tier();
                    self.data.access_classic = generate_classic_for_tier(tier);
                    if ranked_up {
                        self.data.access_stretch = generate_classic_for_tier(tier.next());
                        self.data.disable_challenge = generate_classic_for_tier(tier.next());
                    }
                    self.save();
                    Ok(SolveOutcome::UnlockedAccess(10, ranked_up))
                } else {
                    Err("Solution is invalid. Check every row, column, and 3×3 box.".to_string())
                }
            }
            "access_stretch" => {
                if self.data.access_stretch.verify_solution(grid) {
                    self.data.unlocked_until = now_unix() + STRETCH_UNLOCK_SECS;
                    self.data.puzzles_solved += 1;
                    self.data.unlock_sessions += 1;
                    let ranked_up = self.maybe_rank_up(true);
                    let tier = self.current_tier();
                    self.data.access_stretch = generate_classic_for_tier(tier.next());
                    if ranked_up {
                        self.data.access_classic = generate_classic_for_tier(tier);
                        self.data.disable_challenge = generate_classic_for_tier(tier.next());
                    }
                    self.save();
                    Ok(SolveOutcome::UnlockedAccess(20, ranked_up))
                } else {
                    Err("Solution is invalid. Check every row, column, and 3×3 box.".to_string())
                }
            }
            "access_killer" => {
                if self.data.access_killer.verify_solution(grid) {
                    self.data.unlocked_until = now_unix() + KILLER_UNLOCK_SECS;
                    self.data.puzzles_solved += 1;
                    self.data.unlock_sessions += 1;
                    let ranked_up = self.maybe_rank_up(true);
                    self.data.access_killer = generate_killer_sudoku();
                    self.save();
                    Ok(SolveOutcome::UnlockedAccess(30, ranked_up))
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
            "disable" => {
                if self.data.disable_challenge.verify_solution(grid) {
                    self.data.puzzles_solved += 1;
                    self.data.unlocked_until = 0;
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
        let rem = self.remaining_seconds();
        let tier = self.current_tier();
        PublicStateResponse {
            locked: rem == 0,
            remaining_seconds: rem,
            is_service: self.is_service,
            no_ca: crate::tls::is_no_ca_mode(self.is_service),
            skill_tier: tier.as_u8(),
            skill_label: tier.name().to_string(),
            wfp_active: self.enforcement.wfp_active,
            wfp_filter_count: self.enforcement.wfp_filter_count,
            hosts_active: self.enforcement.hosts_active,
            killed_connections: self.enforcement.killed_connections,
            last_error: self.enforcement.last_error.clone(),
            puzzles_solved: self.data.puzzles_solved,
            unlock_sessions: self.data.unlock_sessions,
            blocked_sites: self.data.blocked_sites.clone(),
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

    #[test]
    fn end_to_end_ranked_unlock_hint_remove_and_disable_flows() {
        let tmp = std::env::temp_dir().join(format!("monolith-test-{}.json", now_unix()));
        let mut st = AppState {
            data: AppState::fresh_state(),
            state_path: tmp.clone(),
            is_service: false,
            enforcement: EnforcementReport::default(),
            sites_version: 1,
        };

        assert_eq!(st.data.skill_tier, 1);
        assert!(st.check_timer_and_lock_state());

        // Hint engine works on empty/partial board
        let hint = st.get_hint("access_classic", &st.data.access_classic.puzzle).unwrap();
        assert!(!hint.technique.is_empty());
        assert!(!hint.message.is_empty());

        // 1. Solve Standard (Tier I) -> unlocks for 10 minutes
        let classic_sol = st.data.access_classic.solution.clone();
        let res = st.submit_solution("access_classic", &classic_sol, None);
        assert!(matches!(res, Ok(SolveOutcome::UnlockedAccess(10, false))));
        assert!(st.remaining_seconds() >= STANDARD_UNLOCK_SECS - 2);
        assert!(st.remaining_seconds() <= STANDARD_UNLOCK_SECS);

        // 2. Relock + Solve Stretch (Tier II) -> unlocks for 20 minutes AND promotes to Tier 2!
        st.relock_now();
        let stretch_sol = st.data.access_stretch.solution.clone();
        let res = st.submit_solution("access_stretch", &stretch_sol, None);
        assert!(matches!(res, Ok(SolveOutcome::UnlockedAccess(20, true))));
        assert_eq!(st.data.skill_tier, 2);
        assert!(st.remaining_seconds() >= STRETCH_UNLOCK_SECS - 2);

        // 3. Relock + Solve Killer -> unlocks for 30 minutes
        st.relock_now();
        let killer_sol = st.data.access_killer.solution.clone();
        let res = st.submit_solution("access_killer", &killer_sol, None);
        assert!(matches!(res, Ok(SolveOutcome::UnlockedAccess(30, true))));
        assert!(st.remaining_seconds() >= KILLER_UNLOCK_SECS - 2);

        // 4. Add & Remove site
        assert_eq!(st.add_site("reddit.com"), Ok("reddit.com".to_string()));
        let disable_sol = st.data.disable_challenge.solution.clone();
        let res = st.submit_solution("remove_site", &disable_sol, Some("reddit.com"));
        assert!(matches!(res, Ok(SolveOutcome::RemovedSite(ref d)) if d == "reddit.com"));

        // 5. Disable
        let final_sol = st.data.disable_challenge.solution.clone();
        let res = st.submit_solution("disable", &final_sol, None);
        assert!(matches!(res, Ok(SolveOutcome::DisabledUtility)));

        let _ = fs::remove_file(tmp);
    }
}
