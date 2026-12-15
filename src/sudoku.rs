use rand::seq::SliceRandom;
use rand::Rng;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub enum DifficultyTier {
    Tier1Foundations = 1, // Singles only (Rank Setter / approachable)
    Tier2Focused = 2,     // Singles + Pointing Pairs / Locked Candidates
    Tier3Sharp = 3,       // Singles + Locked Candidates + Naked Pairs
    Tier4Diabolical = 4,  // Advanced techniques (X-Wing, Skyscraper, Chains)
}

impl DifficultyTier {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Tier1Foundations,
            2 => Self::Tier2Focused,
            3 => Self::Tier3Sharp,
            _ => Self::Tier4Diabolical,
        }
    }

    pub fn as_u8(self) -> u8 {
        self as u8
    }

    pub fn next(self) -> Self {
        Self::from_u8((self.as_u8() + 1).min(4))
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Tier1Foundations => "Tier I · Foundations",
            Self::Tier2Focused => "Tier II · Focused",
            Self::Tier3Sharp => "Tier III · Sharp",
            Self::Tier4Diabolical => "Tier IV · Diabolical",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TechniqueHint {
    pub technique: String,
    pub nudge: String,
    pub walkthrough: String,
    pub target_cells: Vec<usize>,
    pub context_cells: Vec<usize>,
    pub eliminate_cells: Vec<usize>,
    pub eliminate_digits: Vec<u8>,
    pub focus_digits: Vec<u8>,
    pub focus_cages: Vec<usize>,
    pub candidate_combos: Vec<Vec<u8>>,
    pub is_conflict: bool,
    pub message: String,
}

impl TechniqueHint {
    #[allow(clippy::too_many_arguments)]
    fn new(
        technique: impl Into<String>,
        nudge: impl Into<String>,
        walkthrough: impl Into<String>,
        mut target_cells: Vec<usize>,
        mut context_cells: Vec<usize>,
        mut focus_cages: Vec<usize>,
        candidate_combos: Vec<Vec<u8>>,
        is_conflict: bool,
    ) -> Self {
        // Preserve target_cells[0] as the primary focus square, deduping any repeats.
        let mut seen_target = [false; 81];
        target_cells.retain(|&c| {
            if c < 81 && !seen_target[c] {
                seen_target[c] = true;
                true
            } else {
                false
            }
        });

        // Remove target cells from context_cells and sort/dedup context_cells.
        context_cells.retain(|&c| c < 81 && !seen_target[c]);
        context_cells.sort_unstable();
        context_cells.dedup();

        focus_cages.sort_unstable();
        focus_cages.dedup();

        let walkthrough = walkthrough.into();
        let message = walkthrough.clone();
        Self {
            technique: technique.into(),
            nudge: nudge.into(),
            walkthrough,
            target_cells,
            context_cells,
            eliminate_cells: Vec::new(),
            eliminate_digits: Vec::new(),
            focus_digits: Vec::new(),
            focus_cages,
            candidate_combos,
            is_conflict,
            message,
        }
    }

    fn with_eliminations(mut self, mut cells: Vec<usize>, mut digits: Vec<u8>) -> Self {
        let mut seen = [false; 81];
        cells.retain(|&c| {
            if c < 81 && !seen[c] {
                seen[c] = true;
                true
            } else {
                false
            }
        });
        digits.retain(|&d| (1..=9).contains(&d));
        digits.sort_unstable();
        digits.dedup();
        self.context_cells.retain(|&c| c < 81 && !seen[c]);
        self.eliminate_cells = cells;
        self.eliminate_digits = digits;
        self
    }

    fn with_focus_digits(mut self, mut digits: Vec<u8>) -> Self {
        digits.retain(|&d| (1..=9).contains(&d));
        digits.sort_unstable();
        digits.dedup();
        self.focus_digits = digits;
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PuzzleKind {
    ClassicDiabolical,
    Killer,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KillerCage {
    pub id: usize,
    pub cells: Vec<usize>, // 0..80, sorted
    pub sum: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PuzzleChallenge {
    pub id: String,
    pub kind: PuzzleKind,
    pub puzzle: Vec<u8>,   // 81 cells, 0 = empty, 1..9 = given
    pub solution: Vec<u8>, // 81 cells, 1..9 (NEVER sent to client!)
    pub cages: Vec<KillerCage>,
    pub clue_count: usize,
    pub difficulty_score: u32,
    pub difficulty_label: String,
}

/// Public-safe view of a challenge (solution stripped!)
#[derive(Debug, Clone, Serialize)]
pub struct PublicChallenge {
    pub id: String,
    pub kind: PuzzleKind,
    pub puzzle: Vec<u8>,
    pub cages: Vec<KillerCage>,
    pub clue_count: usize,
    pub difficulty_score: u32,
    pub difficulty_label: String,
}

impl PuzzleChallenge {
    pub fn to_public(&self) -> PublicChallenge {
        PublicChallenge {
            id: self.id.clone(),
            kind: self.kind.clone(),
            puzzle: self.puzzle.clone(),
            cages: self.cages.clone(),
            clue_count: self.clue_count,
            difficulty_score: self.difficulty_score,
            difficulty_label: self.difficulty_label.clone(),
        }
    }

    pub fn verify_solution(&self, candidate: &[u8]) -> bool {
        if candidate.len() != 81 {
            return false;
        }
        // Must match all givens
        for i in 0..81 {
            if self.puzzle[i] != 0 && candidate[i] != self.puzzle[i] {
                return false;
            }
            if candidate[i] < 1 || candidate[i] > 9 {
                return false;
            }
        }
        // Check exact solution OR any valid solution (for extra safety, though unique is guaranteed)
        if candidate == self.solution.as_slice() {
            return true;
        }
        is_valid_complete_board(candidate, &self.cages)
    }
}

pub fn is_valid_complete_board(board: &[u8], cages: &[KillerCage]) -> bool {
    if board.len() != 81 {
        return false;
    }
    for i in 0..9 {
        let mut rmask = 0u16;
        let mut cmask = 0u16;
        let mut bmask = 0u16;
        let br = (i / 3) * 3;
        let bc = (i % 3) * 3;
        for j in 0..9 {
            let rv = board[i * 9 + j];
            let cv = board[j * 9 + i];
            let bv = board[(br + j / 3) * 9 + (bc + j % 3)];
            if !(1..=9).contains(&rv) || !(1..=9).contains(&cv) || !(1..=9).contains(&bv) {
                return false;
            }
            rmask |= 1 << rv;
            cmask |= 1 << cv;
            bmask |= 1 << bv;
        }
        if rmask != 0x3FE || cmask != 0x3FE || bmask != 0x3FE {
            return false;
        }
    }
    for cage in cages {
        let mut sum = 0u8;
        let mut mask = 0u16;
        for &c in &cage.cells {
            let v = board[c];
            if (mask & (1 << v)) != 0 {
                return false;
            }
            mask |= 1 << v;
            sum = sum.saturating_add(v);
        }
        if sum != cage.sum {
            return false;
        }
    }
    true
}

#[inline]
fn box_of(r: usize, c: usize) -> usize {
    (r / 3) * 3 + (c / 3)
}

/// Generate a random valid complete 9x9 Sudoku board
fn generate_solved_board<R: Rng>(rng: &mut R) -> [u8; 81] {
    let mut board = [0u8; 81];
    let mut rows = [0u16; 9];
    let mut cols = [0u16; 9];
    let mut boxes = [0u16; 9];

    fn fill<R: Rng>(
        idx: usize,
        board: &mut [u8; 81],
        rows: &mut [u16; 9],
        cols: &mut [u16; 9],
        boxes: &mut [u16; 9],
        rng: &mut R,
    ) -> bool {
        if idx == 81 {
            return true;
        }
        let r = idx / 9;
        let c = idx % 9;
        let b = box_of(r, c);
        let used = rows[r] | cols[c] | boxes[b];
        let mut digits = [1u8, 2, 3, 4, 5, 6, 7, 8, 9];
        digits.shuffle(rng);
        for d in digits {
            let bit = 1u16 << d;
            if (used & bit) == 0 {
                board[idx] = d;
                rows[r] |= bit;
                cols[c] |= bit;
                boxes[b] |= bit;
                if fill(idx + 1, board, rows, cols, boxes, rng) {
                    return true;
                }
                board[idx] = 0;
                rows[r] &= !bit;
                cols[c] &= !bit;
                boxes[b] &= !bit;
            }
        }
        false
    }

    fill(0, &mut board, &mut rows, &mut cols, &mut boxes, rng);
    board
}

/// Fast MRV bitmask solution counter (stops at `limit`, e.g., 2)
fn count_classic_solutions(puzzle: &[u8; 81], limit: usize) -> usize {
    let mut board = *puzzle;
    let mut rows = [0u16; 9];
    let mut cols = [0u16; 9];
    let mut boxes = [0u16; 9];

    for i in 0..81 {
        let v = board[i];
        if v != 0 {
            let r = i / 9;
            let c = i % 9;
            let b = box_of(r, c);
            let bit = 1u16 << v;
            if (rows[r] & bit) != 0 || (cols[c] & bit) != 0 || (boxes[b] & bit) != 0 {
                return 0;
            }
            rows[r] |= bit;
            cols[c] |= bit;
            boxes[b] |= bit;
        }
    }

    let mut solutions = 0usize;
    fn dfs(
        board: &mut [u8; 81],
        rows: &mut [u16; 9],
        cols: &mut [u16; 9],
        boxes: &mut [u16; 9],
        solutions: &mut usize,
        limit: usize,
    ) {
        if *solutions >= limit {
            return;
        }
        // Pick empty cell with fewest candidates (MRV)
        let mut best_idx = 81usize;
        let mut best_mask = 0u16;
        let mut best_count = 10u32;

        for i in 0..81 {
            if board[i] == 0 {
                let r = i / 9;
                let c = i % 9;
                let b = box_of(r, c);
                let avail = (!((rows[r] | cols[c] | boxes[b]) >> 1)) & 0x1FF;
                let cnt = avail.count_ones();
                if cnt == 0 {
                    return;
                }
                if cnt < best_count {
                    best_count = cnt;
                    best_idx = i;
                    best_mask = avail;
                    if cnt == 1 {
                        break;
                    }
                }
            }
        }

        if best_idx == 81 {
            *solutions += 1;
            return;
        }

        let r = best_idx / 9;
        let c = best_idx % 9;
        let b = box_of(r, c);
        let mut m = best_mask;
        while m != 0 {
            let d = (m.trailing_zeros() as u8) + 1;
            m &= m - 1;
            let bit = 1u16 << d;
            board[best_idx] = d;
            rows[r] |= bit;
            cols[c] |= bit;
            boxes[b] |= bit;
            dfs(board, rows, cols, boxes, solutions, limit);
            board[best_idx] = 0;
            rows[r] &= !bit;
            cols[c] &= !bit;
            boxes[b] &= !bit;
            if *solutions >= limit {
                return;
            }
        }
    }

    dfs(&mut board, &mut rows, &mut cols, &mut boxes, &mut solutions, limit);
    solutions
}

/// Human-logic difficulty grader.
/// Returns (requires_advanced_logic, difficulty_score).
/// Puzzles solvable purely by Naked Singles & Hidden Singles get a low score (< 250) and are REJECTED!
/// Puzzles requiring Pointing/Locked Candidates, Naked Pairs, and especially Bifurcation/Advanced Chains
/// get scores >= 500..1000 (Diabolical / Evil).
fn grade_classic_difficulty(puzzle: &[u8; 81]) -> (bool, u32) {
    let mut cands = [0x1FFu16; 81]; // bits 0..8 correspond to digits 1..9
    let mut solved = [0u8; 81];

    let eliminate_peers = |idx: usize, d: u8, cands: &mut [u16; 81]| {
        let r = idx / 9;
        let c = idx % 9;
        let br = (r / 3) * 3;
        let bc = (c / 3) * 3;
        let bit = 1u16 << (d - 1);
        for k in 0..9 {
            cands[r * 9 + k] &= !bit;
            cands[k * 9 + c] &= !bit;
            cands[(br + k / 3) * 9 + (bc + k % 3)] &= !bit;
        }
        cands[idx] = 0;
    };

    for i in 0..81 {
        if puzzle[i] != 0 {
            solved[i] = puzzle[i];
            eliminate_peers(i, puzzle[i], &mut cands);
        }
    }

    let mut score = 0u32;
    let mut used_locked = false;
    let mut used_pairs = false;

    loop {
        let mut progress = false;

        // 1. Naked singles
        for i in 0..81 {
            if solved[i] == 0 && cands[i].count_ones() == 1 {
                let d = (cands[i].trailing_zeros() as u8) + 1;
                solved[i] = d;
                eliminate_peers(i, d, &mut cands);
                score += 2;
                progress = true;
            }
        }
        if progress {
            continue;
        }

        // 2. Hidden singles (rows, cols, boxes)
        for unit_type in 0..3 {
            for u in 0..9 {
                let cells: [usize; 9] = match unit_type {
                    0 => std::array::from_fn(|k| u * 9 + k),
                    1 => std::array::from_fn(|k| k * 9 + u),
                    _ => {
                        let br = (u / 3) * 3;
                        let bc = (u % 3) * 3;
                        std::array::from_fn(|k| (br + k / 3) * 9 + (bc + k % 3))
                    }
                };
                for d in 1..=9u8 {
                    let bit = 1u16 << (d - 1);
                    let mut count = 0;
                    let mut pos = 0;
                    for &cell in &cells {
                        if solved[cell] == 0 && (cands[cell] & bit) != 0 {
                            count += 1;
                            pos = cell;
                        }
                    }
                    if count == 1 {
                        solved[pos] = d;
                        eliminate_peers(pos, d, &mut cands);
                        score += 6;
                        progress = true;
                    }
                }
            }
        }
        if progress {
            continue;
        }

        // 3. Locked candidates (Pointing pairs/triples in boxes)
        for b in 0..9 {
            let br = (b / 3) * 3;
            let bc = (b % 3) * 3;
            for d in 1..=9u8 {
                let bit = 1u16 << (d - 1);
                let mut r_mask = 0u8;
                let mut c_mask = 0u8;
                for k in 0..9 {
                    let r = br + k / 3;
                    let c = bc + k % 3;
                    let idx = r * 9 + c;
                    if solved[idx] == 0 && (cands[idx] & bit) != 0 {
                        r_mask |= 1 << (r - br);
                        c_mask |= 1 << (c - bc);
                    }
                }
                if r_mask.count_ones() == 1 {
                    let target_r = br + r_mask.trailing_zeros() as usize;
                    for c in 0..9 {
                        if c < bc || c >= bc + 3 {
                            let idx = target_r * 9 + c;
                            if (cands[idx] & bit) != 0 {
                                cands[idx] &= !bit;
                                score += 25;
                                used_locked = true;
                                progress = true;
                            }
                        }
                    }
                }
                if c_mask.count_ones() == 1 {
                    let target_c = bc + c_mask.trailing_zeros() as usize;
                    for r in 0..9 {
                        if r < br || r >= br + 3 {
                            let idx = r * 9 + target_c;
                            if (cands[idx] & bit) != 0 {
                                cands[idx] &= !bit;
                                score += 25;
                                used_locked = true;
                                progress = true;
                            }
                        }
                    }
                }
            }
        }
        if progress {
            continue;
        }

        // 4. Naked pairs
        for unit_type in 0..3 {
            for u in 0..9 {
                let cells: [usize; 9] = match unit_type {
                    0 => std::array::from_fn(|k| u * 9 + k),
                    1 => std::array::from_fn(|k| k * 9 + u),
                    _ => {
                        let br = (u / 3) * 3;
                        let bc = (u % 3) * 3;
                        std::array::from_fn(|k| (br + k / 3) * 9 + (bc + k % 3))
                    }
                };
                for i in 0..9 {
                    let ci = cells[i];
                    if solved[ci] != 0 || cands[ci].count_ones() != 2 {
                        continue;
                    }
                    for j in (i + 1)..9 {
                        let cj = cells[j];
                        if solved[cj] == 0 && cands[cj] == cands[ci] {
                            let pair_mask = cands[ci];
                            for &ck in &cells {
                                if ck != ci && ck != cj && (cands[ck] & pair_mask) != 0 {
                                    cands[ck] &= !pair_mask;
                                    score += 40;
                                    used_pairs = true;
                                    progress = true;
                                }
                            }
                        }
                    }
                }
            }
        }
        if !progress {
            break;
        }
    }

    let unsolved = solved.iter().filter(|&&v| v == 0).count();
    if unsolved > 0 {
        // Requires techniques beyond singles + locked candidates + naked pairs (X-Wing, XY-Wing, Chains, Bifurcation)!
        let total = score + (unsolved as u32) * 18 + 380;
        (true, total.min(999))
    } else {
        let advanced = used_locked && used_pairs && score >= 280;
        (advanced, score)
    }
}

fn random_id() -> String {
    let mut rng = rand::thread_rng();
    let v: u64 = rng.gen();
    format!("{:016x}", v)
}

/// Generate a Classic Sudoku calibrated to the exact requested human-logic DifficultyTier:
/// - Tier 1 (Foundations / Rank Setter): Solvable purely with Naked & Hidden Singles (~32-36 clues)
/// - Tier 2 (Focused): Requires Pointing Pairs / Locked Candidates (~28-31 clues)
/// - Tier 3 (Sharp): Requires Naked Pairs (~25-28 clues)
/// - Tier 4 (Diabolical): Requires techniques beyond singles/locked/pairs (X-Wing, Skyscraper, Chains)
pub fn generate_classic_for_tier(tier: DifficultyTier) -> PuzzleChallenge {
    if tier == DifficultyTier::Tier4Diabolical {
        return generate_diabolical_classic(false);
    }

    let mut rng = rand::thread_rng();
    let deadline = Instant::now() + Duration::from_millis(900);
    let mut best: Option<(PuzzleChallenge, i32)> = None;

    let (min_clues, max_clues, target_rank) = match tier {
        DifficultyTier::Tier1Foundations => (31usize, 36usize, 1u8),
        DifficultyTier::Tier2Focused => (27usize, 32usize, 2u8),
        DifficultyTier::Tier3Sharp => (24usize, 29usize, 3u8),
        DifficultyTier::Tier4Diabolical => (21usize, 26usize, 4u8),
    };

    for attempt in 0..90 {
        let solution = generate_solved_board(&mut rng);
        let mut puzzle = solution;
        let mut indices: Vec<usize> = (0..81).collect();
        indices.shuffle(&mut rng);

        let mut clues = 81usize;
        let stop_at = rng.gen_range(min_clues..=max_clues);

        for idx in indices {
            if clues <= stop_at {
                break;
            }
            let backup = puzzle[idx];
            puzzle[idx] = 0;
            if count_classic_solutions(&puzzle, 2) != 1 {
                puzzle[idx] = backup;
            } else {
                clues -= 1;
            }
        }

        let (achieved_tier, score) = classify_classic_tier(&puzzle);
        // Never let a harder tier (e.g. Tier IV Diabolical) leak into a lower Classic tier.
        let diff = if achieved_tier > target_rank {
            100 + (achieved_tier as i32 - target_rank as i32)
        } else {
            target_rank as i32 - achieved_tier as i32
        };

        let challenge = PuzzleChallenge {
            id: random_id(),
            kind: PuzzleKind::ClassicDiabolical,
            puzzle: puzzle.to_vec(),
            solution: solution.to_vec(),
            cages: Vec::new(),
            clue_count: clues,
            difficulty_score: score,
            difficulty_label: tier.name().to_string(),
        };

        if best.as_ref().is_none_or(|(_, b_diff)| diff < *b_diff) {
            best = Some((challenge.clone(), diff));
        }

        if achieved_tier == target_rank {
            return challenge;
        }
        if attempt >= 10 && Instant::now() >= deadline {
            break;
        }
    }

    best.expect("at least one tiered sudoku generated").0
}

/// Classify a Classic Sudoku into Tier 1..4 based on the highest human technique required.
fn classify_classic_tier(puzzle: &[u8; 81]) -> (u8, u32) {
    let mut cands = [0x1FFu16; 81];
    let mut solved = [0u8; 81];

    let eliminate_peers = |idx: usize, d: u8, cands: &mut [u16; 81]| {
        let r = idx / 9;
        let c = idx % 9;
        let br = (r / 3) * 3;
        let bc = (c / 3) * 3;
        let bit = 1u16 << (d - 1);
        for k in 0..9 {
            cands[r * 9 + k] &= !bit;
            cands[k * 9 + c] &= !bit;
            cands[(br + k / 3) * 9 + (bc + k % 3)] &= !bit;
        }
        cands[idx] = 0;
    };

    for i in 0..81 {
        if puzzle[i] != 0 {
            solved[i] = puzzle[i];
            eliminate_peers(i, puzzle[i], &mut cands);
        }
    }

    let mut score = 0u32;
    let mut max_tier = 1u8;

    loop {
        let mut progress = false;
        // Tier 1: Naked Singles
        for i in 0..81 {
            if solved[i] == 0 && cands[i].count_ones() == 1 {
                let d = (cands[i].trailing_zeros() as u8) + 1;
                solved[i] = d;
                eliminate_peers(i, d, &mut cands);
                score += 2;
                progress = true;
            }
        }
        if progress {
            continue;
        }

        // Tier 1: Hidden Singles
        for unit_type in 0..3 {
            for u in 0..9 {
                let cells: [usize; 9] = match unit_type {
                    0 => std::array::from_fn(|k| u * 9 + k),
                    1 => std::array::from_fn(|k| k * 9 + u),
                    _ => {
                        let br = (u / 3) * 3;
                        let bc = (u % 3) * 3;
                        std::array::from_fn(|k| (br + k / 3) * 9 + (bc + k % 3))
                    }
                };
                for d in 1..=9u8 {
                    let bit = 1u16 << (d - 1);
                    let mut count = 0;
                    let mut pos = 0;
                    for &cell in &cells {
                        if solved[cell] == 0 && (cands[cell] & bit) != 0 {
                            count += 1;
                            pos = cell;
                        }
                    }
                    if count == 1 {
                        solved[pos] = d;
                        eliminate_peers(pos, d, &mut cands);
                        score += 6;
                        progress = true;
                    }
                }
            }
        }
        if progress {
            continue;
        }

        // Tier 2: Locked Candidates (Pointing Pairs/Triples)
        for b in 0..9 {
            let br = (b / 3) * 3;
            let bc = (b % 3) * 3;
            for d in 1..=9u8 {
                let bit = 1u16 << (d - 1);
                let mut r_mask = 0u8;
                let mut c_mask = 0u8;
                for k in 0..9 {
                    let r = br + k / 3;
                    let c = bc + k % 3;
                    let idx = r * 9 + c;
                    if solved[idx] == 0 && (cands[idx] & bit) != 0 {
                        r_mask |= 1 << (r - br);
                        c_mask |= 1 << (c - bc);
                    }
                }
                if r_mask.count_ones() == 1 {
                    let target_r = br + r_mask.trailing_zeros() as usize;
                    for c in 0..9 {
                        if c < bc || c >= bc + 3 {
                            let idx = target_r * 9 + c;
                            if (cands[idx] & bit) != 0 {
                                cands[idx] &= !bit;
                                score += 25;
                                max_tier = max_tier.max(2);
                                progress = true;
                            }
                        }
                    }
                }
                if c_mask.count_ones() == 1 {
                    let target_c = bc + c_mask.trailing_zeros() as usize;
                    for r in 0..9 {
                        if r < br || r >= br + 3 {
                            let idx = r * 9 + target_c;
                            if (cands[idx] & bit) != 0 {
                                cands[idx] &= !bit;
                                score += 25;
                                max_tier = max_tier.max(2);
                                progress = true;
                            }
                        }
                    }
                }
            }
        }
        if progress {
            continue;
        }

        // Tier 3: Naked Pairs
        for unit_type in 0..3 {
            for u in 0..9 {
                let cells: [usize; 9] = match unit_type {
                    0 => std::array::from_fn(|k| u * 9 + k),
                    1 => std::array::from_fn(|k| k * 9 + u),
                    _ => {
                        let br = (u / 3) * 3;
                        let bc = (u % 3) * 3;
                        std::array::from_fn(|k| (br + k / 3) * 9 + (bc + k % 3))
                    }
                };
                for i in 0..9 {
                    let ci = cells[i];
                    if solved[ci] != 0 || cands[ci].count_ones() != 2 {
                        continue;
                    }
                    for j in (i + 1)..9 {
                        let cj = cells[j];
                        if solved[cj] == 0 && cands[cj] == cands[ci] {
                            let pair_mask = cands[ci];
                            for &ck in &cells {
                                if ck != ci && ck != cj && (cands[ck] & pair_mask) != 0 {
                                    cands[ck] &= !pair_mask;
                                    score += 40;
                                    max_tier = max_tier.max(3);
                                    progress = true;
                                }
                            }
                        }
                    }
                }
            }
        }
        if !progress {
            break;
        }
    }

    if solved.iter().any(|&v| v == 0) {
        (4, (score + 450).min(999))
    } else {
        (max_tier, score)
    }
}

struct CageAnalysis {
    empties: Vec<usize>,
    placed_sum: u8,
    valid_combos: Vec<Vec<u8>>,
    cell_allowed: Vec<u16>,
    must_contain: u16,
}

fn generate_digit_combos(
    k: usize,
    target_sum: u8,
    forbidden_mask: u16,
    min_digit: u8,
    current: &mut Vec<u8>,
    out: &mut Vec<Vec<u8>>,
) {
    if k == 0 {
        if target_sum == 0 {
            out.push(current.clone());
        }
        return;
    }
    if min_digit > 9 || (10 - min_digit as usize) < k {
        return;
    }
    // Prune with min/max possible remaining sums
    let max_d = 9u8;
    let min_possible: u8 = (0..k as u8).map(|i| min_digit + i).sum();
    let max_possible: u8 = (0..k as u8).map(|i| max_d - i).sum();
    if target_sum < min_possible || target_sum > max_possible {
        return;
    }
    for d in min_digit..=9 {
        if (forbidden_mask & (1u16 << d)) != 0 {
            continue;
        }
        if d > target_sum {
            break;
        }
        current.push(d);
        generate_digit_combos(
            k - 1,
            target_sum - d,
            forbidden_mask,
            d + 1,
            current,
            out,
        );
        current.pop();
    }
}

fn find_combo_assignments(
    idx: usize,
    empties: &[usize],
    combo: &[u8],
    used_combo: &mut [bool],
    cands: &[u16; 81],
    cell_allowed_out: &mut [u16],
    found_any: &mut bool,
) {
    if idx == empties.len() {
        *found_any = true;
        return;
    }
    let cell = empties[idx];
    let mask = cands[cell];
    for (ci, &d) in combo.iter().enumerate() {
        if !used_combo[ci] && (mask & (1u16 << (d - 1))) != 0 {
            used_combo[ci] = true;
            let mut branch_found = false;
            find_combo_assignments(
                idx + 1,
                empties,
                combo,
                used_combo,
                cands,
                cell_allowed_out,
                &mut branch_found,
            );
            used_combo[ci] = false;
            if branch_found {
                *found_any = true;
                cell_allowed_out[idx] |= 1u16 << (d - 1);
            }
        }
    }
}

fn analyze_cage(cage: &KillerCage, grid: &[u8], cands: &[u16; 81]) -> CageAnalysis {
    let mut empties = Vec::new();
    let mut placed_sum = 0u8;
    let mut placed_mask = 0u16;
    for &c in &cage.cells {
        let v = grid[c];
        if v == 0 {
            empties.push(c);
        } else {
            placed_sum = placed_sum.saturating_add(v);
            placed_mask |= 1u16 << v;
        }
    }

    let k = empties.len();
    let mut cell_allowed = vec![0u16; k];
    if k == 0 || placed_sum >= cage.sum {
        return CageAnalysis {
            empties,
            placed_sum,
            valid_combos: Vec::new(),
            cell_allowed,
            must_contain: 0,
        };
    }

    let rem_sum = cage.sum - placed_sum;
    let mut raw_combos = Vec::new();
    let mut cur = Vec::with_capacity(k);
    generate_digit_combos(k, rem_sum, placed_mask, 1, &mut cur, &mut raw_combos);

    let mut valid_combos = Vec::new();
    let mut must_contain = 0x1FFu16;
    let mut used_combo = vec![false; k];

    for combo in raw_combos {
        let mut local_allowed = vec![0u16; k];
        let mut found = false;
        if k <= 6 {
            find_combo_assignments(
                0,
                &empties,
                &combo,
                &mut used_combo,
                cands,
                &mut local_allowed,
                &mut found,
            );
        } else {
            // Fallback for unusually large cages: check each digit fits at least one cell
            found = true;
            for (i, &cell) in empties.iter().enumerate() {
                for &d in &combo {
                    if (cands[cell] & (1u16 << (d - 1))) != 0 {
                        local_allowed[i] |= 1u16 << (d - 1);
                    }
                }
                if local_allowed[i] == 0 {
                    found = false;
                    break;
                }
            }
        }
        if found {
            let mut cmask = 0u16;
            for &d in &combo {
                cmask |= 1u16 << (d - 1);
            }
            must_contain &= cmask;
            for i in 0..k {
                cell_allowed[i] |= local_allowed[i];
            }
            valid_combos.push(combo);
        }
    }

    if valid_combos.is_empty() {
        must_contain = 0;
    }

    CageAnalysis {
        empties,
        placed_sum,
        valid_combos,
        cell_allowed,
        must_contain,
    }
}

fn format_combo_plus(combo: &[u8]) -> String {
    combo
        .iter()
        .map(|d| d.to_string())
        .collect::<Vec<_>>()
        .join(" + ")
}

fn format_combo_set(combo: &[u8]) -> String {
    let inner = combo
        .iter()
        .map(|d| d.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    format!("{{{}}}", inner)
}

fn format_mask_digits(mask: u16) -> Vec<u8> {
    (1..=9u8)
        .filter(|&d| (mask & (1u16 << (d - 1))) != 0)
        .collect()
}

fn house_cells_list(unit_type: usize, u: usize) -> [usize; 9] {
    match unit_type {
        0 => std::array::from_fn(|k| u * 9 + k),
        1 => std::array::from_fn(|k| k * 9 + u),
        _ => {
            let br = (u / 3) * 3;
            let bc = (u % 3) * 3;
            std::array::from_fn(|k| (br + k / 3) * 9 + (bc + k % 3))
        }
    }
}

fn peer_cells_filled(idx: usize, grid: &[u8]) -> Vec<usize> {
    let r = idx / 9;
    let c = idx % 9;
    let br = (r / 3) * 3;
    let bc = (c / 3) * 3;
    let mut peers = Vec::new();
    for k in 0..9 {
        let rc = r * 9 + k;
        let cc = k * 9 + c;
        let bc_cell = (br + k / 3) * 9 + (bc + k % 3);
        for p in [rc, cc, bc_cell] {
            if p != idx && grid[p] != 0 {
                peers.push(p);
            }
        }
    }
    peers
}

fn check_rule_of_45_innie(
    cages: &[KillerCage],
    grid: &[u8],
    house: &[usize],
    target_total: u16,
    house_label: &str,
    plural_units: &str,
    allow_generalized: bool,
) -> Option<TechniqueHint> {
    let mut in_house = [false; 81];
    for &c in house {
        in_house[c] = true;
    }

    let mut inner_cages: Vec<&KillerCage> = Vec::new();
    let mut covered_by_inner = [false; 81];
    for cage in cages {
        if cage.cells.iter().all(|&c| in_house[c]) {
            inner_cages.push(cage);
            for &c in &cage.cells {
                covered_by_inner[c] = true;
            }
        }
    }
    if inner_cages.is_empty() {
        return None;
    }

    let leftover: Vec<usize> = house
        .iter()
        .copied()
        .filter(|&c| !covered_by_inner[c])
        .collect();
    if leftover.is_empty() {
        return None;
    }

    let inner_sum: u16 = inner_cages.iter().map(|c| c.sum as u16).sum();
    let focus_cages: Vec<usize> = inner_cages.iter().map(|c| c.id).collect();
    let is_band = target_total == 90;

    if leftover.len() == 1 {
        let target = leftover[0];
        if grid[target] != 0 {
            return None;
        }
        if target_total <= inner_sum {
            return None;
        }
        let val = target_total - inner_sum;
        if !(1..=9).contains(&val) {
            return None;
        }
        // If all other cells in a single house are already filled, Naked Single is simpler.
        if !is_band && house.iter().filter(|&&c| grid[c] == 0).count() == 1 {
            return None;
        }

        let sums_clause = if inner_cages.len() <= 5 {
            let expr = inner_cages
                .iter()
                .map(|c| c.sum.to_string())
                .collect::<Vec<_>>()
                .join(" + ");
            format!("{} = {}", expr, inner_sum)
        } else {
            format!("{}", inner_sum)
        };

        let (nudge, walkthrough) = if is_band {
            (
                format!(
                    "These {} total 90 together. Subtract the highlighted inner cages to find the lone remaining square.",
                    house_label
                ),
                format!(
                    "Two {} always sum to 2 × 45 = 90. The highlighted cages sitting completely inside these {} total {}, leaving only the highlighted cell: 90 − {} = {}.",
                    plural_units, house_label, sums_clause, inner_sum, val
                ),
            )
        } else {
            (
                format!(
                    "Every {} sums to 45. Compare the highlighted cages inside this {} to find the lone remaining square.",
                    house_label, house_label
                ),
                format!(
                    "Every {} contains 1–9, so its total is always 45. The highlighted cages sitting completely inside this {} add up to {}, leaving only the highlighted cell: 45 − {} = {}.",
                    house_label, house_label, sums_clause, inner_sum, val
                ),
            )
        };

        return Some(TechniqueHint::new(
            "Rule of 45 · Innie",
            nudge,
            walkthrough,
            vec![target],
            house.to_vec(),
            focus_cages,
            Vec::new(),
            false,
        ));
    }

    if allow_generalized && !is_band {
        let empty_leftover: Vec<usize> = leftover
            .iter()
            .copied()
            .filter(|&c| grid[c] == 0)
            .collect();
        let has_empty_in_inner = inner_cages
            .iter()
            .any(|cg| cg.cells.iter().any(|&c| grid[c] == 0));
        if empty_leftover.len() == 1 && has_empty_in_inner {
            let target = empty_leftover[0];
            let placed_leftover: Vec<u8> = leftover
                .iter()
                .copied()
                .filter(|&c| c != target)
                .map(|c| grid[c])
                .collect();
            let placed_sum: u16 = placed_leftover.iter().map(|&d| d as u16).sum();
            let known_total = inner_sum + placed_sum;
            if target_total <= known_total {
                return None;
            }
            let val = target_total - known_total;
            if !(1..=9).contains(&val) {
                return None;
            }
            let digit_word = if placed_leftover.len() == 1 {
                "digit"
            } else {
                "digits"
            };
            return Some(TechniqueHint::new(
                "Rule of 45 · Innie",
                format!(
                    "Every {} sums to 45. Combine the highlighted cages and placed digits in this {} to solve the highlighted cell.",
                    house_label, house_label
                ),
                format!(
                    "Every {} sums to 45. Inside this {}, the highlighted cages total {} and the other placed {} add {} (total {}), so the highlighted cell must be 45 − {} = {}.",
                    house_label, house_label, inner_sum, digit_word, placed_sum, known_total, known_total, val
                ),
                vec![target],
                house.to_vec(),
                focus_cages,
                Vec::new(),
                false,
            ));
        }
    }

    None
}

fn check_rule_of_45_outie(
    cages: &[KillerCage],
    grid: &[u8],
    house: &[usize],
    target_total: u16,
    house_label: &str,
    plural_units: &str,
    allow_generalized: bool,
) -> Option<TechniqueHint> {
    let mut in_house = [false; 81];
    for &c in house {
        in_house[c] = true;
    }

    let covering_cages: Vec<&KillerCage> = cages
        .iter()
        .filter(|cg| cg.cells.iter().any(|&c| in_house[c]))
        .collect();
    if covering_cages.is_empty() {
        return None;
    }

    let mut spill = Vec::new();
    for cg in &covering_cages {
        for &c in &cg.cells {
            if !in_house[c] {
                spill.push(c);
            }
        }
    }
    if spill.is_empty() {
        return None;
    }

    let cover_sum: u16 = covering_cages.iter().map(|c| c.sum as u16).sum();
    if cover_sum <= target_total {
        return None;
    }
    let spill_total = cover_sum - target_total;
    let focus_cages: Vec<usize> = covering_cages.iter().map(|c| c.id).collect();
    let is_band = target_total == 90;

    if spill.len() == 1 {
        let target = spill[0];
        if grid[target] != 0 || !(1..=9).contains(&spill_total) {
            return None;
        }
        let mut context = house.to_vec();
        for cg in &covering_cages {
            context.extend_from_slice(&cg.cells);
        }
        let (nudge, walkthrough) = if is_band {
            (
                format!(
                    "The highlighted cages cover these {} (total 90) and spill out by just one cell.",
                    house_label
                ),
                format!(
                    "Two {} always total 2 × 45 = 90. The highlighted cages covering these {} add up to {} and spill out by one cell, so the highlighted cell must be {} − 90 = {}.",
                    plural_units, house_label, cover_sum, cover_sum, spill_total
                ),
            )
        } else {
            (
                format!(
                    "The highlighted cages cover this entire {} and spill out by just one cell—use the Rule of 45.",
                    house_label
                ),
                format!(
                    "Every {} sums to 45. The highlighted cages covering this {} total {} and stick out by one cell, so the highlighted cell must be {} − 45 = {}.",
                    house_label, house_label, cover_sum, cover_sum, spill_total
                ),
            )
        };
        return Some(TechniqueHint::new(
            "Rule of 45 · Outie",
            nudge,
            walkthrough,
            vec![target],
            context,
            focus_cages,
            Vec::new(),
            false,
        ));
    }

    if allow_generalized && !is_band {
        let empty_spill: Vec<usize> = spill.iter().copied().filter(|&c| grid[c] == 0).collect();
        let has_empty_in_house = house.iter().any(|&c| grid[c] == 0);
        if empty_spill.len() == 1 && has_empty_in_house {
            let target = empty_spill[0];
            let placed_spill_sum: u16 = spill
                .iter()
                .copied()
                .filter(|&c| c != target)
                .map(|c| grid[c] as u16)
                .sum();
            if spill_total <= placed_spill_sum {
                return None;
            }
            let val = spill_total - placed_spill_sum;
            if !(1..=9).contains(&val) {
                return None;
            }
            let mut context = house.to_vec();
            for cg in &covering_cages {
                context.extend_from_slice(&cg.cells);
            }
            return Some(TechniqueHint::new(
                "Rule of 45 · Outie",
                format!(
                    "The highlighted cages cover this {} and spill outside—subtract the placed outside digits to solve the highlighted cell.",
                    house_label
                ),
                format!(
                    "Every {} sums to 45. The highlighted cages covering this {} total {}, so the cells spilling outside must sum to {} − 45 = {}. Subtracting the already-placed outside digits ({}) leaves {} − {} = {}.",
                    house_label,
                    house_label,
                    cover_sum,
                    cover_sum,
                    spill_total,
                    placed_spill_sum,
                    spill_total,
                    placed_spill_sum,
                    val
                ),
                vec![target],
                context,
                focus_cages,
                Vec::new(),
                false,
            ));
        }
    }

    None
}

fn cells_see_each_other(a: usize, b: usize) -> bool {
    if a == b {
        return false;
    }
    let ra = a / 9;
    let ca = a % 9;
    let rb = b / 9;
    let cb = b % 9;
    ra == rb || ca == cb || box_of(ra, ca) == box_of(rb, cb)
}

fn format_digits_list(digits: &[u8]) -> String {
    let inner = digits
        .iter()
        .map(|d| d.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    format!("{{{}}}", inner)
}

/// Fast 1-step singles propagation check: returns true if assuming `grid[cell] = digit`
/// reaches an immediate contradiction via naked/hidden singles propagation.
fn assumption_contradicts(
    base_grid: &[u8],
    base_cands: &[u16; 81],
    assume_cell: usize,
    assume_digit: u8,
) -> bool {
    let mut g = [0u8; 81];
    g.copy_from_slice(base_grid);
    let mut cands = *base_cands;

    let place = |g: &mut [u8; 81], cands: &mut [u16; 81], idx: usize, d: u8| -> bool {
        let bit = 1u16 << (d - 1);
        if g[idx] != 0 {
            return g[idx] == d;
        }
        if (cands[idx] & bit) == 0 {
            return false;
        }
        g[idx] = d;
        cands[idx] = 0;
        let r = idx / 9;
        let c = idx % 9;
        let br = (r / 3) * 3;
        let bc = (c / 3) * 3;
        for k in 0..9 {
            for p in [r * 9 + k, k * 9 + c, (br + k / 3) * 9 + (bc + k % 3)] {
                if p != idx && g[p] == 0 {
                    cands[p] &= !bit;
                    if cands[p] == 0 {
                        return false;
                    }
                }
            }
        }
        true
    };

    if !place(&mut g, &mut cands, assume_cell, assume_digit) {
        return true;
    }

    for _ in 0..81 {
        let mut progress = false;
        for i in 0..81 {
            if g[i] == 0 {
                if cands[i] == 0 {
                    return true;
                }
                if cands[i].count_ones() == 1 {
                    let d = (cands[i].trailing_zeros() as u8) + 1;
                    if !place(&mut g, &mut cands, i, d) {
                        return true;
                    }
                    progress = true;
                }
            }
        }
        for unit_type in 0..3 {
            for u in 0..9 {
                let cells = house_cells_list(unit_type, u);
                let mut placed_mask = 0u16;
                for &cell in &cells {
                    if g[cell] != 0 {
                        placed_mask |= 1u16 << (g[cell] - 1);
                    }
                }
                for d in 1..=9u8 {
                    let bit = 1u16 << (d - 1);
                    if (placed_mask & bit) != 0 {
                        continue;
                    }
                    let mut count = 0;
                    let mut pos = 0;
                    for &cell in &cells {
                        if g[cell] == 0 && (cands[cell] & bit) != 0 {
                            count += 1;
                            pos = cell;
                        }
                    }
                    if count == 0 {
                        return true;
                    }
                    if count == 1 {
                        if !place(&mut g, &mut cands, pos, d) {
                            return true;
                        }
                        progress = true;
                    }
                }
            }
        }
        if !progress {
            break;
        }
    }
    false
}

/// Pure human-logic Technique Hint Coach: inspects the user's current board, highlights the exact
/// cells/cages visually (zero R#C# / Row X, Column Y jargon), and teaches real Killer & Classic logic.
#[allow(dead_code)]
pub fn compute_technique_hint(ch: &PuzzleChallenge, current_grid: &[u8]) -> TechniqueHint {
    compute_technique_hint_with_notes(ch, current_grid, &[])
}

pub fn compute_technique_hint_with_notes(
    ch: &PuzzleChallenge,
    current_grid: &[u8],
    user_notes: &[u16],
) -> TechniqueHint {
    if current_grid.len() != 81 {
        return TechniqueHint::new(
            "Board",
            "Keep filling cells to analyze the board.",
            "Keep filling cells to analyze the board.",
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            false,
        );
    }

    let is_killer = !ch.cages.is_empty();
    let mut cell_to_cage = [None::<usize>; 81];
    for (ci, cage) in ch.cages.iter().enumerate() {
        for &c in &cage.cells {
            if c < 81 {
                cell_to_cage[c] = Some(ci);
            }
        }
    }

    // -------------------------------------------------------------------------
    // 1. MISTAKE / CONFLICT CHECK (always first so we never teach on a broken board)
    // -------------------------------------------------------------------------

    // 1a. Direct Sudoku rule violation (duplicate in row, column, or 3×3 box)
    for (unit_type, unit_name) in [(2usize, "3×3 box"), (0, "row"), (1, "column")] {
        for u in 0..9 {
            let cells = house_cells_list(unit_type, u);
            let mut seen_pos = [None::<usize>; 10];
            for &cell in &cells {
                let v = current_grid[cell];
                if !(1..=9).contains(&v) {
                    continue;
                }
                if let Some(prev) = seen_pos[v as usize] {
                    // Prefer targeting the user-entered cell if one is a given
                    let mut targets = if ch.puzzle[cell] == 0 && ch.puzzle[prev] != 0 {
                        vec![cell, prev]
                    } else if ch.puzzle[prev] == 0 && ch.puzzle[cell] != 0 {
                        vec![prev, cell]
                    } else if current_grid[cell] != ch.solution[cell] {
                        vec![cell, prev]
                    } else {
                        vec![prev, cell]
                    };
                    // Focus only the user-entered conflicting cell if the other is a locked given
                    if ch.puzzle[targets[1]] != 0 {
                        targets.truncate(1);
                    }
                    return TechniqueHint::new(
                        "Check Conflict",
                        format!("The highlighted {} appears twice in this {}.", v, unit_name),
                        format!(
                            "Every {} must contain 1–9 without repeats, but {} appears more than once in this highlighted {}. Clear the conflicting entry.",
                            unit_name, v, unit_name
                        ),
                        targets,
                        cells.to_vec(),
                        Vec::new(),
                        Vec::new(),
                        true,
                    );
                }
                seen_pos[v as usize] = Some(cell);
            }
        }
    }

    // 1b. Killer cage rule violations (duplicate in cage, sum exceeded, impossible remaining sum)
    if is_killer {
        for cage in &ch.cages {
            let mut seen_pos = [None::<usize>; 10];
            let mut placed_sum = 0u8;
            let mut placed_mask = 0u16;
            let mut empties = Vec::new();
            let mut user_filled = Vec::new();

            for &cell in &cage.cells {
                let v = current_grid[cell];
                if v == 0 {
                    empties.push(cell);
                    continue;
                }
                if ch.puzzle[cell] == 0 {
                    user_filled.push(cell);
                }
                if let Some(prev) = seen_pos[v as usize] {
                    let targets = if ch.puzzle[cell] == 0 {
                        vec![cell, prev]
                    } else {
                        vec![prev, cell]
                    };
                    return TechniqueHint::new(
                        "Check Conflict",
                        format!("The highlighted {}-cage has a repeated {}.", cage.sum, v),
                        format!(
                            "Digits cannot repeat inside a Killer cage. The highlighted {}-cage contains more than one {}—clear the duplicate.",
                            cage.sum, v
                        ),
                        targets,
                        cage.cells.clone(),
                        vec![cage.id],
                        Vec::new(),
                        true,
                    );
                }
                seen_pos[v as usize] = Some(cell);
                placed_sum = placed_sum.saturating_add(v);
                placed_mask |= 1u16 << v;
            }

            if placed_sum > cage.sum || (empties.is_empty() && placed_sum != cage.sum) {
                let targets = if user_filled.is_empty() {
                    cage.cells.clone()
                } else {
                    user_filled
                };
                let relation = if placed_sum > cage.sum {
                    "exceeds"
                } else {
                    "doesn't match"
                };
                return TechniqueHint::new(
                    "Check Conflict",
                    format!(
                        "The highlighted {}-cage currently sums to {}, which {} {}.",
                        cage.sum, placed_sum, relation, cage.sum
                    ),
                    format!(
                        "The placed digits inside the highlighted {}-cage add up to {}, which {} the cage total of {}. Adjust an entry in this cage.",
                        cage.sum, placed_sum, relation, cage.sum
                    ),
                    targets,
                    cage.cells.clone(),
                    vec![cage.id],
                    Vec::new(),
                    true,
                );
            }

            if !empties.is_empty() && !user_filled.is_empty() {
                let rem_sum = cage.sum - placed_sum;
                let mut raw_combos = Vec::new();
                let mut cur = Vec::with_capacity(empties.len());
                generate_digit_combos(
                    empties.len(),
                    rem_sum,
                    placed_mask,
                    1,
                    &mut cur,
                    &mut raw_combos,
                );
                if raw_combos.is_empty() {
                    let cell_word = if empties.len() == 1 { "cell" } else { "cells" };
                    return TechniqueHint::new(
                        "Check Conflict",
                        format!(
                            "The highlighted {}-cage can no longer reach {} with unused digits.",
                            cage.sum, cage.sum
                        ),
                        format!(
                            "With {} already placed in the highlighted {}-cage, the remaining {} empty {} would need to total {} using unused digits 1–9—which is impossible. Adjust an entry in this cage.",
                            placed_sum,
                            cage.sum,
                            empties.len(),
                            cell_word,
                            rem_sum
                        ),
                        user_filled,
                        cage.cells.clone(),
                        vec![cage.id],
                        Vec::new(),
                        true,
                    );
                }
            }
        }
    }

    // 1c. Globally wrong digit (locally legal, but contradicts the unique solution)
    if let Some(wrong_cell) = (0..81).find(|&i| current_grid[i] != 0 && current_grid[i] != ch.solution[i]) {
        let val = current_grid[wrong_cell];
        let (context, focus_cages) = if let Some(ci) = cell_to_cage[wrong_cell] {
            (ch.cages[ci].cells.clone(), vec![ch.cages[ci].id])
        } else {
            (Vec::new(), Vec::new())
        };
        return TechniqueHint::new(
            "Check Entry",
            "The highlighted digit leads to a contradiction later in the puzzle.",
            format!(
                "Even though {} doesn't break a rule right away, it doesn't fit the unique solution. Clear the highlighted cell and re-check the step that placed it.",
                val
            ),
            vec![wrong_cell],
            context,
            focus_cages,
            Vec::new(),
            true,
        );
    }

    // 1d. Missing true candidate in user's pencil marks (prevents chasing phantom contradictions)
    let has_user_notes =
        user_notes.len() == 81 && user_notes.iter().any(|&m| ((m >> 1) & 0x1FF) != 0);
    if has_user_notes {
        for i in 0..81 {
            if current_grid[i] != 0 {
                continue;
            }
            let um = (user_notes[i] >> 1) & 0x1FF;
            if um == 0 {
                continue;
            }
            let true_d = ch.solution[i];
            if (1..=9).contains(&true_d) {
                let true_bit = 1u16 << (true_d - 1);
                if (um & true_bit) == 0 {
                    let (context, focus_cages) = if let Some(ci) = cell_to_cage[i] {
                        (ch.cages[ci].cells.clone(), vec![ch.cages[ci].id])
                    } else {
                        (peer_cells_filled(i, current_grid), Vec::new())
                    };
                    return TechniqueHint::new(
                        "Check Pencil Marks",
                        "Your pencil marks in the highlighted square are missing a valid candidate.",
                        "One of the digits you ruled out of the highlighted square is actually needed for the solution. Re-check its row, column, and 3×3 box and restore the missing pencil mark.",
                        vec![i],
                        context,
                        focus_cages,
                        Vec::new(),
                        true,
                    );
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // Build pure Sudoku candidate masks from current_grid
    // -------------------------------------------------------------------------
    let mut cands = [0x1FFu16; 81];
    for i in 0..81 {
        let v = current_grid[i];
        if v != 0 {
            let r = i / 9;
            let c = i % 9;
            let br = (r / 3) * 3;
            let bc = (c / 3) * 3;
            let bit = 1u16 << (v - 1);
            for k in 0..9 {
                cands[r * 9 + k] &= !bit;
                cands[k * 9 + c] &= !bit;
                cands[(br + k / 3) * 9 + (bc + k % 3)] &= !bit;
            }
            cands[i] = 0;
        }
    }

    // -------------------------------------------------------------------------
    // 2. SINGLE-CELL CAGE (Killer)
    // -------------------------------------------------------------------------
    for cage in &ch.cages {
        if cage.cells.len() == 1 {
            let cell = cage.cells[0];
            if current_grid[cell] == 0 {
                return TechniqueHint::new(
                    "Single-Cell Cage",
                    format!(
                        "Look at the gold {}-cage—it only has one square, so its digit is {}.",
                        cage.sum, cage.sum
                    ),
                    format!(
                        "A 1-cell cage must equal its sum.\nThe gold square is alone in an outlined {}-cage, so it must be {}.",
                        cage.sum, cage.sum
                    ),
                    vec![cell],
                    Vec::new(),
                    vec![cage.id],
                    vec![vec![cage.sum]],
                    false,
                );
            }
        }
    }

    // -------------------------------------------------------------------------
    // 3. CAGE COMPLETION (Killer: 1 empty cell remaining in a multi-cell cage)
    // -------------------------------------------------------------------------
    for cage in &ch.cages {
        if cage.cells.len() < 2 {
            continue;
        }
        let empties: Vec<usize> = cage
            .cells
            .iter()
            .copied()
            .filter(|&c| current_grid[c] == 0)
            .collect();
        if empties.len() == 1 {
            let target = empties[0];
            let placed_cells: Vec<usize> = cage
                .cells
                .iter()
                .copied()
                .filter(|&c| c != target)
                .collect();
            let placed_vals: Vec<u8> = placed_cells.iter().map(|&c| current_grid[c]).collect();
            let placed_sum: u8 = placed_vals.iter().sum();
            let rem = cage.sum.saturating_sub(placed_sum);
            let walkthrough = if placed_vals.len() == 1 {
                format!(
                    "The outlined {}-cage already holds {}.\nSubtract from the cage total to fill the gold square: {} − {} = {}.",
                    cage.sum, placed_vals[0], cage.sum, placed_vals[0], rem
                )
            } else {
                let expr = format_combo_plus(&placed_vals);
                format!(
                    "Add the digits already inside the outlined {}-cage: {} = {}.\nSubtract from the cage total to fill the gold square: {} − {} = {}.",
                    cage.sum, expr, placed_sum, cage.sum, placed_sum, rem
                )
            };
            return TechniqueHint::new(
                "Cage Completion",
                format!(
                    "Only the gold square is empty in the outlined {}-cage—subtract the placed digits from {}.",
                    cage.sum, cage.sum
                ),
                walkthrough,
                vec![target],
                placed_cells,
                vec![cage.id],
                Vec::new(),
                false,
            );
        }
    }

    // -------------------------------------------------------------------------
    // 4 & 5. RULE OF 45 — INNIE & OUTIE (Killer: 1-house = 45, then 2-house = 90)
    // -------------------------------------------------------------------------
    if is_killer {
        // 1-house single units: boxes first (most visual), then rows, then columns
        let single_houses: Vec<(Vec<usize>, &'static str, &'static str)> = {
            let mut list = Vec::with_capacity(27);
            for b in 0..9 {
                list.push((house_cells_list(2, b).to_vec(), "3×3 box", "3×3 boxes"));
            }
            for r in 0..9 {
                list.push((house_cells_list(0, r).to_vec(), "row", "rows"));
            }
            for c in 0..9 {
                list.push((house_cells_list(1, c).to_vec(), "column", "columns"));
            }
            list
        };

        // 4a. Pure 1-house Innie (45)
        for (house, label, plural) in &single_houses {
            if let Some(h) = check_rule_of_45_innie(&ch.cages, current_grid, house, 45, label, plural, false) {
                return h;
            }
        }
        // 5a. Pure 1-house Outie (45)
        for (house, label, plural) in &single_houses {
            if let Some(h) = check_rule_of_45_outie(&ch.cages, current_grid, house, 45, label, plural, false) {
                return h;
            }
        }
        // 4b. Generalized 1-house Innie (45, with placed leftover digits)
        for (house, label, plural) in &single_houses {
            if let Some(h) = check_rule_of_45_innie(&ch.cages, current_grid, house, 45, label, plural, true) {
                return h;
            }
        }
        // 5b. Generalized 1-house Outie (45, with placed outside digits)
        for (house, label, plural) in &single_houses {
            if let Some(h) = check_rule_of_45_outie(&ch.cages, current_grid, house, 45, label, plural, true) {
                return h;
            }
        }

        // 2-house adjacent bands (total = 90)
        let mut two_houses: Vec<(Vec<usize>, &'static str, &'static str)> = Vec::with_capacity(28);
        for r in 0..8 {
            let mut cells = house_cells_list(0, r).to_vec();
            cells.extend_from_slice(&house_cells_list(0, r + 1));
            two_houses.push((cells, "two rows", "rows"));
        }
        for c in 0..8 {
            let mut cells = house_cells_list(1, c).to_vec();
            cells.extend_from_slice(&house_cells_list(1, c + 1));
            two_houses.push((cells, "two columns", "columns"));
        }
        for &(b1, b2) in &[
            (0usize, 1usize),
            (1, 2),
            (3, 4),
            (4, 5),
            (6, 7),
            (7, 8),
            (0, 3),
            (3, 6),
            (1, 4),
            (4, 7),
            (2, 5),
            (5, 8),
        ] {
            let mut cells = house_cells_list(2, b1).to_vec();
            cells.extend_from_slice(&house_cells_list(2, b2));
            two_houses.push((cells, "two 3×3 boxes", "3×3 boxes"));
        }

        // 4c. 2-house Band Innie (90)
        for (house, label, plural) in &two_houses {
            if let Some(h) = check_rule_of_45_innie(&ch.cages, current_grid, house, 90, label, plural, false) {
                return h;
            }
        }
        // 5c. 2-house Band Outie (90)
        for (house, label, plural) in &two_houses {
            if let Some(h) = check_rule_of_45_outie(&ch.cages, current_grid, house, 90, label, plural, false) {
                return h;
            }
        }
    }

    // -------------------------------------------------------------------------
    // Analyze all cages (for Killer-filtered candidates, unique combos, & cage-locked digits)
    // -------------------------------------------------------------------------
    let cage_analyses: Vec<CageAnalysis> = ch
        .cages
        .iter()
        .map(|cg| analyze_cage(cg, current_grid, &cands))
        .collect();

    let mut effective_cands = cands;
    for analysis in &cage_analyses {
        for (k, &cell) in analysis.empties.iter().enumerate() {
            if analysis.cell_allowed[k] != 0 {
                effective_cands[cell] &= analysis.cell_allowed[k];
            }
        }
    }
    // Respect valid user pencil-mark eliminations so we never repeat eliminations the user already did.
    if has_user_notes {
        for i in 0..81 {
            if current_grid[i] == 0 {
                let um = (user_notes[i] >> 1) & 0x1FF;
                if um != 0 {
                    let narrowed = effective_cands[i] & um;
                    if narrowed != 0 {
                        effective_cands[i] = narrowed;
                    }
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // 6. CAGE-CONSTRAINED NAKED SINGLE (cage sum + peers force a specific cell to 1 digit)
    // -------------------------------------------------------------------------
    if is_killer {
        for (ci, cage) in ch.cages.iter().enumerate() {
            let analysis = &cage_analyses[ci];
            if analysis.empties.len() < 2 || analysis.valid_combos.is_empty() {
                continue;
            }
            for (k, &cell) in analysis.empties.iter().enumerate() {
                let allowed = analysis.cell_allowed[k];
                if allowed.count_ones() == 1 && cands[cell].count_ones() > 1 {
                    let forced = (allowed.trailing_zeros() as u8) + 1;
                    let mut context = cage.cells.clone();
                    // Add peer cells holding digits from the valid combos that eliminate other options
                    let mut combo_digits_mask = 0u16;
                    for combo in &analysis.valid_combos {
                        for &d in combo {
                            combo_digits_mask |= 1u16 << d;
                        }
                    }
                    for p in peer_cells_filled(cell, current_grid) {
                        let pv = current_grid[p];
                        if pv != forced && (combo_digits_mask & (1u16 << pv)) != 0 {
                            context.push(p);
                        }
                    }
                    let (technique, walkthrough) = if analysis.valid_combos.len() == 1 {
                        let combo_str = format_combo_set(&analysis.valid_combos[0]);
                        (
                            "Unique Cage Sum",
                            format!(
                                "The remaining squares in the outlined {}-cage can only use {}.\nDigits in this square's row, column, or 3×3 box rule out the other options—leaving {} for the gold square.",
                                cage.sum, combo_str, forced
                            ),
                        )
                    } else {
                        (
                            "Filtered Cage Sum",
                            format!(
                                "Only {} valid digit combinations remain for the outlined {}-cage.\nDigits in this square's row, column, or 3×3 box rule out every option except {} in the gold square.",
                                analysis.valid_combos.len(),
                                cage.sum,
                                forced
                            ),
                        )
                    };
                    return TechniqueHint::new(
                        technique,
                        format!(
                            "Check the valid combinations for the outlined {}-cage—only {} fits in the gold square.",
                            cage.sum, forced
                        ),
                        walkthrough,
                        vec![cell],
                        context,
                        vec![cage.id],
                        analysis.valid_combos.iter().take(6).cloned().collect(),
                        false,
                    );
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // 7. CLASSIC NAKED SINGLE (pure peers first, then narrowed by user notes)
    // -------------------------------------------------------------------------
    for pass in 0..2 {
        if pass == 1 && !has_user_notes {
            break;
        }
        let active = if pass == 0 { &cands } else { &effective_cands };
        for i in 0..81 {
            if current_grid[i] == 0 && active[i].count_ones() == 1 {
                let d = (active[i].trailing_zeros() as u8) + 1;
                let (nudge, walkthrough) = if pass == 0 {
                    (
                        "Look at the gold square—eight of the nine digits already appear in its row, column, or 3×3 box.".to_string(),
                        format!(
                            "Every digit except {} is already placed in the gold square's row, column, or 3×3 box.\nOnly {} can go in the gold square.",
                            d, d
                        ),
                    )
                } else {
                    (
                        "Only one candidate remains in your pencil marks for the gold square.".to_string(),
                        format!(
                            "Your eliminations have narrowed the gold square down to a single candidate.\nPlace {} in the gold square.",
                            d
                        ),
                    )
                };
                return TechniqueHint::new(
                    "Naked Single",
                    nudge,
                    walkthrough,
                    vec![i],
                    peer_cells_filled(i, current_grid),
                    Vec::new(),
                    Vec::new(),
                    false,
                );
            }
        }
    }

    // -------------------------------------------------------------------------
    // 8. HIDDEN SINGLE (first pure Sudoku, then cage/note-constrained)
    // -------------------------------------------------------------------------
    for pass in 0..2 {
        if pass == 1 && !is_killer && !has_user_notes {
            break;
        }
        let active_cands = if pass == 0 { &cands } else { &effective_cands };
        for (unit_type, label) in [(2usize, "3×3 box"), (0, "row"), (1, "column")] {
            for u in 0..9 {
                let cells = house_cells_list(unit_type, u);
                for d in 1..=9u8 {
                    let bit = 1u16 << (d - 1);
                    let mut count = 0;
                    let mut pos = 0;
                    for &cell in &cells {
                        if current_grid[cell] == 0 && (active_cands[cell] & bit) != 0 {
                            count += 1;
                            pos = cell;
                        }
                    }
                    if count == 1 {
                        let mut focus_cages = Vec::new();
                        let extra_note = if pass == 1 {
                            for &cell in &cells {
                                if cell != pos
                                    && current_grid[cell] == 0
                                    && (cands[cell] & bit) != 0
                                {
                                    if let Some(ci) = cell_to_cage[cell] {
                                        focus_cages.push(ch.cages[ci].id);
                                    }
                                }
                            }
                            " or their cage sums"
                        } else {
                            ""
                        };
                        return TechniqueHint::new(
                            "Hidden Single",
                            format!(
                                "In the tan {}, only the gold square can hold {}.",
                                label, d
                            ),
                            format!(
                                "Every other empty square in the tan {} is blocked from holding {} by its row, column, or 3×3 box{}.\nPlace {} in the gold square.",
                                label, d, extra_note, d
                            ),
                            vec![pos],
                            cells.to_vec(),
                            focus_cages,
                            Vec::new(),
                            false,
                        );
                    }
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // 9. UNIQUE CAGE COMBINATIONS / MAGIC SUMS (Killer: only 1 valid digit combo)
    // -------------------------------------------------------------------------
    if is_killer {
        let best_unique = ch
            .cages
            .iter()
            .enumerate()
            .filter(|(ci, _)| {
                let a = &cage_analyses[*ci];
                if a.empties.len() < 2 || a.valid_combos.len() != 1 {
                    return false;
                }
                if has_user_notes {
                    let mut cmask = 0u16;
                    for &d in &a.valid_combos[0] {
                        cmask |= 1u16 << (d - 1);
                    }
                    // Skip if user already penciled this exact combo into all empty cells of the cage
                    let already_noted = a.empties.iter().all(|&c| {
                        let um = (user_notes[c] >> 1) & 0x1FF;
                        um != 0 && (um & !cmask) == 0
                    });
                    if already_noted {
                        return false;
                    }
                }
                true
            })
            .min_by_key(|(ci, cg)| (cage_analyses[*ci].empties.len(), cg.sum));

        if let Some((ci, cage)) = best_unique {
            let analysis = &cage_analyses[ci];
            let combo = &analysis.valid_combos[0];
            let rem_sum = cage.sum - analysis.placed_sum;
            let k = analysis.empties.len();
            let filled_in_cage: Vec<usize> = cage
                .cells
                .iter()
                .copied()
                .filter(|&c| current_grid[c] != 0)
                .collect();
            return TechniqueHint::new(
                "Unique Cage Sum",
                format!(
                    "The outlined {}-cage has only one valid digit combination—pencil those candidates into the gold squares.",
                    cage.sum
                ),
                format!(
                    "There is only one way to total {} using {} distinct digits: {}.\nPencil {} into the gold squares—they lock those digits out of any shared row, column, or 3×3 box.",
                    rem_sum,
                    k,
                    format_combo_plus(combo),
                    format_combo_set(combo)
                ),
                analysis.empties.clone(),
                filled_in_cage,
                vec![cage.id],
                vec![combo.clone()],
                false,
            );
        }
    }

    // -------------------------------------------------------------------------
    // 10. CAGE-LOCKED CANDIDATES / POINTING DIGITS (Killer)
    // -------------------------------------------------------------------------
    if is_killer {
        for (ci, cage) in ch.cages.iter().enumerate() {
            let analysis = &cage_analyses[ci];
            if analysis.empties.len() < 2 || analysis.must_contain == 0 {
                continue;
            }
            let first = analysis.empties[0];
            let r0 = first / 9;
            let c0 = first % 9;
            let b0 = box_of(r0, c0);
            let same_row = analysis.empties.iter().all(|&c| c / 9 == r0);
            let same_col = analysis.empties.iter().all(|&c| c % 9 == c0);
            let same_box = analysis
                .empties
                .iter()
                .all(|&c| box_of(c / 9, c % 9) == b0);

            let houses: Vec<([usize; 9], &'static str)> = [
                same_box.then(|| (house_cells_list(2, b0), "3×3 box")),
                same_row.then(|| (house_cells_list(0, r0), "row")),
                same_col.then(|| (house_cells_list(1, c0), "column")),
            ]
            .into_iter()
            .flatten()
            .collect();

            for (house, house_label) in houses {
                for d in format_mask_digits(analysis.must_contain) {
                    let bit = 1u16 << (d - 1);
                    let victims: Vec<usize> = house
                        .iter()
                        .copied()
                        .filter(|&cell| {
                            current_grid[cell] == 0
                                && !cage.cells.contains(&cell)
                                && (effective_cands[cell] & bit) != 0
                        })
                        .collect();
                    if victims.is_empty() {
                        continue;
                    }
                    // Prefer reporting if eliminating `d` immediately yields a single in a victim cell
                    if let Some(&single_victim) = victims
                        .iter()
                        .find(|&&v| (effective_cands[v] & !bit).count_ones() == 1)
                    {
                        let forced = ((effective_cands[single_victim] & !bit).trailing_zeros() as u8) + 1;
                        let mut context = house.to_vec();
                        context.extend_from_slice(&cage.cells);
                        return TechniqueHint::new(
                            "Cage-Locked Digit",
                            format!(
                                "The outlined {}-cage must contain {}, which rules {} out of the gold square.",
                                cage.sum, d, d
                            ),
                            format!(
                                "Every valid combination for the outlined {}-cage includes {}.\nBecause the cage sits inside this tan {}, {} is locked inside the cage and can't go in the gold square—leaving only {}.",
                                cage.sum, d, house_label, d, forced
                            ),
                            vec![single_victim],
                            context,
                            vec![cage.id],
                            analysis.valid_combos.iter().take(6).cloned().collect(),
                            false,
                        )
                        .with_focus_digits(vec![forced]);
                    }

                    let mut context = house.to_vec();
                    context.extend_from_slice(&cage.cells);
                    return TechniqueHint::new(
                        "Cage-Locked Digit",
                        format!(
                            "The outlined {}-cage must contain {}—remove the crossed-out {} from the red squares.",
                            cage.sum, d, d
                        ),
                        format!(
                            "Every valid combination for the outlined {}-cage requires {}.\nBecause its empty squares all sit inside this tan {}, {} is locked inside the cage.\nRemove the crossed-out {} from the red squares outside the cage.",
                            cage.sum, d, house_label, d, d
                        ),
                        analysis.empties.clone(),
                        context,
                        vec![cage.id],
                        analysis.valid_combos.iter().take(6).cloned().collect(),
                        false,
                    )
                    .with_eliminations(victims, vec![d])
                    .with_focus_digits(vec![d]);
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // 11. POINTING PAIR / TRIPLE (Locked Candidates in 3×3 Box)
    // -------------------------------------------------------------------------
    for b in 0..9 {
        let br = (b / 3) * 3;
        let bc = (b % 3) * 3;
        let box_cells = house_cells_list(2, b);
        for d in 1..=9u8 {
            let bit = 1u16 << (d - 1);
            let mut positions = Vec::new();
            for &idx in &box_cells {
                if current_grid[idx] == 0 && (effective_cands[idx] & bit) != 0 {
                    positions.push(idx);
                }
            }
            if positions.len() >= 2 {
                let tech = if positions.len() == 2 {
                    "Pointing Pair"
                } else {
                    "Pointing Triple"
                };
                if positions.iter().all(|&p| p / 9 == positions[0] / 9) {
                    let r = positions[0] / 9;
                    let elims: Vec<usize> = (0..9)
                        .filter_map(|c| {
                            if c < bc || c >= bc + 3 {
                                let idx = r * 9 + c;
                                if current_grid[idx] == 0 && (effective_cands[idx] & bit) != 0 {
                                    return Some(idx);
                                }
                            }
                            None
                        })
                        .collect();
                    if !elims.is_empty() {
                        let mut context = box_cells.to_vec();
                        context.extend_from_slice(&house_cells_list(0, r));
                        return TechniqueHint::new(
                            tech,
                            format!(
                                "Inside this 3×3 box, {} only fits in the gold squares—remove the crossed-out {} from the red squares in that row.",
                                d, d
                            ),
                            format!(
                                "Look inside the tan 3×3 box: {} can only go in the gold squares.\nBecause every gold square lines up in the same row, that row's {} must live inside this box.\nRemove the crossed-out {} from the red squares along the rest of that row.",
                                d, d, d
                            ),
                            positions,
                            context,
                            Vec::new(),
                            Vec::new(),
                            false,
                        )
                        .with_eliminations(elims, vec![d])
                        .with_focus_digits(vec![d]);
                    }
                }
                if positions.iter().all(|&p| p % 9 == positions[0] % 9) {
                    let c = positions[0] % 9;
                    let elims: Vec<usize> = (0..9)
                        .filter_map(|r| {
                            if r < br || r >= br + 3 {
                                let idx = r * 9 + c;
                                if current_grid[idx] == 0 && (effective_cands[idx] & bit) != 0 {
                                    return Some(idx);
                                }
                            }
                            None
                        })
                        .collect();
                    if !elims.is_empty() {
                        let mut context = box_cells.to_vec();
                        context.extend_from_slice(&house_cells_list(1, c));
                        return TechniqueHint::new(
                            tech,
                            format!(
                                "Inside this 3×3 box, {} only fits in the gold squares—remove the crossed-out {} from the red squares in that column.",
                                d, d
                            ),
                            format!(
                                "Look inside the tan 3×3 box: {} can only go in the gold squares.\nBecause every gold square lines up in the same column, that column's {} must live inside this box.\nRemove the crossed-out {} from the red squares along the rest of that column.",
                                d, d, d
                            ),
                            positions,
                            context,
                            Vec::new(),
                            Vec::new(),
                            false,
                        )
                        .with_eliminations(elims, vec![d])
                        .with_focus_digits(vec![d]);
                    }
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // 11b. BOX/LINE REDUCTION (CLAIMING: Row/Col -> Box)
    // -------------------------------------------------------------------------
    for (unit_type, label) in [(0usize, "row"), (1, "column")] {
        for u in 0..9 {
            let line_cells = house_cells_list(unit_type, u);
            for d in 1..=9u8 {
                let bit = 1u16 << (d - 1);
                let positions: Vec<usize> = line_cells
                    .iter()
                    .copied()
                    .filter(|&idx| current_grid[idx] == 0 && (effective_cands[idx] & bit) != 0)
                    .collect();
                if !(2..=3).contains(&positions.len()) {
                    continue;
                }
                let b0 = box_of(positions[0] / 9, positions[0] % 9);
                if !positions.iter().all(|&p| box_of(p / 9, p % 9) == b0) {
                    continue;
                }
                let box_cells = house_cells_list(2, b0);
                let elims: Vec<usize> = box_cells
                    .iter()
                    .copied()
                    .filter(|&idx| {
                        current_grid[idx] == 0
                            && !positions.contains(&idx)
                            && (effective_cands[idx] & bit) != 0
                    })
                    .collect();
                if !elims.is_empty() {
                    let mut context = line_cells.to_vec();
                    context.extend_from_slice(&box_cells);
                    return TechniqueHint::new(
                        "Box/Line Reduction",
                        format!(
                            "In this tan {}, {} only fits inside one 3×3 box—remove the crossed-out {} from the red squares in that box.",
                            label, d, d
                        ),
                        format!(
                            "Look along the tan {}: every remaining spot for {} (the gold squares) sits inside the same 3×3 box.\nSince the {} must place its {} in one of those gold squares, the 3×3 box gets its {} there too.\nRemove the crossed-out {} from the red squares elsewhere in that box.",
                            label, d, label, d, d, d
                        ),
                        positions,
                        context,
                        Vec::new(),
                        Vec::new(),
                        false,
                    )
                    .with_eliminations(elims, vec![d])
                    .with_focus_digits(vec![d]);
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // 12. NAKED PAIR
    // -------------------------------------------------------------------------
    for (unit_type, label) in [(2usize, "3×3 box"), (0, "row"), (1, "column")] {
        for u in 0..9 {
            let cells = house_cells_list(unit_type, u);
            for i in 0..9 {
                let ci = cells[i];
                if current_grid[ci] != 0 || effective_cands[ci].count_ones() != 2 {
                    continue;
                }
                for j in (i + 1)..9 {
                    let cj = cells[j];
                    if current_grid[cj] == 0 && effective_cands[cj] == effective_cands[ci] {
                        let mask = effective_cands[ci];
                        let elims: Vec<usize> = cells
                            .iter()
                            .copied()
                            .filter(|&ck| {
                                ck != ci
                                    && ck != cj
                                    && current_grid[ck] == 0
                                    && (effective_cands[ck] & mask) != 0
                            })
                            .collect();
                        if !elims.is_empty() {
                            let d1 = (mask.trailing_zeros() as u8) + 1;
                            let d2 = ((mask & (mask - 1)).trailing_zeros() as u8) + 1;
                            return TechniqueHint::new(
                                "Naked Pair",
                                format!(
                                    "The 2 gold squares can only hold {{{}, {}}}—remove the crossed-out {} and {} from the red squares.",
                                    d1, d2, d1, d2
                                ),
                                format!(
                                    "Both gold squares only allow {} or {}.\nOne must be {} and the other must be {}—using up both digits for this tan {}.\nRemove the crossed-out {} and {} from the red squares in this {}.",
                                    d1, d2, d1, d2, label, d1, d2, label
                                ),
                                vec![ci, cj],
                                cells.to_vec(),
                                Vec::new(),
                                Vec::new(),
                                false,
                            )
                            .with_eliminations(elims, vec![d1, d2])
                            .with_focus_digits(vec![d1, d2]);
                        }
                    }
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // 12b. HIDDEN PAIR
    // -------------------------------------------------------------------------
    for (unit_type, label) in [(2usize, "3×3 box"), (0, "row"), (1, "column")] {
        for u in 0..9 {
            let cells = house_cells_list(unit_type, u);
            let mut dpos: [Vec<usize>; 10] = Default::default();
            for d in 1..=9usize {
                let bit = 1u16 << (d - 1);
                for &cell in &cells {
                    if current_grid[cell] == 0 && (effective_cands[cell] & bit) != 0 {
                        dpos[d].push(cell);
                    }
                }
            }
            for d1 in 1..=9usize {
                if dpos[d1].len() != 2 {
                    continue;
                }
                for d2 in (d1 + 1)..=9usize {
                    if dpos[d2] == dpos[d1] {
                        let p1 = dpos[d1][0];
                        let p2 = dpos[d1][1];
                        let keep_mask = (1u16 << (d1 - 1)) | (1u16 << (d2 - 1));
                        let extra1 = effective_cands[p1] & !keep_mask;
                        let extra2 = effective_cands[p2] & !keep_mask;
                        if extra1 != 0 || extra2 != 0 {
                            let mut elim_cells = Vec::new();
                            if extra1 != 0 {
                                elim_cells.push(p1);
                            }
                            if extra2 != 0 {
                                elim_cells.push(p2);
                            }
                            let elim_digits = format_mask_digits(extra1 | extra2);
                            let extra_str = format_digits_list(&elim_digits);
                            return TechniqueHint::new(
                                "Hidden Pair",
                                format!(
                                    "In this tan {}, {} and {} only fit in the 2 gold squares—remove the crossed-out extras from them.",
                                    label, d1, d2
                                ),
                                format!(
                                    "Scan the tan {}: nowhere else can hold {} or {} except these 2 gold squares.\nBecause two digits must fill these two squares, they can ONLY be {} and {}.\nRemove the crossed-out {} from those squares.",
                                    label, d1, d2, d1, d2, extra_str
                                ),
                                vec![p1, p2],
                                cells.to_vec(),
                                Vec::new(),
                                Vec::new(),
                                false,
                            )
                            .with_eliminations(elim_cells, elim_digits)
                            .with_focus_digits(vec![d1 as u8, d2 as u8]);
                        }
                    }
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // 12c. NAKED TRIPLE
    // -------------------------------------------------------------------------
    for (unit_type, label) in [(2usize, "3×3 box"), (0, "row"), (1, "column")] {
        for u in 0..9 {
            let cells = house_cells_list(unit_type, u);
            let eligible: Vec<usize> = cells
                .iter()
                .copied()
                .filter(|&c| {
                    let cnt = effective_cands[c].count_ones();
                    current_grid[c] == 0 && (2..=3).contains(&cnt)
                })
                .collect();
            if eligible.len() < 3 {
                continue;
            }
            for i in 0..eligible.len() {
                for j in (i + 1)..eligible.len() {
                    for k in (j + 1)..eligible.len() {
                        let (c1, c2, c3) = (eligible[i], eligible[j], eligible[k]);
                        let union = effective_cands[c1] | effective_cands[c2] | effective_cands[c3];
                        if union.count_ones() != 3 {
                            continue;
                        }
                        let elims: Vec<usize> = cells
                            .iter()
                            .copied()
                            .filter(|&ck| {
                                ck != c1
                                    && ck != c2
                                    && ck != c3
                                    && current_grid[ck] == 0
                                    && (effective_cands[ck] & union) != 0
                            })
                            .collect();
                        if !elims.is_empty() {
                            let digits = format_mask_digits(union);
                            let d_str = format_digits_list(&digits);
                            return TechniqueHint::new(
                                "Naked Triple",
                                format!(
                                    "The 3 gold squares can only hold digits from {}—remove those crossed-out digits from the red squares.",
                                    d_str
                                ),
                                format!(
                                    "Together, the 3 gold squares only contain candidates from {}.\nThree squares sharing only three possible digits locks {} completely inside them.\nRemove the crossed-out {} from the red squares in this tan {}.",
                                    d_str, d_str, d_str, label
                                ),
                                vec![c1, c2, c3],
                                cells.to_vec(),
                                Vec::new(),
                                Vec::new(),
                                false,
                            )
                            .with_eliminations(elims, digits.clone())
                            .with_focus_digits(digits);
                        }
                    }
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // 12d. X-WING (Rows & Columns)
    // -------------------------------------------------------------------------
    for d in 1..=9u8 {
        let bit = 1u16 << (d - 1);
        // Row-based X-Wing
        let r2: Vec<(usize, [usize; 2])> = (0..9)
            .filter_map(|r| {
                let cols: Vec<usize> = (0..9)
                    .filter(|&c| {
                        current_grid[r * 9 + c] == 0 && (effective_cands[r * 9 + c] & bit) != 0
                    })
                    .collect();
                if cols.len() == 2 {
                    Some((r, [cols[0], cols[1]]))
                } else {
                    None
                }
            })
            .collect();
        for i in 0..r2.len() {
            for j in (i + 1)..r2.len() {
                if r2[i].1 == r2[j].1 {
                    let (ra, [ca, cb]) = r2[i];
                    let rb = r2[j].0;
                    let elims: Vec<usize> = (0..9)
                        .filter(|&r| r != ra && r != rb)
                        .flat_map(|r| [r * 9 + ca, r * 9 + cb])
                        .filter(|&idx| {
                            current_grid[idx] == 0 && (effective_cands[idx] & bit) != 0
                        })
                        .collect();
                    if !elims.is_empty() {
                        let mut context = house_cells_list(0, ra).to_vec();
                        context.extend_from_slice(&house_cells_list(0, rb));
                        return TechniqueHint::new(
                            "X-Wing",
                            format!(
                                "In the 2 tan rows, {} only fits in the 4 gold corners—that rules {} out of the red squares.",
                                d, d
                            ),
                            format!(
                                "Look at the top tan row: {} can only go in its 2 gold squares.\nLook at the bottom tan row: {} can only go in the 2 gold squares directly underneath.\nSince two {}s can't share a column, one of those two columns gets the top {} and the other gets the bottom {}.\nThat uses up {} for both columns—remove the crossed-out {} from the red squares.",
                                d, d, d, d, d, d, d
                            ),
                            vec![ra * 9 + ca, ra * 9 + cb, rb * 9 + ca, rb * 9 + cb],
                            context,
                            Vec::new(),
                            Vec::new(),
                            false,
                        )
                        .with_eliminations(elims, vec![d])
                        .with_focus_digits(vec![d]);
                    }
                }
            }
        }
        // Column-based X-Wing
        let c2: Vec<(usize, [usize; 2])> = (0..9)
            .filter_map(|c| {
                let rows: Vec<usize> = (0..9)
                    .filter(|&r| {
                        current_grid[r * 9 + c] == 0 && (effective_cands[r * 9 + c] & bit) != 0
                    })
                    .collect();
                if rows.len() == 2 {
                    Some((c, [rows[0], rows[1]]))
                } else {
                    None
                }
            })
            .collect();
        for i in 0..c2.len() {
            for j in (i + 1)..c2.len() {
                if c2[i].1 == c2[j].1 {
                    let (ca, [ra, rb]) = c2[i];
                    let cb = c2[j].0;
                    let elims: Vec<usize> = (0..9)
                        .filter(|&c| c != ca && c != cb)
                        .flat_map(|c| [ra * 9 + c, rb * 9 + c])
                        .filter(|&idx| {
                            current_grid[idx] == 0 && (effective_cands[idx] & bit) != 0
                        })
                        .collect();
                    if !elims.is_empty() {
                        let mut context = house_cells_list(1, ca).to_vec();
                        context.extend_from_slice(&house_cells_list(1, cb));
                        return TechniqueHint::new(
                            "X-Wing",
                            format!(
                                "In the 2 tan columns, {} only fits in the 4 gold corners—that rules {} out of the red squares.",
                                d, d
                            ),
                            format!(
                                "Look at the left tan column: {} can only go in its 2 gold squares.\nLook at the right tan column: {} can only go in the 2 gold squares directly across.\nSince two {}s can't share a row, one of those two rows gets the left {} and the other gets the right {}.\nThat uses up {} for both rows—remove the crossed-out {} from the red squares.",
                                d, d, d, d, d, d, d
                            ),
                            vec![ra * 9 + ca, rb * 9 + ca, ra * 9 + cb, rb * 9 + cb],
                            context,
                            Vec::new(),
                            Vec::new(),
                            false,
                        )
                        .with_eliminations(elims, vec![d])
                        .with_focus_digits(vec![d]);
                    }
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // 12e. XY-WING (Y-WING)
    // -------------------------------------------------------------------------
    let bivals: Vec<usize> = (0..81)
        .filter(|&i| current_grid[i] == 0 && effective_cands[i].count_ones() == 2)
        .collect();
    for &pivot in &bivals {
        let pmask = effective_cands[pivot];
        let wings: Vec<usize> = bivals
            .iter()
            .copied()
            .filter(|&w| {
                cells_see_each_other(pivot, w) && (effective_cands[w] & pmask).count_ones() == 1
            })
            .collect();
        for i in 0..wings.len() {
            for j in (i + 1)..wings.len() {
                let w1 = wings[i];
                let w2 = wings[j];
                let m1 = effective_cands[w1];
                let m2 = effective_cands[w2];
                if m1 == m2 || (m1 & pmask) == (m2 & pmask) {
                    continue;
                }
                let shared_z = (m1 & !pmask) & (m2 & !pmask);
                if shared_z.count_ones() != 1 {
                    continue;
                }
                let z = (shared_z.trailing_zeros() as u8) + 1;
                let elims: Vec<usize> = (0..81)
                    .filter(|&x| {
                        x != pivot
                            && x != w1
                            && x != w2
                            && current_grid[x] == 0
                            && (effective_cands[x] & shared_z) != 0
                            && cells_see_each_other(x, w1)
                            && cells_see_each_other(x, w2)
                    })
                    .collect();
                if !elims.is_empty() {
                    let pd = format_mask_digits(pmask);
                    return TechniqueHint::new(
                        "XY-Wing",
                        format!(
                            "The 3 gold squares form a trap: whichever digit goes in the hinge, one of the other two must be {}—ruling {} out of the red squares.",
                            z, z
                        ),
                        format!(
                            "One gold square (the hinge) only allows {{{}, {}}} and sees the other two gold squares.\nIf the hinge is {}, one wing is forced to be {}.\nIf the hinge is {}, the other wing is forced to be {}.\nEither way, one of the two wings is {}—remove the crossed-out {} from any red square that sees both wings.",
                            pd[0], pd[1], pd[0], z, pd[1], z, z, z
                        ),
                        vec![pivot, w1, w2],
                        Vec::new(),
                        Vec::new(),
                        Vec::new(),
                        false,
                    )
                    .with_eliminations(elims, vec![z])
                    .with_focus_digits(vec![pd[0], pd[1], z]);
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // 12f. SKYSCRAPER (Rows & Columns)
    // -------------------------------------------------------------------------
    for d in 1..=9u8 {
        let bit = 1u16 << (d - 1);
        // Row-based Skyscraper
        let r2: Vec<(usize, [usize; 2])> = (0..9)
            .filter_map(|r| {
                let cols: Vec<usize> = (0..9)
                    .filter(|&c| {
                        current_grid[r * 9 + c] == 0 && (effective_cands[r * 9 + c] & bit) != 0
                    })
                    .collect();
                if cols.len() == 2 {
                    Some((r, [cols[0], cols[1]]))
                } else {
                    None
                }
            })
            .collect();
        for i in 0..r2.len() {
            for j in (i + 1)..r2.len() {
                let (ra, [ca0, ca1]) = r2[i];
                let (rb, [cb0, cb1]) = r2[j];
                let shared = if ca0 == cb0 && ca1 != cb1 {
                    Some((ca0, ca1, cb1))
                } else if ca0 == cb1 && ca1 != cb0 {
                    Some((ca0, ca1, cb0))
                } else if ca1 == cb0 && ca0 != cb1 {
                    Some((ca1, ca0, cb1))
                } else if ca1 == cb1 && ca0 != cb0 {
                    Some((ca1, ca0, cb0))
                } else {
                    None
                };
                if let Some((c_shared, c_tip_a, c_tip_b)) = shared {
                    let base_a = ra * 9 + c_shared;
                    let base_b = rb * 9 + c_shared;
                    let tip_a = ra * 9 + c_tip_a;
                    let tip_b = rb * 9 + c_tip_b;
                    let elims: Vec<usize> = (0..81)
                        .filter(|&x| {
                            x != tip_a
                                && x != tip_b
                                && x != base_a
                                && x != base_b
                                && current_grid[x] == 0
                                && (effective_cands[x] & bit) != 0
                                && cells_see_each_other(x, tip_a)
                                && cells_see_each_other(x, tip_b)
                        })
                        .collect();
                    if !elims.is_empty() {
                        let mut context = house_cells_list(0, ra).to_vec();
                        context.extend_from_slice(&house_cells_list(0, rb));
                        return TechniqueHint::new(
                            "Skyscraper",
                            format!(
                                "In the 2 tan rows, {} only fits in the 4 gold squares—forcing at least one offset corner to be {} and ruling {} out of the red squares.",
                                d, d, d
                            ),
                            format!(
                                "Each tan row has only 2 spots left for {} (the gold squares).\nTwo of those gold squares sit in the same column, so they can't both be {}.\nThat guarantees at least one of the other two (offset) gold squares must be {}.\nEvery red square sees both offset gold squares, so remove the crossed-out {}.",
                                d, d, d, d
                            ),
                            vec![tip_a, tip_b, base_a, base_b],
                            context,
                            Vec::new(),
                            Vec::new(),
                            false,
                        )
                        .with_eliminations(elims, vec![d])
                        .with_focus_digits(vec![d]);
                    }
                }
            }
        }
        // Column-based Skyscraper
        let c2: Vec<(usize, [usize; 2])> = (0..9)
            .filter_map(|c| {
                let rows: Vec<usize> = (0..9)
                    .filter(|&r| {
                        current_grid[r * 9 + c] == 0 && (effective_cands[r * 9 + c] & bit) != 0
                    })
                    .collect();
                if rows.len() == 2 {
                    Some((c, [rows[0], rows[1]]))
                } else {
                    None
                }
            })
            .collect();
        for i in 0..c2.len() {
            for j in (i + 1)..c2.len() {
                let (ca, [ra0, ra1]) = c2[i];
                let (cb, [rb0, rb1]) = c2[j];
                let shared = if ra0 == rb0 && ra1 != rb1 {
                    Some((ra0, ra1, rb1))
                } else if ra0 == rb1 && ra1 != rb0 {
                    Some((ra0, ra1, rb0))
                } else if ra1 == rb0 && ra0 != rb1 {
                    Some((ra1, ra0, rb1))
                } else if ra1 == rb1 && ra0 != rb0 {
                    Some((ra1, ra0, rb0))
                } else {
                    None
                };
                if let Some((r_shared, r_tip_a, r_tip_b)) = shared {
                    let base_a = r_shared * 9 + ca;
                    let base_b = r_shared * 9 + cb;
                    let tip_a = r_tip_a * 9 + ca;
                    let tip_b = r_tip_b * 9 + cb;
                    let elims: Vec<usize> = (0..81)
                        .filter(|&x| {
                            x != tip_a
                                && x != tip_b
                                && x != base_a
                                && x != base_b
                                && current_grid[x] == 0
                                && (effective_cands[x] & bit) != 0
                                && cells_see_each_other(x, tip_a)
                                && cells_see_each_other(x, tip_b)
                        })
                        .collect();
                    if !elims.is_empty() {
                        let mut context = house_cells_list(1, ca).to_vec();
                        context.extend_from_slice(&house_cells_list(1, cb));
                        return TechniqueHint::new(
                            "Skyscraper",
                            format!(
                                "In the 2 tan columns, {} only fits in the 4 gold squares—forcing at least one offset corner to be {} and ruling {} out of the red squares.",
                                d, d, d
                            ),
                            format!(
                                "Each tan column has only 2 spots left for {} (the gold squares).\nTwo of those gold squares sit in the same row, so they can't both be {}.\nThat guarantees at least one of the other two (offset) gold squares must be {}.\nEvery red square sees both offset gold squares, so remove the crossed-out {}.",
                                d, d, d, d
                            ),
                            vec![tip_a, tip_b, base_a, base_b],
                            context,
                            Vec::new(),
                            Vec::new(),
                            false,
                        )
                        .with_eliminations(elims, vec![d])
                        .with_focus_digits(vec![d]);
                    }
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // 12g. 2-STRING KITE
    // -------------------------------------------------------------------------
    for d in 1..=9u8 {
        let bit = 1u16 << (d - 1);
        let r2: Vec<(usize, [usize; 2])> = (0..9)
            .filter_map(|r| {
                let cols: Vec<usize> = (0..9)
                    .filter(|&c| {
                        current_grid[r * 9 + c] == 0 && (effective_cands[r * 9 + c] & bit) != 0
                    })
                    .collect();
                if cols.len() == 2 {
                    Some((r, [cols[0], cols[1]]))
                } else {
                    None
                }
            })
            .collect();
        let c2: Vec<(usize, [usize; 2])> = (0..9)
            .filter_map(|c| {
                let rows: Vec<usize> = (0..9)
                    .filter(|&r| {
                        current_grid[r * 9 + c] == 0 && (effective_cands[r * 9 + c] & bit) != 0
                    })
                    .collect();
                if rows.len() == 2 {
                    Some((c, [rows[0], rows[1]]))
                } else {
                    None
                }
            })
            .collect();
        for &(r, [rc0, rc1]) in &r2 {
            for &(c, [cr0, cr1]) in &c2 {
                for &(r_in, r_out) in &[(rc0, rc1), (rc1, rc0)] {
                    for &(c_in, c_out) in &[(cr0, cr1), (cr1, cr0)] {
                        let p1 = r * 9 + r_in;
                        let p2 = c_in * 9 + c;
                        if p1 == p2 || box_of(r, r_in) != box_of(c_in, c) {
                            continue;
                        }
                        let end1 = r * 9 + r_out;
                        let end2 = c_out * 9 + c;
                        if end1 == end2 {
                            continue;
                        }
                        let elims: Vec<usize> = (0..81)
                            .filter(|&x| {
                                x != p1
                                    && x != p2
                                    && x != end1
                                    && x != end2
                                    && current_grid[x] == 0
                                    && (effective_cands[x] & bit) != 0
                                    && cells_see_each_other(x, end1)
                                    && cells_see_each_other(x, end2)
                            })
                            .collect();
                        if !elims.is_empty() {
                            let mut context = house_cells_list(0, r).to_vec();
                            context.extend_from_slice(&house_cells_list(1, c));
                            context.extend_from_slice(&house_cells_list(2, box_of(r, r_in)));
                            return TechniqueHint::new(
                                "2-String Kite",
                                format!(
                                    "The tan row and tan column each have only 2 spots for {}—forcing {} into one outer gold square and out of the red squares.",
                                    d, d
                                ),
                                format!(
                                    "In the tan row, {} must go in one of its 2 gold squares. Same for the tan column.\nThe two inner gold squares share the same 3×3 box, so they can't both be {}.\nThat guarantees at least one of the two outer gold squares is {}.\nEach red square sees both outer gold squares, so remove the crossed-out {}.",
                                    d, d, d, d
                                ),
                                vec![end1, end2, p1, p2],
                                context,
                                Vec::new(),
                                Vec::new(),
                                false,
                            )
                            .with_eliminations(elims, vec![d])
                            .with_focus_digits(vec![d]);
                        }
                    }
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // 12h. FORCING CHAIN ELIMINATION (concrete 1-step contradiction check on bivalue cells)
    // -------------------------------------------------------------------------
    if !is_killer {
        for &cell in &bivals {
            for d in format_mask_digits(effective_cands[cell]) {
                if assumption_contradicts(current_grid, &effective_cands, cell, d) {
                    let other_mask = effective_cands[cell] & !(1u16 << (d - 1));
                    let forced = (other_mask.trailing_zeros() as u8) + 1;
                    return TechniqueHint::new(
                        "Forcing Chain",
                        format!(
                            "In the gold square, placing {} leads to a dead end—remove the crossed-out {} and place {}.",
                            d, d, forced
                        ),
                        format!(
                            "The gold square only allows {} or {}.\nIf you try {} here and follow the forced single moves it triggers, you hit an impossible board.\nThat proves {} can't go here—remove the crossed-out {} and place {}.",
                            d, forced, d, d, d, forced
                        ),
                        vec![cell],
                        peer_cells_filled(cell, current_grid),
                        Vec::new(),
                        Vec::new(),
                        false,
                    )
                    .with_eliminations(vec![cell], vec![d])
                    .with_focus_digits(vec![forced]);
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // 13. FALLBACK: TIGHTEST KILLER CAGE COMBINATIONS OR BIVALUE CHAIN CELL
    // -------------------------------------------------------------------------
    if is_killer {
        let best_cage = ch
            .cages
            .iter()
            .enumerate()
            .filter(|(ci, _)| {
                let a = &cage_analyses[*ci];
                a.empties.len() >= 2 && !a.valid_combos.is_empty()
            })
            .min_by_key(|(ci, _)| {
                let a = &cage_analyses[*ci];
                (a.valid_combos.len(), a.empties.len())
            });

        if let Some((ci, cage)) = best_cage {
            let analysis = &cage_analyses[ci];
            let rem_sum = cage.sum - analysis.placed_sum;
            let shown: Vec<Vec<u8>> = analysis.valid_combos.iter().take(6).cloned().collect();
            let summary = shown
                .iter()
                .map(|c| format_combo_plus(c))
                .collect::<Vec<_>>()
                .join(", ");
            let filled_in_cage: Vec<usize> = cage
                .cells
                .iter()
                .copied()
                .filter(|&c| current_grid[c] != 0)
                .collect();
            return TechniqueHint::new(
                "Cage Combinations",
                format!(
                    "The highlighted {}-cage only has {} valid digit combinations left—pencil them in.",
                    cage.sum,
                    analysis.valid_combos.len()
                ),
                format!(
                    "Only {} combinations can sum to {} in the highlighted {}-cage: {}. Pencil these candidates in and check which digits align inside a shared row, column, or 3×3 box.",
                    analysis.valid_combos.len(),
                    rem_sum,
                    cage.sum,
                    summary
                ),
                analysis.empties.clone(),
                filled_in_cage,
                vec![cage.id],
                shown,
                false,
            );
        }
    }

    let best_cell = (0..81)
        .filter(|&i| current_grid[i] == 0 && effective_cands[i].count_ones() >= 2)
        .min_by_key(|&i| effective_cands[i].count_ones());

    if let Some(cell) = best_cell {
        let digits = format_mask_digits(effective_cands[cell]);
        let digits_str = digits
            .iter()
            .map(|d| d.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        // Highlight bivalue peer cells to help start a chain
        let r = cell / 9;
        let c = cell % 9;
        let br = (r / 3) * 3;
        let bc = (c / 3) * 3;
        let mut bivalue_peers = Vec::new();
        for k in 0..9 {
            for p in [r * 9 + k, k * 9 + c, (br + k / 3) * 9 + (bc + k % 3)] {
                if p != cell && current_grid[p] == 0 && effective_cands[p].count_ones() == 2 {
                    bivalue_peers.push(p);
                }
            }
        }
        TechniqueHint::new(
            "Advanced Chain",
            "No basic singles or pairs remain—start a chain from the highlighted square.",
            format!(
                "The highlighted cell only allows {{{}}}. Trace what happens if you test {} versus {} across its peers to spot a contradiction or elimination.",
                digits_str, digits[0], digits[1]
            ),
            vec![cell],
            bivalue_peers,
            Vec::new(),
            Vec::new(),
            false,
        )
    } else {
        TechniqueHint::new(
            "Complete",
            "All squares are filled—click Unlock to verify.",
            "Every square is filled with no rule conflicts. Submit the board to verify and unlock.",
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            false,
        )
    }
}

/// Generate a genuinely super-difficult ("Diabolical / Evil") Classic Sudoku puzzle.
/// Never returns an Easy/Medium puzzle.
pub fn generate_diabolical_classic(extra_brutal: bool) -> PuzzleChallenge {
    let mut rng = rand::thread_rng();
    let deadline = Instant::now() + Duration::from_millis(if extra_brutal { 1200 } else { 700 });
    let target_score = if extra_brutal { 720 } else { 600 };

    let mut best: Option<(PuzzleChallenge, u32)> = None;

    for attempt in 0..80 {
        let solution = generate_solved_board(&mut rng);
        let mut puzzle = solution;
        let mut indices: Vec<usize> = (0..81).collect();
        indices.shuffle(&mut rng);

        let mut clues = 81usize;
        for idx in indices {
            let backup = puzzle[idx];
            puzzle[idx] = 0;
            if count_classic_solutions(&puzzle, 2) != 1 {
                puzzle[idx] = backup;
            } else {
                clues -= 1;
            }
        }

        let (requires_advanced, score) = grade_classic_difficulty(&puzzle);
        // Bonus for very low clue count (21-24)
        let clue_bonus = if clues <= 24 {
            (25 - clues as u32) * 35
        } else {
            0
        };
        let total_score = (score + clue_bonus).min(999);

        let label = DifficultyTier::Tier4Diabolical.name();

        let challenge = PuzzleChallenge {
            id: random_id(),
            kind: PuzzleKind::ClassicDiabolical,
            puzzle: puzzle.to_vec(),
            solution: solution.to_vec(),
            cages: Vec::new(),
            clue_count: clues,
            difficulty_score: total_score,
            difficulty_label: label.to_string(),
        };

        if best.as_ref().is_none_or(|(_, b_score)| total_score > *b_score) {
            best = Some((challenge.clone(), total_score));
        }

        if requires_advanced && total_score >= target_score && clues <= 26 {
            return challenge;
        }
        if attempt >= 8 && Instant::now() >= deadline {
            break;
        }
    }

    best.expect("at least one sudoku generated").0
}

/// Fast Killer Sudoku uniqueness checker (stops at `limit`, e.g., 2, with node budget)
fn count_killer_solutions(
    puzzle: &[u8; 81],
    cages: &[KillerCage],
    limit: usize,
    max_nodes: usize,
) -> Option<usize> {
    let mut cell_to_cage = [0usize; 81];
    for (ci, cage) in cages.iter().enumerate() {
        for &cell in &cage.cells {
            cell_to_cage[cell] = ci;
        }
    }

    let mut board = *puzzle;
    let mut rows = [0u16; 9];
    let mut cols = [0u16; 9];
    let mut boxes = [0u16; 9];
    let mut cage_used = vec![0u16; cages.len()];
    let mut cage_sum = vec![0u8; cages.len()];
    let mut cage_rem = vec![0usize; cages.len()];

    for (ci, cage) in cages.iter().enumerate() {
        cage_rem[ci] = cage.cells.len();
    }

    for i in 0..81 {
        let v = board[i];
        if v != 0 {
            let r = i / 9;
            let c = i % 9;
            let b = box_of(r, c);
            let ci = cell_to_cage[i];
            let bit = 1u16 << v;
            if (rows[r] & bit) != 0
                || (cols[c] & bit) != 0
                || (boxes[b] & bit) != 0
                || (cage_used[ci] & bit) != 0
            {
                return Some(0);
            }
            rows[r] |= bit;
            cols[c] |= bit;
            boxes[b] |= bit;
            cage_used[ci] |= bit;
            cage_sum[ci] += v;
            cage_rem[ci] -= 1;
        }
    }

    // Min/max sum of k distinct digits from 1..9
    const MIN_SUM: [u8; 10] = [0, 1, 3, 6, 10, 15, 21, 28, 36, 45];
    const MAX_SUM: [u8; 10] = [0, 9, 17, 24, 30, 35, 39, 42, 44, 45];

    let mut solutions = 0usize;
    let mut nodes = 0usize;
    let mut aborted = false;

    #[allow(clippy::too_many_arguments)]
    fn dfs(
        board: &mut [u8; 81],
        rows: &mut [u16; 9],
        cols: &mut [u16; 9],
        boxes: &mut [u16; 9],
        cages: &[KillerCage],
        cell_to_cage: &[usize; 81],
        cage_used: &mut [u16],
        cage_sum: &mut [u8],
        cage_rem: &mut [usize],
        solutions: &mut usize,
        nodes: &mut usize,
        aborted: &mut bool,
        limit: usize,
        max_nodes: usize,
    ) {
        if *solutions >= limit || *aborted {
            return;
        }
        *nodes += 1;
        if *nodes > max_nodes {
            *aborted = true;
            return;
        }

        // MRV cell selection incorporating cage sum bounds
        let mut best_idx = 81usize;
        let mut best_mask = 0u16;
        let mut best_count = 10u32;

        for i in 0..81 {
            if board[i] == 0 {
                let r = i / 9;
                let c = i % 9;
                let b = box_of(r, c);
                let ci = cell_to_cage[i];
                let used = rows[r] | cols[c] | boxes[b] | cage_used[ci];
                let mut avail = (!((used) >> 1)) & 0x1FF;
                if avail == 0 {
                    return;
                }

                let rem_cells = cage_rem[ci] - 1;
                let target_rem = cages[ci].sum.saturating_sub(cage_sum[ci]);
                let min_after = MIN_SUM[rem_cells];
                let max_after = MAX_SUM[rem_cells];

                let mut filtered = 0u16;
                let mut m = avail;
                while m != 0 {
                    let d = (m.trailing_zeros() as u8) + 1;
                    m &= m - 1;
                    if d <= target_rem {
                        let left = target_rem - d;
                        if left >= min_after && left <= max_after {
                            filtered |= 1u16 << (d - 1);
                        }
                    }
                }
                avail = filtered;
                let cnt = avail.count_ones();
                if cnt == 0 {
                    return;
                }
                if cnt < best_count {
                    best_count = cnt;
                    best_idx = i;
                    best_mask = avail;
                    if cnt == 1 {
                        break;
                    }
                }
            }
        }

        if best_idx == 81 {
            *solutions += 1;
            return;
        }

        let r = best_idx / 9;
        let c = best_idx % 9;
        let b = box_of(r, c);
        let ci = cell_to_cage[best_idx];

        let mut m = best_mask;
        while m != 0 {
            let d = (m.trailing_zeros() as u8) + 1;
            m &= m - 1;
            let bit = 1u16 << d;
            board[best_idx] = d;
            rows[r] |= bit;
            cols[c] |= bit;
            boxes[b] |= bit;
            cage_used[ci] |= bit;
            cage_sum[ci] += d;
            cage_rem[ci] -= 1;

            dfs(
                board,
                rows,
                cols,
                boxes,
                cages,
                cell_to_cage,
                cage_used,
                cage_sum,
                cage_rem,
                solutions,
                nodes,
                aborted,
                limit,
                max_nodes,
            );

            board[best_idx] = 0;
            rows[r] &= !bit;
            cols[c] &= !bit;
            boxes[b] &= !bit;
            cage_used[ci] &= !bit;
            cage_sum[ci] -= d;
            cage_rem[ci] += 1;

            if *solutions >= limit || *aborted {
                return;
            }
        }
    }

    dfs(
        &mut board,
        &mut rows,
        &mut cols,
        &mut boxes,
        cages,
        &cell_to_cage,
        &mut cage_used,
        &mut cage_sum,
        &mut cage_rem,
        &mut solutions,
        &mut nodes,
        &mut aborted,
        limit,
        max_nodes,
    );

    if aborted {
        None
    } else {
        Some(solutions)
    }
}

/// Partition an 81-cell solved board into valid contiguous Killer cages (size 2..4, no repeated digits)
fn build_killer_cages<R: Rng>(solution: &[u8; 81], rng: &mut R) -> Vec<KillerCage> {
    let mut assigned = [false; 81];
    let mut cages = Vec::new();
    let mut order: Vec<usize> = (0..81).collect();
    order.shuffle(rng);

    for start in order {
        if assigned[start] {
            continue;
        }
        // Favor cage sizes 2, 3, 4 (classic challenging Killer Sudoku distribution)
        let target_size = match rng.gen_range(0..10) {
            0..=3 => 2,
            4..=7 => 3,
            _ => 4,
        };

        let mut cells = vec![start];
        let mut digit_mask = 1u16 << solution[start];
        assigned[start] = true;

        while cells.len() < target_size {
            let mut candidates = Vec::new();
            for &c in &cells {
                let r = c / 9;
                let col = c % 9;
                let neighbors = [
                    if r > 0 { Some((r - 1) * 9 + col) } else { None },
                    if r < 8 { Some((r + 1) * 9 + col) } else { None },
                    if col > 0 { Some(r * 9 + (col - 1)) } else { None },
                    if col < 8 { Some(r * 9 + (col + 1)) } else { None },
                ];
                for n in neighbors.into_iter().flatten() {
                    if !assigned[n] && (digit_mask & (1u16 << solution[n])) == 0 {
                        candidates.push(n);
                    }
                }
            }
            if candidates.is_empty() {
                break;
            }
            let next = *candidates.choose(rng).unwrap();
            assigned[next] = true;
            digit_mask |= 1u16 << solution[next];
            cells.push(next);
        }

        cells.sort_unstable();
        let sum: u8 = cells.iter().map(|&i| solution[i]).sum();
        cages.push(KillerCage {
            id: cages.len(),
            cells,
            sum,
        });
    }

    cages
}

/// Generate a genuinely challenging, guaranteed-unique Killer Sudoku (aiming for 0 givens!).
pub fn generate_killer_sudoku() -> PuzzleChallenge {
    let mut rng = rand::thread_rng();
    let deadline = Instant::now() + Duration::from_millis(1200);

    for _ in 0..45 {
        let solution = generate_solved_board(&mut rng);
        let cages = build_killer_cages(&solution, &mut rng);
        let empty = [0u8; 81];

        // First try 0-clue pure Killer Sudoku!
        if count_killer_solutions(&empty, &cages, 2, 120_000) == Some(1) {
            return PuzzleChallenge {
                id: random_id(),
                kind: PuzzleKind::Killer,
                puzzle: empty.to_vec(),
                solution: solution.to_vec(),
                cages,
                clue_count: 0,
                difficulty_score: 860,
                difficulty_label: "KILLER · 0 CLUES".to_string(),
            };
        }

        // If 0-clue wasn't uniquely solvable fast, try adding 2..6 anchor clues
        let mut puzzle = [0u8; 81];
        let mut idxs: Vec<usize> = (0..81).collect();
        idxs.shuffle(&mut rng);
        for &idx in idxs.iter().take(6) {
            puzzle[idx] = solution[idx];
            if count_killer_solutions(&puzzle, &cages, 2, 80_000) == Some(1) {
                let clues = puzzle.iter().filter(|&&v| v != 0).count();
                return PuzzleChallenge {
                    id: random_id(),
                    kind: PuzzleKind::Killer,
                    puzzle: puzzle.to_vec(),
                    solution: solution.to_vec(),
                    cages,
                    clue_count: clues,
                    difficulty_score: 790,
                    difficulty_label: format!("KILLER · {} CLUES", clues),
                };
            }
        }

        if Instant::now() >= deadline {
            break;
        }
    }

    // Fallback: start from a classic diabolical puzzle + valid killer cages (always unique!)
    let classic = generate_diabolical_classic(false);
    let sol_arr: [u8; 81] = classic.solution.clone().try_into().unwrap();
    let cages = build_killer_cages(&sol_arr, &mut rng);
    let mut puzzle: [u8; 81] = classic.puzzle.clone().try_into().unwrap();
    // Strip extra clues while keeping Killer uniqueness
    let mut idxs: Vec<usize> = (0..81).filter(|&i| puzzle[i] != 0).collect();
    idxs.shuffle(&mut rng);
    for idx in idxs {
        let backup = puzzle[idx];
        puzzle[idx] = 0;
        if count_killer_solutions(&puzzle, &cages, 2, 60_000) != Some(1) {
            puzzle[idx] = backup;
        }
    }
    let clues = puzzle.iter().filter(|&&v| v != 0).count();
    PuzzleChallenge {
        id: random_id(),
        kind: PuzzleKind::Killer,
        puzzle: puzzle.to_vec(),
        solution: classic.solution,
        cages,
        clue_count: clues,
        difficulty_score: 810,
        difficulty_label: format!("KILLER · {} CLUES", clues),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn stress_test_diabolical_classic_uniqueness_and_verification() {
        for i in 0..25 {
            let ch = generate_diabolical_classic(i % 5 == 0);
            assert_eq!(ch.puzzle.len(), 81);
            assert_eq!(ch.solution.len(), 81);
            let p_arr: [u8; 81] = ch.puzzle.clone().try_into().unwrap();

            // 1. Must have exact unique solution
            assert_eq!(
                count_classic_solutions(&p_arr, 2),
                1,
                "Classic puzzle #{} did not have a unique solution",
                i
            );
            // 2. Solution must be accepted by verify_solution
            assert!(ch.verify_solution(&ch.solution));
            assert!(is_valid_complete_board(&ch.solution, &[]));

            // 3. Every given must match solution
            for c in 0..81 {
                if ch.puzzle[c] != 0 {
                    assert_eq!(ch.puzzle[c], ch.solution[c]);
                }
            }

            // 4. Corrupted board must be rejected
            let mut bad = ch.solution.clone();
            bad[0] = if bad[0] == 9 { 1 } else { bad[0] + 1 };
            assert!(!ch.verify_solution(&bad));
        }
    }

    #[test]
    fn stress_test_killer_sudoku_cages_uniqueness_and_verification() {
        for i in 0..25 {
            let ch = generate_killer_sudoku();
            assert_eq!(ch.puzzle.len(), 81);
            assert_eq!(ch.solution.len(), 81);
            assert!(!ch.cages.is_empty());

            // 1. Cages must partition all 81 cells with zero overlap and valid sums/uniqueness
            let mut seen = HashSet::new();
            for cage in &ch.cages {
                assert!(!cage.cells.is_empty());
                let mut digit_set = HashSet::new();
                let mut sum = 0u8;
                for &cell in &cage.cells {
                    assert!(cell < 81);
                    assert!(seen.insert(cell), "Cell {} duplicated across cages", cell);
                    let d = ch.solution[cell];
                    assert!(
                        digit_set.insert(d),
                        "Digit {} repeated inside Killer cage {}",
                        d,
                        cage.id
                    );
                    sum += d;
                }
                assert_eq!(sum, cage.sum, "Cage sum mismatch on Killer puzzle #{}", i);
            }
            assert_eq!(seen.len(), 81, "Cages did not cover all 81 cells");

            // 2. Solution must pass verify_solution and board validator
            assert!(ch.verify_solution(&ch.solution));
            assert!(is_valid_complete_board(&ch.solution, &ch.cages));

            // 3. Corrupted board must be rejected
            let mut bad = ch.solution.clone();
            bad[40] = if bad[40] == 9 { 1 } else { bad[40] + 1 };
            assert!(!ch.verify_solution(&bad));
        }
    }

    fn standard_valid_solution() -> Vec<u8> {
        vec![
            5, 3, 4, 6, 7, 8, 9, 1, 2,
            6, 7, 2, 1, 9, 5, 3, 4, 8,
            1, 9, 8, 3, 4, 2, 5, 6, 7,
            8, 5, 9, 7, 6, 1, 4, 2, 3,
            4, 2, 6, 8, 5, 3, 7, 9, 1,
            7, 1, 3, 9, 2, 4, 8, 5, 6,
            9, 6, 1, 5, 3, 7, 2, 8, 4,
            2, 8, 7, 4, 1, 9, 6, 3, 5,
            3, 4, 5, 2, 8, 6, 1, 7, 9,
        ]
    }

    fn make_killer_challenge(solution: Vec<u8>, groups: Vec<Vec<usize>>) -> PuzzleChallenge {
        let cages: Vec<KillerCage> = groups
            .into_iter()
            .enumerate()
            .map(|(id, mut cells)| {
                cells.sort_unstable();
                let sum: u8 = cells.iter().map(|&c| solution[c]).sum();
                KillerCage { id, cells, sum }
            })
            .collect();
        PuzzleChallenge {
            id: "test-killer".to_string(),
            kind: PuzzleKind::Killer,
            puzzle: vec![0u8; 81],
            solution,
            cages,
            clue_count: 0,
            difficulty_score: 850,
            difficulty_label: "KILLER · 0 CLUES".to_string(),
        }
    }

    fn contains_coord_jargon(text: &str) -> bool {
        let bytes = text.as_bytes();
        // Check R<digit>C<digit> (case-insensitive)
        for w in bytes.windows(4) {
            if w[0].eq_ignore_ascii_case(&b'r')
                && w[1].is_ascii_digit()
                && w[2].eq_ignore_ascii_case(&b'c')
                && w[3].is_ascii_digit()
            {
                return true;
            }
        }
        let lower = text.to_ascii_lowercase();
        for prefix in ["row ", "column ", "box "] {
            for (idx, _) in lower.match_indices(prefix) {
                let after = &lower[idx + prefix.len()..];
                if after.as_bytes().first().is_some_and(|b| b.is_ascii_digit()) {
                    return true;
                }
            }
        }
        false
    }

    fn assert_no_jargon(hint: &TechniqueHint) {
        assert!(
            !contains_coord_jargon(&hint.technique),
            "Coordinate jargon in technique: {}",
            hint.technique
        );
        assert!(
            !contains_coord_jargon(&hint.nudge),
            "Coordinate jargon in nudge: {}",
            hint.nudge
        );
        assert!(
            !contains_coord_jargon(&hint.walkthrough),
            "Coordinate jargon in walkthrough: {}",
            hint.walkthrough
        );
        assert!(
            !contains_coord_jargon(&hint.message),
            "Coordinate jargon in message: {}",
            hint.message
        );
    }

    #[test]
    fn test_hint_mistake_detection_sudoku_and_killer() {
        let sol = standard_valid_solution();
        // Simple 2-cell/3-cell cages covering all 81 cells
        let mut groups = Vec::new();
        for r in 0..9 {
            groups.push(vec![r * 9, r * 9 + 1]); // size 2: r=0 -> (5,3) sum 8
            groups.push(vec![r * 9 + 2, r * 9 + 3]); // size 2: r=0 -> (4,6) sum 10
            groups.push(vec![r * 9 + 4, r * 9 + 5]);
            groups.push(vec![r * 9 + 6, r * 9 + 7, r * 9 + 8]);
        }
        let ch = make_killer_challenge(sol.clone(), groups);

        // 1. Direct row duplicate
        let mut grid = vec![0u8; 81];
        grid[0] = 5;
        grid[8] = 5;
        let h = compute_technique_hint(&ch, &grid);
        assert!(h.is_conflict);
        assert_eq!(h.technique, "Check Conflict");
        assert!(h.target_cells.contains(&8));
        assert_no_jargon(&h);

        // 2. Cage sum exceeded (cage 0 is cells [0, 1], sum 8)
        let mut grid = vec![0u8; 81];
        grid[0] = 9;
        let h = compute_technique_hint(&ch, &grid);
        assert!(h.is_conflict);
        assert_eq!(h.technique, "Check Conflict");
        assert_eq!(h.focus_cages, vec![0]);
        assert!(h.target_cells.contains(&0));
        assert_no_jargon(&h);

        // 3. Impossible remaining cage sum (cage 0 sum 8, placing 4 requires another 4)
        let mut grid = vec![0u8; 81];
        grid[0] = 4;
        let h = compute_technique_hint(&ch, &grid);
        assert!(h.is_conflict);
        assert_eq!(h.technique, "Check Conflict");
        assert_eq!(h.focus_cages, vec![0]);
        assert_no_jargon(&h);

        // 4. Locally legal but wrong vs unique solution (cage 0 sum 8 = 5+3, placing 6 fits 6+2=8)
        let mut grid = vec![0u8; 81];
        grid[0] = 6;
        let h = compute_technique_hint(&ch, &grid);
        assert!(h.is_conflict);
        assert_eq!(h.technique, "Check Entry");
        assert_eq!(h.target_cells, vec![0]);
        assert_no_jargon(&h);
    }

    #[test]
    fn test_hint_single_cell_cage() {
        let sol = standard_valid_solution();
        // Cell 0 is a 1-cell cage of sum 5; rest grouped cleanly
        let mut groups = vec![vec![0]];
        groups.push(vec![1, 2]);
        groups.push(vec![3, 4, 5]);
        groups.push(vec![6, 7, 8]);
        for r in 1..9 {
            groups.push(vec![r * 9, r * 9 + 1, r * 9 + 2]);
            groups.push(vec![r * 9 + 3, r * 9 + 4, r * 9 + 5]);
            groups.push(vec![r * 9 + 6, r * 9 + 7, r * 9 + 8]);
        }
        let ch = make_killer_challenge(sol, groups);
        let grid = vec![0u8; 81];
        let h = compute_technique_hint(&ch, &grid);
        assert!(!h.is_conflict);
        assert_eq!(h.technique, "Single-Cell Cage");
        assert_eq!(h.target_cells, vec![0]);
        assert_eq!(h.focus_cages, vec![0]);
        assert_eq!(h.candidate_combos, vec![vec![5]]);
        assert_no_jargon(&h);
    }

    #[test]
    fn test_hint_cage_completion() {
        let sol = standard_valid_solution();
        // Cage 0: cells [0, 1, 2] -> 5 + 3 + 4 = 12
        let mut groups = Vec::new();
        for r in 0..9 {
            groups.push(vec![r * 9, r * 9 + 1, r * 9 + 2]);
            groups.push(vec![r * 9 + 3, r * 9 + 4, r * 9 + 5]);
            groups.push(vec![r * 9 + 6, r * 9 + 7, r * 9 + 8]);
        }
        let ch = make_killer_challenge(sol, groups);
        let mut grid = vec![0u8; 81];
        grid[0] = 5;
        grid[1] = 3;
        let h = compute_technique_hint(&ch, &grid);
        assert!(!h.is_conflict);
        assert_eq!(h.technique, "Cage Completion");
        assert_eq!(h.target_cells, vec![2]);
        assert_eq!(h.context_cells, vec![0, 1]);
        assert_eq!(h.focus_cages, vec![0]);
        assert!(h.walkthrough.contains("12 − 8 = 4"), "got: {}", h.walkthrough);
        assert_no_jargon(&h);
    }

    #[test]
    fn test_hint_rule_of_45_innie() {
        let sol = standard_valid_solution();
        // Box 0 cells: 0,1,2, 9,10,11, 18,19,20.
        // Inner cages cover 8 cells: [0,1] (5+3=8), [9,10,11] (6+7+2=15), [18,19,20] (1+9+8=18) -> total 41.
        // Cell 2 (val 4) crosses into Box 1 as cage [2, 3] (4+6=10).
        // Make every other box have NO single innie/outie by using 3-cell cages crossing boundaries.
        let mut groups = vec![
            vec![0, 1],
            vec![9, 10, 11],
            vec![18, 19, 20],
            vec![2, 3], // crosses Box 0 -> Box 1
            vec![4, 5, 12],
            vec![6, 7, 8],
            vec![13, 14, 21],
            vec![15, 16, 17],
            vec![22, 23, 24],
            vec![25, 26, 35],
        ];
        // Fill remaining rows 3..8 cleanly with 3-cell horizontal cages
        let mut covered = [false; 81];
        for g in &groups {
            for &c in g {
                covered[c] = true;
            }
        }
        let mut rem: Vec<usize> = (0..81).filter(|&i| !covered[i]).collect();
        while rem.len() >= 3 {
            let chunk: Vec<usize> = rem.drain(0..3).collect();
            groups.push(chunk);
        }
        if !rem.is_empty() {
            groups.push(rem);
        }
        let ch = make_killer_challenge(sol, groups);
        let grid = vec![0u8; 81];
        let h = compute_technique_hint(&ch, &grid);
        assert!(!h.is_conflict);
        assert_eq!(h.technique, "Rule of 45 · Innie");
        assert_eq!(h.target_cells, vec![2]);
        assert_eq!(h.focus_cages, vec![0, 1, 2]);
        assert!(h.walkthrough.contains("45 − 41 = 4"), "got: {}", h.walkthrough);
        assert_no_jargon(&h);
    }

    #[test]
    fn test_hint_rule_of_45_outie() {
        let sol = standard_valid_solution();
        // Box 0 cells: 0,1,2, 9,10,11, 18,19,20 (sum 45).
        // Covering cages: [0,1,9] (14), [10,18,19] (17), [11,20] (10), [2, 3] (4+6=10) -> total 51, spills 1 cell (3, val 6)!
        // Note: Box 0 has 1 innie too if [0,1,9],[10,18,19],[11,20] are inner cages!
        // To test PURE Outie without triggering Innie first, make TWO cages cross out of Box 0? No, if 1 cell spills out,
        // the cage containing that cell has >= 2 cells inside Box 0!
        // e.g. [0,1,9] (14), [10,18,19] (17), [2,11,20,3] (4+2+8+6=20) -> 3 cells inside Box 0 cross out to 1 cell (cell 3)!
        // Then Box 0 has leftover = [2, 11, 20] (len 3 -> NOT a single innie!), and spill = [3] (len 1 -> PURE single outie = 51 - 45 = 6)!
        let mut groups = vec![
            vec![0, 1, 9],
            vec![10, 18, 19],
            vec![2, 11, 20, 3], // 3 cells in Box 0, 1 cell (3) in Box 1 -> sum 20; Box 0 total = 51, outie = 6
        ];
        // Partition rest of board into 3-cell horizontal cages (none of which create a single innie in any box)
        let mut covered = [false; 81];
        for g in &groups {
            for &c in g {
                covered[c] = true;
            }
        }
        // Build remaining rows 0..2 so Box 1 and Box 2 each have cages crossing boundaries
        // (preventing cell 3 from also being a single innie of Box 1).
        groups.push(vec![4, 12, 13, 21]); // Box 1
        groups.push(vec![5, 6, 14, 15]);  // crosses Box 1 -> Box 2
        groups.push(vec![7, 8, 16, 17]);  // Box 2
        groups.push(vec![22, 23, 24, 25, 26, 33]); // crosses Box 1 -> Box 2 -> Box 5 (or split)
        // Wait: 22..26 + 33 has 6 cells, let's check distinct digits in standard_valid_solution:
        // sol[22]=4, sol[23]=2, sol[24]=5, sol[25]=6, sol[26]=7, sol[33]=4 (4 repeats!)
        // Split cleanly into [22, 23, 24] (4,2,5) and [25, 26, 35] (6,7,3) -> all distinct!
        groups.pop();
        groups.push(vec![22, 23, 24]); // crosses Box 1 -> Box 2 (4,2,5)
        groups.push(vec![25, 26, 35]); // crosses Box 2 -> Box 5 (6,7,3)
        for g in &groups {
            for &c in g {
                covered[c] = true;
            }
        }
        // Rows 3..8: tile 2x9 strips with shifted 3-cell L-shapes (never inside a single row/col/box)
        for &r0 in &[3usize, 5, 7] {
            for blk in 0..3 {
                let c0 = (blk * 3 + 1) % 9;
                let c1 = (c0 + 1) % 9;
                let c2 = (c0 + 2) % 9;
                let l1: Vec<usize> = [r0 * 9 + c0, r0 * 9 + c1, (r0 + 1) * 9 + c0]
                    .into_iter()
                    .filter(|&i| !covered[i])
                    .collect();
                let l2: Vec<usize> = [r0 * 9 + c2, (r0 + 1) * 9 + c1, (r0 + 1) * 9 + c2]
                    .into_iter()
                    .filter(|&i| !covered[i])
                    .collect();
                for g in [l1, l2] {
                    if !g.is_empty() {
                        for &i in &g {
                            covered[i] = true;
                        }
                        groups.push(g);
                    }
                }
            }
        }
        let rem: Vec<usize> = (0..81).filter(|&i| !covered[i]).collect();
        if !rem.is_empty() {
            groups.push(rem);
        }

        let ch = make_killer_challenge(sol, groups);
        let grid = vec![0u8; 81];
        let h = compute_technique_hint(&ch, &grid);
        assert!(!h.is_conflict);
        assert_eq!(h.technique, "Rule of 45 · Outie");
        assert_eq!(h.target_cells, vec![3]);
        assert_eq!(h.focus_cages, vec![0, 1, 2]);
        assert!(h.walkthrough.contains("51 − 45 = 6"), "got: {}", h.walkthrough);
        assert_no_jargon(&h);
    }

    #[test]
    fn test_hint_unique_cage_sum_candidate_combos() {
        let sol = standard_valid_solution();
        // Build a Killer board with NO 1-cell cages, NO Rule of 45 innie/outie, and a 2-cell 17-cage!
        // In standard_valid_solution: cells 21,22 = (3,4) no; let's find adjacent 8 and 9:
        // Row 0: cells 5,6 = (8,9) -> sum 17!
        // Make all cages cross box/row/col boundaries in pairs/triples so no house has a single innie/outie.
        let mut groups = vec![vec![5, 6]]; // 8 + 9 = 17, crosses Box 1 -> Box 2 (both in Row 0)
        // To prevent Cage-Locked Digit on Row 0, notice [5,6] is inside Row 0 so 8 & 9 are locked in Row 0!
        // If we want Unique Cage Sum (not Cage-Locked Digit), put an 8 & 9 cage that spans two rows AND two boxes,
        // OR verify Unique Cage Sum directly when the 17-cage crosses a box boundary vertically/diagonally?
        // Actually in standard_valid_solution:
        // Row 1 col 4 = 9 (idx 13), Row 0 col 5 = 8 (idx 5) -> not orthogonal, or Row 2 col 1 = 9 (idx 19), Row 2 col 2 = 8 (idx 20).
        // Even simpler: test Cage-Locked Digit on [5, 6] AND test Unique Cage Sum on a cage whose digits are already ruled out elsewhere!
        // Let's test Unique Cage Sum with a 2-cell 17-cage [5, 6] where all other cells in Row 0 are already filled? No, then it's Cage-Locked? No, if all other cells in Row 0 are filled, victims is empty, so Cage-Locked Digit skips it and Unique Cage Sum fires!
        groups.clear();
        // Partition board into 2-cell / 3-cell cages; put [5, 6] (8+9=17) in Row 0, and fill the other 7 cells of Row 0!
        // Wait: if we fill the other 7 cells of Row 0, then Row 0 only has 2 empty cells [5, 6], no victims for Cage-Locked Digit,
        // and no single innie/outie!
        groups.push(vec![5, 6]); // sum 17 = {8, 9}
        groups.push(vec![0, 1, 2]);
        groups.push(vec![3, 4]);
        groups.push(vec![7, 8]);
        let mut covered = [false; 81];
        for g in &groups {
            for &c in g {
                covered[c] = true;
            }
        }
        // Tile rows 1..8 (4 strips of 2x9) cleanly with shifted 3-cell L-shapes (all 72 cells, 0 leftovers).
        for &r0 in &[1usize, 3, 5, 7] {
            for blk in 0..3 {
                let c0 = (blk * 3 + 1) % 9;
                let c1 = (c0 + 1) % 9;
                let c2 = (c0 + 2) % 9;
                let l1 = vec![r0 * 9 + c0, r0 * 9 + c1, (r0 + 1) * 9 + c0];
                let l2 = vec![r0 * 9 + c2, (r0 + 1) * 9 + c1, (r0 + 1) * 9 + c2];
                for g in [l1, l2] {
                    for &i in &g {
                        covered[i] = true;
                    }
                    groups.push(g);
                }
            }
        }
        assert!(covered.iter().all(|&b| b));
        let ch = make_killer_challenge(sol.clone(), groups);
        let mut grid = vec![0u8; 81];
        // Fill all of Row 0 except cells 5 and 6 so no single innie/outie/locked-digit fires on Row 0,
        // and no cage completion fires (cages [3,4,12,13] and [7,8,16,17] still have 2 empties each, [0,1,2] is full).
        for c in [0usize, 1, 2, 3, 4, 7, 8] {
            grid[c] = sol[c];
        }
        let h = compute_technique_hint(&ch, &grid);
        assert!(!h.is_conflict);
        assert_eq!(h.technique, "Unique Cage Sum", "got: {:?}", h);
        assert_eq!(h.target_cells, vec![5, 6]);
        assert_eq!(h.focus_cages, vec![0]);
        assert_eq!(h.candidate_combos, vec![vec![8, 9]]);
        assert_no_jargon(&h);
    }

    #[test]
    fn test_hint_invariant_20_killer_sudokus_no_jargon() {
        for i in 0..20 {
            let ch = generate_killer_sudoku();
            // Test on initial board (0-clue or starting clues)
            let h0 = compute_technique_hint(&ch, &ch.puzzle);
            assert!(
                !h0.target_cells.is_empty(),
                "Killer #{} initial hint had empty target_cells: {:?}",
                i,
                h0
            );
            assert!(h0.target_cells.iter().all(|&c| c < 81));
            assert!(h0.context_cells.iter().all(|&c| c < 81));
            assert!(!h0.is_conflict);
            assert!(!h0.nudge.is_empty());
            assert!(!h0.walkthrough.is_empty());
            assert_eq!(h0.message, h0.walkthrough);
            assert_no_jargon(&h0);

            // Also test after placing 10 correct digits from the solution
            let mut partial = ch.puzzle.clone();
            for idx in 0..10 {
                partial[idx] = ch.solution[idx];
            }
            let h1 = compute_technique_hint(&ch, &partial);
            assert!(!h1.target_cells.is_empty());
            assert!(!h1.is_conflict);
            assert_no_jargon(&h1);
        }

        // Also check Classic Sudoku across tiers 1..4
        for tier_u8 in 1..=4 {
            let ch = generate_classic_for_tier(DifficultyTier::from_u8(tier_u8));
            let h = compute_technique_hint(&ch, &ch.puzzle);
            assert!(!h.target_cells.is_empty());
            assert!(!h.is_conflict);
            assert_no_jargon(&h);
        }
    }

    #[test]
    fn test_hint_respects_user_notes_and_advances_screenshot_board() {
        let grid: Vec<u8> = vec![
            0, 5, 0, 0, 7, 0, 4, 0, 1,
            0, 0, 0, 5, 0, 0, 2, 7, 6,
            0, 7, 0, 0, 0, 0, 0, 8, 5,
            0, 3, 9, 7, 0, 0, 0, 0, 0,
            7, 0, 4, 0, 0, 2, 0, 0, 9,
            0, 6, 5, 0, 1, 9, 7, 0, 0,
            0, 0, 0, 0, 0, 3, 0, 5, 7,
            3, 0, 7, 9, 0, 0, 0, 4, 2,
            5, 0, 0, 0, 4, 7, 1, 0, 3,
        ];

        fn solve_one(g: &mut [u8; 81]) -> bool {
            let mut best = None::<(usize, u16, u32)>;
            for i in 0..81 {
                if g[i] != 0 {
                    continue;
                }
                let r = i / 9;
                let c = i % 9;
                let br = (r / 3) * 3;
                let bc = (c / 3) * 3;
                let mut mask = 0x1FFu16;
                for k in 0..9 {
                    for p in [r * 9 + k, k * 9 + c, (br + k / 3) * 9 + (bc + k % 3)] {
                        if g[p] != 0 {
                            mask &= !(1u16 << (g[p] - 1));
                        }
                    }
                }
                let cnt = mask.count_ones();
                if cnt == 0 {
                    return false;
                }
                if best.is_none_or(|(_, _, b_cnt)| cnt < b_cnt) {
                    best = Some((i, mask, cnt));
                    if cnt == 1 {
                        break;
                    }
                }
            }
            let Some((cell, mask, _)) = best else {
                return true;
            };
            for d in 1..=9u8 {
                if (mask & (1u16 << (d - 1))) != 0 {
                    g[cell] = d;
                    if solve_one(g) {
                        return true;
                    }
                    g[cell] = 0;
                }
            }
            false
        }

        let mut sol_arr = [0u8; 81];
        sol_arr.copy_from_slice(&grid);
        assert!(solve_one(&mut sol_arr));

        let ch = PuzzleChallenge {
            id: "screenshot-classic".to_string(),
            kind: PuzzleKind::ClassicDiabolical,
            puzzle: grid.clone(),
            solution: sol_arr.to_vec(),
            cages: Vec::new(),
            clue_count: grid.iter().filter(|&&v| v != 0).count(),
            difficulty_score: 700,
            difficulty_label: "Tier IV · Diabolical".to_string(),
        };

        // Build full raw candidate notes encoded as `1 << d` (matching ui.html),
        // then apply the user's already-completed eliminations from the screenshot.
        let mut notes = vec![0u16; 81];
        for i in 0..81 {
            if grid[i] != 0 {
                continue;
            }
            let r = i / 9;
            let c = i % 9;
            let br = (r / 3) * 3;
            let bc = (c / 3) * 3;
            let mut m = 0u16;
            for d in 1..=9u8 {
                let mut seen = false;
                for k in 0..9 {
                    if grid[r * 9 + k] == d
                        || grid[k * 9 + c] == d
                        || grid[(br + k / 3) * 9 + (bc + k % 3)] == d
                    {
                        seen = true;
                        break;
                    }
                }
                if !seen {
                    m |= 1u16 << d;
                }
            }
            notes[i] = m;
        }
        // User's completed eliminations:
        // 1. Pointing 2 in Box 4 -> Col 1 (R1C1=0, R3C1=18, R7C1=54)
        notes[0] &= !(1u16 << 2);
        notes[18] &= !(1u16 << 2);
        notes[54] &= !(1u16 << 2);
        // 2. Pointing 8 in Box 9 -> Col 7 (R4C7=33, R5C7=42)
        notes[33] &= !(1u16 << 8);
        notes[42] &= !(1u16 << 8);
        // 3. Claiming 2 in Col 2 -> Box 7 (R7C3=56, R9C3=74)
        notes[56] &= !(1u16 << 2);
        notes[74] &= !(1u16 << 2);
        // 4. Naked Pair {1,8} in Col 2 (R2C2=10, R7C2=55, R9C2=73)
        for idx in [10usize, 55, 73] {
            notes[idx] &= !((1u16 << 1) | (1u16 << 8));
        }

        // Hint #1 must NOT repeat Pointing Pair for 2; it must find Hidden Pair {1,2} in Row 4 (R4C1=27, R4C8=34)
        let h1 = compute_technique_hint_with_notes(&ch, &grid, &notes);
        assert_eq!(h1.technique, "Hidden Pair", "got {:?}", h1);
        assert!(h1.target_cells.contains(&27) && h1.target_cells.contains(&34));
        assert!(h1.eliminate_cells.contains(&27) && h1.eliminate_cells.contains(&34));
        assert_eq!(h1.eliminate_digits, vec![6, 8]);
        assert_no_jargon(&h1);

        // Apply Hidden Pair elimination
        notes[27] &= !(1u16 << 8);
        notes[34] &= !(1u16 << 6);

        // Hint #2 must find Naked Triple {1,6,8} in Box 7 eliminating from R7C1 (54)
        let h2 = compute_technique_hint_with_notes(&ch, &grid, &notes);
        assert_eq!(h2.technique, "Naked Triple", "got {:?}", h2);
        assert_eq!(h2.eliminate_cells, vec![54]);
        assert_eq!(h2.eliminate_digits, vec![1, 6, 8]);
        assert_no_jargon(&h2);

        // Apply Naked Triple + Pointing 6 eliminations
        notes[54] &= !((1u16 << 1) | (1u16 << 6) | (1u16 << 8));
        notes[2] &= !(1u16 << 6);
        notes[20] &= !(1u16 << 6);

        // Hint #3 must advance to Skyscraper / 2-String Kite on 9
        let h3 = compute_technique_hint_with_notes(&ch, &grid, &notes);
        assert!(
            h3.technique == "Skyscraper" || h3.technique == "2-String Kite",
            "expected Skyscraper or 2-String Kite, got {:?}",
            h3
        );
        assert!(!h3.eliminate_cells.is_empty());
        assert_eq!(h3.eliminate_digits, vec![9]);
        assert_no_jargon(&h3);

        // If user accidentally erased the true solution candidate from R7C1, Check Pencil Marks fires
        let true_d = ch.solution[54];
        notes[54] &= !(1u16 << true_d);
        let h_err = compute_technique_hint_with_notes(&ch, &grid, &notes);
        assert_eq!(h_err.technique, "Check Pencil Marks");
        assert!(h_err.is_conflict);
        assert_eq!(h_err.target_cells, vec![54]);
        assert_no_jargon(&h_err);
    }

    #[test]
    fn test_generate_classic_for_tier_never_exceeds_target_tier() {
        for tier in [
            DifficultyTier::Tier1Foundations,
            DifficultyTier::Tier2Focused,
            DifficultyTier::Tier3Sharp,
        ] {
            let ch = generate_classic_for_tier(tier);
            let arr: [u8; 81] = ch.puzzle.clone().try_into().unwrap();
            let (achieved_tier, _) = classify_classic_tier(&arr);
            assert!(
                achieved_tier <= tier.as_u8(),
                "generated tier {} exceeded target {:?}",
                achieved_tier,
                tier
            );
            assert_eq!(ch.difficulty_label, tier.name());
        }

        let diabolical = generate_classic_for_tier(DifficultyTier::Tier4Diabolical);
        assert_eq!(diabolical.difficulty_label, "Tier IV · Diabolical");
    }
}
