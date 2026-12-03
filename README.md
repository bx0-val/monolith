<p align="center">
  <img src="assets/hero.png" alt="Monolith — Earn your dopamine" width="100%" />
</p>

# Monolith

**A system-wide Windows focus enforcer that takes over distracting sites with a Diabolical Sudoku. No skip. No hints.**

Want 15 minutes on Instagram or X? Solve a Tier-V Classic Sudoku or a 0-clue Killer Sudoku. Want to remove a site or turn Monolith off? Solve another one.

---

## The Ratchet Principle

Most site blockers fail for one reason: if they are easy to set up, they are just as easy to disable when your willpower drops at 11 PM.

Monolith splits the friction in two:

- **Zero friction to lock:** One-line install (or double-click `monolith.exe`). Adding any domain (`reddit.com`, `tiktok.com`, `youtube.com`) in the **Sites** tab takes effect immediately.
- **Diabolical friction to unlock or remove:** Unlocking access for 15 minutes, removing a site from the list, or disabling Monolith all require solving a unique, server-verified Diabolical Sudoku. Closing the browser preserves your puzzle. There is no skip button.

---

## Install (Windows 10 / 11)

### Option 1: One-line PowerShell
```powershell
irm https://raw.githubusercontent.com/bx0-val/monolith/main/install.ps1 | iex
```

### Option 2: Download binary
Download `monolith.exe` from [GitHub Releases](https://github.com/bx0-val/monolith/releases/latest) and double-click it. It will request elevation once, install the background service, and open the window.

### Option 3: Build from source
Requires Rust and Visual Studio C++ Build Tools:
```powershell
git clone https://github.com/bx0-val/monolith.git
cd monolith
cargo build --release
.\target\release\monolith.exe install
```

---

## How It Works

Monolith compiles to a single native Rust executable (`~1.2 MB`) and runs as a hardened `NT AUTHORITY\SYSTEM` Windows Service (`MonolithGuard`):

1. **Ring-0 Kernel Packet Blocking (WFP):** Registers a persistent provider and highest-priority sublayer (`0xFFFF`) in the Windows Filtering Platform (`tcpip.sys` / Base Filtering Engine) at `FWPM_LAYER_ALE_AUTH_CONNECT_V4` and `V6`. Outbound connections to blocked IPs are dropped in kernel mode across every browser and app, even with DNS-over-HTTPS enabled.
2. **Full Browser Tab Takeover:** Redirects blocked domains to loopback (`127.0.0.1` / `::1`) and serves the Monolith Sudoku directly over HTTPS (`:443`) using a locally generated Root CA trusted in Windows `LocalMachine\Root` (and Firefox enterprise roots). When you solve the puzzle, the tab automatically reloads into the real site.
3. **Instant Socket Severing:** When a 15-minute access window expires, Monolith re-engages WFP filters, flushes the Windows DNS cache (`DnsFlushResolverCache`), and terminates active TCP sockets (`SetTcpEntry` / `MIB_TCP_STATE_DELETE_TCB`) so lingering tabs stop immediately.
4. **Anti-Tamper Service Hardening:** The service DACL revokes `SERVICE_STOP`, `DELETE`, and `WRITE_DAC` from Administrators and Users (`sc stop MonolithGuard` returns `Access is denied`), configures automatic crash restart, and locks `C:\ProgramData\Monolith\state.json` to `SYSTEM` only. Solutions are never sent to the browser.
5. **Diabolical Puzzle Engine:**
   - **Classic Diabolical:** Bitmask-verified unique solution graded by a human-logic solver; puzzles solvable by singles alone are rejected.
   - **Killer Sudoku:** Contiguous cages (no repeated digits per cage) verified for uniqueness, targeting 0–4 given clues.

---

## Clean Uninstall

Open any blocked site (or launch **Monolith** from Start / PowerToys Run), click **Turn off**, and solve the Final Gate Sudoku. The `SYSTEM` service will cleanly:
- Delete all Ring-0 WFP filters, sublayer, and provider
- Restore `C:\Windows\System32\drivers\etc\hosts`
- Remove `Monolith Local CA` from `LocalMachine\Root`
- Unlock its service DACL and uninstall itself

---

## License

MIT. See [LICENSE](LICENSE).
