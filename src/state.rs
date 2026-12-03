use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::blocker::EnforcementReport;
use crate::sudoku::{
    generate_diabolical_classic, generate_killer_sudoku, PublicChallenge, PuzzleChallenge,
};

pub const CLASSIC_UNLOCK_SECS: u64 = 15 * 60; // 15 minutes
pub const KILLER_UNLOCK_SECS: u64 = 30 * 60;  // 30 minutes

fn default_sites() -> Vec<String> {
    vec!["instagram.com".to_string(), "x.com".to_string()]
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
    pub access_classic: PuzzleChallenge,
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
    pub unlock_duration_seconds: u64,
    pub is_service: bool,
    pub no_ca: bool,
    pub wfp_active: bool,
    pub wfp_filter_count: usize,
    pub hosts_active: bool,
    pub killed_connections: usize,
    pub last_error: Option<String>,
    pub puzzles_solved: u64,
    pub unlock_sessions: u64,
    pub blocked_sites: Vec<String>,
    pub access_classic: PublicChallenge,
    pub access_killer: PublicChallenge,
    pub disable_challenge: PublicChallenge,
    pub drafts: HashMap<String, PuzzleDraft>,
}

pub enum SolveOutcome {
    UnlockedAccess(u64), // unlocked duration in minutes
    RemovedSite(String),
    DisabledUtility,
}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Normalize user input like "https://www.reddit.com/r/all" -> "reddit.com"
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

    // Normalize twitter.com -> x.com so both are handled as one entry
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
        PersistedState {
            unlocked_until: 0,
            blocked_sites: default_sites(),
            access_classic: generate_diabolical_classic(false),
            access_killer: generate_killer_sudoku(),
            disable_challenge: generate_diabolical_classic(true),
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
            || id == self.data.access_killer.id
            || id == self.data.disable_challenge.id;
        if !valid_id {
            return Ok(()); // ignore stale puzzle id quietly
        }
        self.data.drafts.insert(
            id.to_string(),
            PuzzleDraft { values, notes },
        );
        // Prune any drafts not belonging to the 3 active challenges
        let active_ids = [
            self.data.access_classic.id.clone(),
            self.data.access_killer.id.clone(),
            self.data.disable_challenge.id.clone(),
        ];
        self.data.drafts.retain(|k, _| active_ids.contains(k));
        self.save();
        Ok(())
    }

    /// Zero-friction ratchet: adding a site takes effect immediately.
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

    /// Validate a submitted 81-cell solution against the server-side secret puzzle.
    pub fn submit_solution(
        &mut self,
        target: &str,
        grid: &[u8],
        remove_domain: Option<&str>,
    ) -> Result<SolveOutcome, String> {
        match target {
            "access_classic" => {
                if self.data.access_classic.verify_solution(grid) {
                    self.data.unlocked_until = now_unix() + CLASSIC_UNLOCK_SECS;
                    self.data.puzzles_solved += 1;
                    self.data.unlock_sessions += 1;
                    self.data.access_classic = generate_diabolical_classic(false);
                    self.save();
                    Ok(SolveOutcome::UnlockedAccess(15))
                } else {
                    Err("Solution is invalid. Check every row, column, and 3×3 box.".to_string())
                }
            }
            "access_killer" => {
                if self.data.access_killer.verify_solution(grid) {
                    self.data.unlocked_until = now_unix() + KILLER_UNLOCK_SECS;
                    self.data.puzzles_solved += 1;
                    self.data.unlock_sessions += 1;
                    self.data.access_killer = generate_killer_sudoku();
                    self.save();
                    Ok(SolveOutcome::UnlockedAccess(30))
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
                    self.data.disable_challenge = generate_diabolical_classic(true);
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
        PublicStateResponse {
            locked: rem == 0,
            remaining_seconds: rem,
            unlock_duration_seconds: CLASSIC_UNLOCK_SECS,
            is_service: self.is_service,
            no_ca: crate::tls::is_no_ca_mode(self.is_service),
            wfp_active: self.enforcement.wfp_active,
            wfp_filter_count: self.enforcement.wfp_filter_count,
            hosts_active: self.enforcement.hosts_active,
            killed_connections: self.enforcement.killed_connections,
            last_error: self.enforcement.last_error.clone(),
            puzzles_solved: self.data.puzzles_solved,
            unlock_sessions: self.data.unlock_sessions,
            blocked_sites: self.data.blocked_sites.clone(),
            access_classic: self.data.access_classic.to_public(),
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
    fn end_to_end_unlock_add_remove_and_disable_flows() {
        let tmp = std::env::temp_dir().join(format!("monolith-test-{}.json", now_unix()));
        let mut st = AppState {
            data: AppState::fresh_state(),
            state_path: tmp.clone(),
            is_service: false,
            enforcement: EnforcementReport::default(),
            sites_version: 1,
        };

        // Starts locked
        assert!(st.check_timer_and_lock_state());

        // 1. Solve Classic -> unlocks for 15 minutes and rotates puzzle
        let old_classic_id = st.data.access_classic.id.clone();
        let classic_sol = st.data.access_classic.solution.clone();
        let res = st.submit_solution("access_classic", &classic_sol, None);
        assert!(matches!(res, Ok(SolveOutcome::UnlockedAccess(15))));
        assert!(!st.check_timer_and_lock_state());
        assert!(st.remaining_seconds() >= CLASSIC_UNLOCK_SECS - 2);
        assert!(st.remaining_seconds() <= CLASSIC_UNLOCK_SECS);
        assert_ne!(st.data.access_classic.id, old_classic_id);

        // 2. Relock + Solve Killer -> unlocks for 30 minutes and rotates puzzle
        st.relock_now();
        assert!(st.check_timer_and_lock_state());
        let old_killer_id = st.data.access_killer.id.clone();
        let killer_sol = st.data.access_killer.solution.clone();
        let res = st.submit_solution("access_killer", &killer_sol, None);
        assert!(matches!(res, Ok(SolveOutcome::UnlockedAccess(30))));
        assert!(!st.check_timer_and_lock_state());
        assert!(st.remaining_seconds() >= KILLER_UNLOCK_SECS - 2);
        assert_ne!(st.data.access_killer.id, old_killer_id);

        // 3. Add site (instant) + Remove site (requires Disable Sudoku)
        assert_eq!(st.add_site("https://www.reddit.com/r/rust"), Ok("reddit.com".to_string()));
        assert!(st.data.blocked_sites.contains(&"reddit.com".to_string()));

        let disable_sol = st.data.disable_challenge.solution.clone();
        let res = st.submit_solution("remove_site", &disable_sol, Some("reddit.com"));
        assert!(matches!(res, Ok(SolveOutcome::RemovedSite(ref d)) if d == "reddit.com"));
        assert!(!st.data.blocked_sites.contains(&"reddit.com".to_string()));

        // 4. Solve Final Gate Disable -> triggers clean uninstall
        let final_sol = st.data.disable_challenge.solution.clone();
        let res = st.submit_solution("disable", &final_sol, None);
        assert!(matches!(res, Ok(SolveOutcome::DisabledUtility)));

        let _ = fs::remove_file(tmp);
    }
}
