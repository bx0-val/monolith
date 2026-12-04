# Security & Threat Model

Monolith enforces focus at the operating system level so that disabling it in a moment of weakness is not a 2-second toggle. Because it uses privileged OS primitives, this document explains exactly what Monolith touches, why, and how to opt out of TLS interception or recover a machine.

---

## What Monolith Installs

When installed in default mode, Monolith configures:

1. **Privileged background system service** (`NT AUTHORITY\SYSTEM` on Windows, `root` `launchd` LaunchDaemon on macOS, `root` `systemd` service on Linux) with tamper hardening so casual stop commands fail.
2. **OS firewall rules** (Windows Filtering Platform (WFP) rules via the Base Filtering Engine / macOS PF anchor `com.monolith` / Linux `nftables` `table inet monolith`) blocking outbound traffic to resolved IPs of locked sites.
3. **System `hosts` entries** delimited by `# === BEGIN MONOLITH GUARD ===` / `# === END MONOLITH GUARD ===`.
4. **Local per-machine Root CA (`Monolith Local CA`)** — *optional, disabled with `--no-ca`*. Generated uniquely on your device at install time, used solely to serve the Monolith Sudoku UI over loopback HTTPS (`127.0.0.1:443` / `[::1]:443`) so blocked domains (e.g., `https://instagram.com`, `https://x.com`, or any site you add) become the Sudoku tab directly without certificate warnings.

---

## Local Root CA & Privacy Guarantees

- **Generated per device:** No private key is shipped in Monolith binaries or in this repository. Each installation generates its own fresh keypair locally.
- **Root-only key permissions:** `ca.key`, `server.key`, and `state.json` are restricted to `NT AUTHORITY\SYSTEM:F` (Windows) or `0600 root` (macOS/Linux).
- **Zero telemetry / zero remote access:** Monolith never phones home, never collects analytics, and never proxies or inspects your traffic to the internet. When a site is unlocked, your browser connects directly to the real site with its real TLS certificate. The only outbound packets Monolith ever sends are raw UDP DNS `A`/`AAAA` queries to `1.1.1.1` / `8.8.8.8` for domains in your blocked list.
- **Removed on uninstall:** Solving the **Turn off** Sudoku removes `Monolith Local CA` from the OS trust store and deletes the `tls/` directory.

### Prefer not to install a local Root CA?
Install in **`--no-ca` (block-only) mode**:
- **Windows:**
  ```powershell
  $env:MONOLITH_NO_CA='1'; irm https://raw.githubusercontent.com/bx0-val/monolith/main/install.ps1 | iex
  ```
- **macOS / Linux:**
  ```sh
  curl -fsSL https://raw.githubusercontent.com/bx0-val/monolith/main/install.sh | sudo MONOLITH_NO_CA=1 sh
  ```
In `--no-ca` mode, Monolith never creates or installs a CA certificate. Blocked sites are dropped via the OS firewall + `hosts` (`0.0.0.0`), and you solve puzzles at `http://127.0.0.1:47391` (or via the Start Menu shortcut).

---

## Emergency Recovery (Machine Owners)

The intended way to remove Monolith is to solve the **Turn off** Sudoku inside the app, which cleanly reverses every OS change.

If you are a machine owner or sysadmin who needs emergency removal without solving the puzzle:

- **Windows:** Boot into **Safe Mode** (the `MonolithGuard` service does not start in Safe Mode), run an elevated PowerShell to delete the service (`sc.exe delete MonolithGuard`), remove the CA (`certutil -delstore Root "Monolith Local CA"`), remove the `# === BEGIN MONOLITH GUARD ===` block from `C:\Windows\System32\drivers\etc\hosts`, and delete `C:\Program Files\Monolith` and `C:\ProgramData\Monolith`.
- **macOS:** From an admin terminal or macOS Recovery: `sudo chflags nouchg /Library/LaunchDaemons/com.monolith.guard.plist && sudo launchctl bootout system /Library/LaunchDaemons/com.monolith.guard.plist && sudo rm -f /Library/LaunchDaemons/com.monolith.guard.plist /etc/pf.anchors/com.monolith && sudo pfctl -a com.monolith -F all && sudo security delete-certificate -c "Monolith Local CA" /Library/Keychains/System.keychain`, then remove the Monolith block from `/etc/hosts`.
- **Linux:** From root or single-user mode: `sudo chattr -i /etc/systemd/system/monolith.service && sudo systemctl disable --now monolith.service && sudo rm -f /etc/systemd/system/monolith.service /usr/local/share/ca-certificates/monolith-ca.crt && sudo nft delete table inet monolith && sudo update-ca-certificates --fresh`, then remove the Monolith block from `/etc/hosts`.

---

## Reporting a Vulnerability

Please open a GitHub Security Advisory or issue at https://github.com/bx0-val/monolith/security.
