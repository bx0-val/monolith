# Monolith — Launch & Marketing Kit

## Positioning
- **Name:** Monolith
- **One-liner:** A cross-platform (Windows, macOS, Linux) focus enforcer that replaces distracting sites with a Diabolical Sudoku. No skip.
- **Core Thesis (The Ratchet):** Easy to lock, brutal to unlock. One click to install or add a site; a Tier-V Diabolical Sudoku to get 15 minutes of access, remove a site, or uninstall.
- **Repo:** https://github.com/bx0-val/monolith

---

## 1. X / Twitter Launch Thread

**Tweet 1 (Hook + screenshot/video of typing x.com -> turning into Monolith):**
> I built a cross-platform app (Windows, macOS, Linux) that takes over instagram.com and x.com with a super difficult Sudoku.
>
> No skip button. No hints.
>
> Classic Diabolical -> 15 min of access.
> 0-clue Killer Sudoku -> 30 min of access.
> Want to turn it off -> another Diabolical Sudoku.
>
> Enforces at the OS kernel firewall level (WFP / PF / nftables). Open source in Rust.
>
> https://github.com/bx0-val/monolith

**Tweet 2 (Psychology / Attention Economics + The Ratchet):**
> Social feeds are engineered to hijack System 1—zero friction between impulse and cheap dopamine.
>
> A 23-clue Diabolical Sudoku forces a hard metabolic handoff to System 2 (prefrontal cortex). Half the time you realize you didn't even want to scroll and close the tab.
>
> And it works like a ratchet: 1 click to lock a site, a Tier-V Sudoku to unlock, remove a site, or turn it off.

**Tweet 3 (Technical flex that devs love):**
> Under the hood it's a single ~1.2 MB Rust binary:
> - Persistent Windows Filtering Platform (WFP) rules inside `tcpip.sys` (Ring 0)
> - Local trusted TLS intercept on `:443` so https://x.com literally becomes the Sudoku tab
> - Terminates active TCP sockets (`MIB_TCP_STATE_DELETE_TCB`) the second your 15 minutes expire
> - Server-side solution verification (never sent to the browser)

**Tweet 4 (Puzzle modes + CTA):**
> Ships with two modes:
> 1. Classic Diabolical Sudoku (21-26 clues, singles-only puzzles are rejected by the grader)
> 2. 0-clue Killer Sudoku (dashed sum cages, guaranteed unique solution)
>
> One-line install:
> Windows: `irm https://raw.githubusercontent.com/bx0-val/monolith/main/install.ps1 | iex`
> macOS/Linux: `curl -fsSL https://raw.githubusercontent.com/bx0-val/monolith/main/install.sh | sudo sh`
>
> Star it if you need to reclaim your brain: https://github.com/bx0-val/monolith

---

## 2. Hacker News (Show HN)

**Title:**
`Show HN: Monolith – A Windows WFP blocker that gates X and Instagram behind Diabolical Sudoku`

**Body:**
Hi HN,

I built Monolith because every browser extension blocker I tried took 3 seconds to disable in a moment of weakness.

Monolith is a single-binary Rust utility for Windows that runs as a hardened `NT AUTHORITY\SYSTEM` service:

- **Ring-0 enforcement:** Uses the Windows Filtering Platform (WFP) with persistent sublayers (`0xFFFF`) to block resolved IPs in `tcpip.sys`, plus `hosts` enforcement and `SetTcpEntry` (`MIB_TCP_STATE_DELETE_TCB`) to kill open TCP connections when an unlock timer expires.
- **Browser takeover:** Redirects blocked domains to loopback and serves an archival paper-and-ink Sudoku directly over HTTPS (`:443`) using a locally generated Root CA (installed in `LocalMachine\Root` + Firefox enterprise roots policy). Solving the puzzle lifts the lock and reloads the tab into the real site for 15 minutes.
- **Asymmetric friction (ratchet):** Adding a new domain in the Sites tab is instant (and hot-reloads the local leaf TLS cert). Removing a site or uninstalling Monolith requires solving a separate Tier-V Diabolical Sudoku. The service DACL strips `SERVICE_STOP` and `DELETE` from Admins/Users, and `state.json` is locked to `SYSTEM`.
- **Puzzle engine:** Generates guaranteed-unique Diabolical Classic Sudokus (graded to reject singles-only puzzles) and 0-clue Killer Sudokus in a few milliseconds. Solutions are verified strictly server-side.

Repo (MIT): https://github.com/bx0-val/monolith

Happy to answer questions about the WFP/TLS architecture or the Sudoku generator.

---

## 3. Reddit (`r/productivity`, `r/getdisciplined`, `r/rust`, `r/selfhosted`)

**Title (`r/productivity` / `r/getdisciplined`):**
`I made a free Windows app that forces me to solve a Diabolical Sudoku every time I open Instagram or X (and another one to turn it off)`

**Body:**
I realized I couldn't trust myself with Chrome extensions because I'd just toggle them off in 2 seconds.

So I built **Monolith** (free, open-source, Windows).

Whenever I type `instagram.com` or `x.com` in any browser, the tab itself turns into a clean, minimalist Diabolical Sudoku (Classic or 0-clue Killer Sudoku). No skip button, no hints. If I solve it, I get 15 minutes of access, and then it locks again automatically.

The key design idea is **asymmetric friction**:
- Adding any distracting site (`reddit.com`, `tiktok.com`, `youtube.com`) takes 1 click.
- Removing a site or turning Monolith off requires solving another super-difficult Sudoku.
- You can't just close it in Task Manager or stop the service—it enforces at the Windows kernel firewall (WFP) level.

Usually by the time I look at a 23-clue Sudoku, I realize I didn't actually want to scroll Instagram anyway and go back to work.

GitHub (open source, 1-line install): https://github.com/bx0-val/monolith

---

## 4. Product Hunt

- **Name:** Monolith
- **Tagline:** Earn your dopamine. Block distracting sites behind Diabolical Sudoku.
- **Topics:** Productivity, Open Source, Developer Tools, Focus
- **Description:** Monolith is a system-wide Windows focus enforcer built in Rust. When you open Instagram, X, or any site you add, the browser tab becomes a clean Diabolical Classic or Killer Sudoku. Solve it for 15 minutes of access. Adding sites is instant; removing a site or disabling Monolith requires solving another Diabolical Sudoku.
