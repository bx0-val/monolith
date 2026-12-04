# Monolith — Launch & Marketing Kit

## Positioning
- **Name:** Monolith
- **One-liner:** A cross-platform (Windows, macOS, Linux), system-wide focus tool that replaces distracting sites with an adaptive Sudoku. No skip.
- **Core Thesis (The Ratchet):** Easy to lock, hard to unlock. One click to install or add any distracting site; solve an adaptive Sudoku (10 min at your current rank, 20 min for a Stretch puzzle one tier up, 30 min for 0-clue Killer) to earn access, remove a site, or uninstall. Unused minutes bank automatically when you close the tab or click **Pause & bank**, so earned time is never wasted in the background.
- **Repo:** https://github.com/bx0-val/monolith

---

## 1. X / Twitter Launch Thread

**Tweet 1 (Hook + screenshot/video of typing x.com -> turning into Monolith):**
> I built a cross-platform, system-wide focus tool (Windows, macOS, Linux) that takes over any distracting site you add (X, Instagram, Reddit, YouTube, etc.) with an adaptive Sudoku.
>
> No skip button. Built-in Hint Coach teaches the technique instead of giving the answer.
>
> Current rank -> 10 min of access.
> Stretch (1 tier up) -> 20 min + rank up.
> 0-clue Killer Sudoku -> 30 min of access.
> Want to turn it off -> solve another Sudoku.
>
> Enforces via the OS firewall (WFP / PF / nftables), `hosts`, and a background service. Open source in Rust.
>
> https://github.com/bx0-val/monolith

**Tweet 2 (Psychology / Attention Economics + The Ratchet):**
> Social feeds are engineered to hijack System 1—zero friction between impulse and cheap dopamine.
>
> A logic-graded Sudoku forces a hard metabolic handoff to System 2 (prefrontal cortex). Half the time you realize you didn't even want to scroll and close the tab.
>
> And it works like a ratchet: 1 click to lock any site, a server-verified Sudoku to unlock, remove a site, or turn it off.

**Tweet 3 (Technical flex that devs love):**
> Under the hood it's a single ~1.2 MB Rust binary running as a hardened system service:
> - OS firewall rules (Windows WFP / macOS PF / Linux nftables) + `hosts` enforcement
> - Local trusted TLS on loopback `:443` so blocked sites literally become the Sudoku tab (plus `--no-ca` block-only mode)
> - Terminates active TCP sockets (`MIB_TCP_STATE_DELETE_TCB` / `pfctl -k`) the second your unlock timer expires
> - Server-side solution verification (solutions are never sent to the browser)

**Tweet 4 (Puzzle modes + CTA):**
> Ships with an adaptive 4-tier puzzle engine + Hint Coach:
> 1. Classic Sudoku (scales across 4 tiers -> 10 min at your rank, 20 min + rank-up on Stretch)
> 2. 0-clue Killer Sudoku (dashed sum cages, guaranteed unique solution -> 30 min)
> 3. Hint Coach (explains the exact human deduction you're missing—never a raw answer dump)
>
> One-line install:
> Windows: `irm https://raw.githubusercontent.com/bx0-val/monolith/main/install.ps1 | iex`
> macOS/Linux: `curl -fsSL https://raw.githubusercontent.com/bx0-val/monolith/main/install.sh | sudo sh`
>
> Star it if you need to reclaim your brain: https://github.com/bx0-val/monolith

---

## 2. Hacker News (Show HN)

**Title:**
`Show HN: Monolith – System-wide focus tool that gates distracting sites behind adaptive Sudoku`

**Body:**
Hi HN,

I built Monolith because every browser extension blocker I tried took 3 seconds to disable in a moment of weakness.

Monolith is a cross-platform, single-binary Rust tool (Windows, macOS, Linux) that runs as a hardened system service (`NT AUTHORITY\SYSTEM` on Windows, `launchd` on macOS, `systemd` on Linux):

- **OS firewall enforcement:** Configures persistent OS firewall rules (Windows Filtering Platform via the Base Filtering Engine, macOS PF anchor, Linux `nftables`) to block resolved IPs of locked sites, paired with `hosts` enforcement and active TCP socket termination (`SetTcpEntry` / `pfctl -k`) when an unlock timer expires.
- **Browser takeover (optional):** Redirects blocked domains to loopback and serves an archival paper-and-ink Sudoku directly over HTTPS (`:443`) using a locally generated per-device Root CA (or install with `--no-ca` for block-only mode). Solving the puzzle lifts the lock and reloads the tab into the real site for 10, 20, or 30 minutes.
- **Asymmetric friction (ratchet):** Adding any distracting domain (`reddit.com`, `youtube.com`, `x.com`, etc.) in the Sites tab is instant (and hot-reloads the local leaf TLS cert). Removing a site or uninstalling Monolith requires solving a separate Sudoku. Service hardening prevents casual stop commands, and `state.json` is locked to `SYSTEM` / `root`.
- **Adaptive 4-tier puzzle engine & Hint Coach:** Generates guaranteed-unique Classic Sudokus across 4 logic-graded tiers (**10 min** at your current rank, **20 min** for a Stretch puzzle one tier up to rank up) and 0-clue Killer Sudokus (**30 min**). Includes a **Hint Coach** that explains the next human solving technique without spoiling the answer. Solutions are verified strictly server-side.
- **Time Banking:** Earned minutes bank automatically when you close the tab, go idle, sleep your machine, or click **Pause & bank**—so your effort is never wasted in the background. Reopening a blocked site lets you resume with one click (**Use banked time**) instead of solving another puzzle.

Repo (MIT): https://github.com/bx0-val/monolith

Happy to answer questions about the OS firewall/TLS architecture or the Sudoku generator.

---

## 3. Reddit (`r/productivity`, `r/getdisciplined`, `r/rust`, `r/selfhosted`)

**Title (`r/productivity` / `r/getdisciplined`):**
`I made a free, open-source app that forces me to solve a Sudoku every time I open a distracting site (and another one to turn it off)`

**Body:**
I realized I couldn't trust myself with Chrome extensions because I'd just toggle them off in 2 seconds.

So I built **Monolith** (free, open-source, Windows / macOS / Linux).

Whenever I open a blocked site (`instagram.com`, `x.com`, `reddit.com`, `youtube.com`, or any site I add) in any browser, the tab itself turns into a clean, minimalist Sudoku. No skip button—if I'm stuck, the built-in **Hint Coach** teaches me the exact solving technique instead of dumping the answer. Solve at my current rank for **10 minutes**, beat a **Stretch** puzzle one tier up for **20 minutes** and a rank-up, or tackle a **0-clue Killer Sudoku** for **30 minutes**. With **Time Banking**, unused minutes bank automatically when I close the tab or click **Pause & bank**, so my effort is never wasted in the background.

The key design idea is **asymmetric friction**:
- Adding any distracting site (`reddit.com`, `tiktok.com`, `youtube.com`, etc.) takes 1 click.
- Removing a site or turning Monolith off requires solving another Sudoku.
- You can't just close it in Task Manager or stop the service—it enforces system-wide using the OS firewall (WFP / PF / nftables), `hosts`, and a hardened background service.

Usually by the time I look at the grid, I realize I didn't actually want to scroll anyway and go back to work.

GitHub (open source, 1-line install): https://github.com/bx0-val/monolith

---

## 4. Product Hunt

- **Name:** Monolith
- **Tagline:** Earn your dopamine. Block distracting sites behind adaptive Sudoku.
- **Topics:** Productivity, Open Source, Developer Tools, Focus
- **Description:** Monolith is a cross-platform, system-wide focus tool built in Rust (Windows, macOS, Linux). When you open Instagram, X, Reddit, YouTube, or any distracting site you add, the browser tab becomes a clean, adaptive Sudoku. Solve at your current rank for 10 minutes, beat a Stretch puzzle one tier up for 20 minutes and a rank-up, or solve a 0-clue Killer Sudoku for 30 minutes—with a built-in Hint Coach that teaches techniques instead of spoiling answers, and Time Banking so unused minutes save automatically when you close the tab or click Pause & bank. Adding sites is instant; removing a site or disabling Monolith requires solving another Sudoku.
