<p align="center">
  <img src="assets/hero.png" alt="Monolith — Earn your dopamine" width="100%" />
</p>

# Monolith

**A system-wide focus tool (battle-tested on Windows; experimental macOS & Linux builds — PRs welcome) that takes over distracting sites with an adaptive Sudoku. No skip.**

Want 10 minutes on Instagram, X, Reddit, YouTube, or any distracting site you add? Solve a puzzle at your current rank (Classic scales gradually from Tier I Foundations up to Tier III Sharp). Want 20 minutes? Beat a **Stretch** puzzle one tier above you—reaching Tier IV Diabolical—for double rank progress. Want 30 minutes? Solve a 0-clue **Killer Sudoku**. Stuck? Click **Hint** to learn the exact human technique you're missing—never a raw answer dump. Unused minutes bank automatically when you close the tab or click **Pause & bank**, so your effort is never wasted in the background.

---

## Philosophy: Friction, Attention Economics & System 2

Modern feeds are not competing with your willpower—they are engineered to bypass it. Billions of dollars in behavioral optimization exist to compress the distance between an unconscious impulse and a variable-ratio reward down to milliseconds. That loop runs entirely in **System 1** (fast, automatic, limbic habit).

Willpower is a depleting metabolic resource; **choice architecture** is not.

Monolith applies three principles from cognitive psychology and attention economics:

1. **The System 2 Circuit-Breaker:** A logic-graded Sudoku or 0-clue Killer Sudoku cannot be solved on autopilot. The moment a distracting tab turns into a grid, your brain is forced into a metabolic handoff from System 1 to **System 2** (prefrontal working memory, deliberate constraint propagation). Half the time, by the second row, you realize you didn't actually want to scroll—you were just avoiding a hard thought—and you close the tab voluntarily.
2. **Asymmetric Friction (The Ratchet):** Every conventional site blocker fails for the same reason: if it is easy to configure, it is just as easy to disable when your discipline drops at 11 PM. Monolith splits the friction in two:
   - **Zero friction to lock:** One-line install on Windows, macOS, or Linux. Adding any distracting domain (`reddit.com`, `tiktok.com`, `youtube.com`, or any custom site) in the **Monolith** management app takes one click.
   - **High friction to unlock or remove:** Earning access (**10 min** at your current rank, **20 min** for a Stretch puzzle one tier up, **30 min** for Killer), removing a site, or disabling Monolith all require solving a server-verified Sudoku. No skip button—and if you're stuck, the built-in **Hint Coach** teaches you the next human deduction instead of spoiling the answer.
3. **Earned Dopamine Over Cheap Dopamine:** Infinite feeds flatten baseline motivation by delivering high-frequency stimulation with zero cognitive cost. Monolith does not lecture you, lock you out permanently, or sell you a subscription—it simply re-attaches effort to reward. If you want to check X, Instagram, or Reddit, earn it with focused thought.

---

## Install

### Windows (10 / 11)
```powershell
irm https://raw.githubusercontent.com/bx0-val/monolith/main/install.ps1 | iex
```
Or download `monolith.exe` from [GitHub Releases](https://github.com/bx0-val/monolith/releases/latest) and double-click it.

### macOS (Apple Silicon & Intel) & Linux (x86_64) — Experimental
> [!NOTE]
> Monolith is battle-tested on Windows. macOS (`pfctl` + `launchd`) and Linux (`nftables` + `systemd`) builds compile and self-test in CI, but have not been live-tested across every distro/browser setup (e.g. Linux Firefox may need `--no-ca` mode). Bug reports and PRs are very welcome.

```sh
curl -fsSL https://raw.githubusercontent.com/bx0-val/monolith/main/install.sh | sudo sh
```

### Build from source (any OS)
```sh
git clone https://github.com/bx0-val/monolith.git
cd monolith
cargo build --release
sudo ./target/release/monolith install   # or .\target\release\monolith.exe install on Windows
```

---

## How It Works

Monolith compiles to a single native Rust executable (`~1.2 MB`) and enforces system-wide on every platform using the OS firewall, `hosts`, and a background service:

| Layer | Windows | macOS | Linux |
|---|---|---|---|
| **OS Firewall** | Windows Filtering Platform (WFP via BFE, `0xFFFF` sublayer) | PF anchor (`com.monolith`) | `nftables` (`table inet monolith`) |
| **Active Socket Kill** | `SetTcpEntry` (`MIB_TCP_STATE_DELETE_TCB`) | `pfctl -k` state kill | Netfilter drop + DNS flush |
| **Browser Takeover (`:443`)** | Local Root CA in `LocalMachine\Root` + Firefox policy | Local Root CA in `System.keychain` | System CA store + Chromium NSS DB |
| **System Service & Hardening** | `NT AUTHORITY\SYSTEM` service + hardened DACL (`sc stop` denied) | `launchd` LaunchDaemon (`KeepAlive` + `chflags uchg`) | `systemd` service (`Restart=always` + `chattr +i`) |
| **State Protection** | `C:\ProgramData\Monolith` (`SYSTEM` ACL) | `/var/lib/monolith` (`0600 root`) | `/var/lib/monolith` (`0600 root`) |

1. **Full Browser Tab Takeover:** Blocked domains resolve to loopback (`127.0.0.1` / `::1`) and load Monolith directly over HTTPS (`:443`) with zero certificate warnings. Solving the puzzle lifts the block and reloads the tab straight into the real site for 10, 20, or 30 minutes depending on the mode you solved.
2. **Adaptive Puzzle Engine & Hint Coach:**
   - **Adaptive Rank:** Classic climbs gradually across Tiers I–III (Foundations → Focused → Sharp) so it never ambushes you with Diabolical traps. Solving cleanly climbs your rank (`+1` on Classic, `+2` on Stretch toward Tier IV Diabolical), while using hints lowers your rank so difficulty adapts down as well as up.
   - **Killer Sudoku:** Contiguous sum cages (no repeated digits per cage) verified for uniqueness, targeting 0–4 given clues, worth **30 min** of access.
   - **Hint Coach:** Teaches the exact human solving technique for the next step (never a raw answer dump).
   - **Server-side verification:** Solutions are never sent to the browser.
3. **Time Banking:** Earned minutes are banked automatically when you close the tab, go idle, sleep your machine, or click **Pause & bank**—so your effort is never wasted in the background. Next time you open a blocked site, click **Use banked time** to resume immediately without solving another puzzle.

---

## Security, `--no-ca` Mode & Recovery

Monolith never phones home, contains zero telemetry, and generates its local Root CA uniquely per device (locked to `SYSTEM` / `root` only) purely to serve the Sudoku UI on loopback `:443`. Progress on half-solved puzzles is persisted server-side so switching tabs, domains, or browsers never loses your work.

- **Don't want a local Root CA installed?** Use **`--no-ca` (block-only) mode**:
  - Windows: `$env:MONOLITH_NO_CA='1'; irm https://raw.githubusercontent.com/bx0-val/monolith/main/install.ps1 | iex`
  - macOS / Linux: `curl -fsSL https://raw.githubusercontent.com/bx0-val/monolith/main/install.sh | sudo MONOLITH_NO_CA=1 sh`
- **Full threat model & emergency OS recovery instructions:** See [SECURITY.md](SECURITY.md).

---

## Clean Uninstall

Open any blocked site (or `http://127.0.0.1:47391`), click **Turn off**, and solve the Final Gate Sudoku. Monolith cleanly removes all OS firewall rules, restores `hosts`, deletes its local Root CA, and uninstalls its background service.

---

## License

MIT. See [LICENSE](LICENSE).
