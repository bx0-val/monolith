<p align="center">
  <img src="assets/hero.png" alt="Monolith — Earn your dopamine" width="100%" />
</p>

# Monolith

**A cross-platform, system-wide focus enforcer for Windows, macOS, and Linux that takes over distracting sites with a Diabolical Sudoku. No skip. No hints.**

Want 15 minutes on Instagram or X? Solve a Tier-V Classic Sudoku or a 0-clue Killer Sudoku. Want to remove a site or turn Monolith off? Solve another one.

---

## The Ratchet Principle

Most site blockers fail for one reason: if they are easy to set up, they are just as easy to disable when your willpower drops at 11 PM.

Monolith splits the friction in two:

- **Zero friction to lock:** One-line install on Windows, macOS, or Linux. Adding any domain (`reddit.com`, `tiktok.com`, `youtube.com`) in the **Sites** tab takes effect immediately.
- **Diabolical friction to unlock or remove:** Unlocking access for 15 minutes, removing a site from the list, or disabling Monolith all require solving a unique, server-verified Diabolical Sudoku. Closing the browser preserves your puzzle. There is no skip button.

---

## Install

### Windows (10 / 11)
```powershell
irm https://raw.githubusercontent.com/bx0-val/monolith/main/install.ps1 | iex
```
Or download `monolith.exe` from [GitHub Releases](https://github.com/bx0-val/monolith/releases/latest) and double-click it.

### macOS (Apple Silicon & Intel) & Linux (x86_64)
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

Monolith compiles to a single native Rust executable (`~1.2 MB`) and enforces at the OS kernel level on every platform:

| Layer | Windows | macOS | Linux |
|---|---|---|---|
| **Kernel Packet Filter** | WFP (`tcpip.sys` / BFE, `0xFFFF` sublayer) | PF kernel anchor (`com.monolith`) | `nftables` (`table inet monolith`) |
| **Active Socket Kill** | `SetTcpEntry` (`MIB_TCP_STATE_DELETE_TCB`) | `pfctl -k` state kill | Netfilter drop + DNS flush |
| **Browser Takeover (`:443`)** | Local Root CA in `LocalMachine\Root` + Firefox policy | Local Root CA in `System.keychain` | System CA store + Chromium NSS DB |
| **Root Daemon & Hardening** | `NT AUTHORITY\SYSTEM` service + hardened DACL (`sc stop` denied) | `launchd` LaunchDaemon (`KeepAlive` + `chflags uchg`) | `systemd` service (`Restart=always` + `chattr +i`) |
| **State Protection** | `C:\ProgramData\Monolith` (`SYSTEM` ACL) | `/var/lib/monolith` (`0600 root`) | `/var/lib/monolith` (`0600 root`) |

1. **Full Browser Tab Takeover:** Blocked domains resolve to loopback (`127.0.0.1` / `::1`) and load Monolith directly over HTTPS (`:443`) with zero certificate warnings. Solving the puzzle lifts the block and reloads the tab straight into the real site for 15 minutes.
2. **Diabolical Puzzle Engine:**
   - **Classic Diabolical:** Bitmask-verified unique solution graded by a human-logic solver; puzzles solvable by singles alone are rejected.
   - **Killer Sudoku:** Contiguous cages (no repeated digits per cage) verified for uniqueness, targeting 0–4 given clues.
   - **Server-side verification:** Solutions are never sent to the browser.

---

## Security, `--no-ca` Mode & Recovery

Monolith never phones home, contains zero telemetry, and generates its local Root CA uniquely per device (locked to `SYSTEM` / `root` only) purely to serve the Sudoku UI on loopback `:443`. Progress on half-solved puzzles is persisted server-side so switching tabs, domains, or browsers never loses your work.

- **Don't want a local Root CA installed?** Use **`--no-ca` (block-only) mode**:
  - Windows: `$env:MONOLITH_NO_CA='1'; irm https://raw.githubusercontent.com/bx0-val/monolith/main/install.ps1 | iex`
  - macOS / Linux: `curl -fsSL https://raw.githubusercontent.com/bx0-val/monolith/main/install.sh | sudo MONOLITH_NO_CA=1 sh`
- **Full threat model & emergency OS recovery instructions:** See [SECURITY.md](SECURITY.md).

---

## Clean Uninstall

Open any blocked site (or `http://127.0.0.1:47391`), click **Turn off**, and solve the Final Gate Sudoku. Monolith cleanly removes all kernel firewall rules, restores `hosts`, deletes its local Root CA, and uninstalls its background service.

---

## License

MIT. See [LICENSE](LICENSE).
