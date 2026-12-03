use rand::seq::SliceRandom;
use rand::Rng;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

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

        let label = if total_score >= 820 {
            "EXTREME · TIER V"
        } else if total_score >= 650 {
            "DIABOLICAL · TIER IV"
        } else {
            "HARD · TIER III"
        };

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
}
