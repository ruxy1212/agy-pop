# agy-pop

**agy-pop** is a lightweight, persistent Tauri desktop overlay for [Antigravity (`agy`)](https://antigravity.google) sessions. It surfaces sticky, always-on-top, overlapping popup cards for command approvals, file edits, interactive questions, and completed turns—without stealing keyboard focus from your editor or terminal.

https://github.com/user-attachments/assets/d1bfd045-35f3-4c7f-818a-54687538937a

## How It Works

```text
agy → PreToolUse / Stop hooks (agy-pop-hook) ⇄ localhost IPC ⇄ Tauri app (agy-pop)
```

- **Approve:** One-shot approval (`auto_approve`) for the current request only—never creates a persistent "always allow" rule, and still respects your explicit `permissions.deny` rules.
- **Open Terminal:** Focuses the originating VS Code or standalone terminal window (when positively identified) and hands the request back to Antigravity's normal prompt (`force_ask`), or jumps straight back to the terminal after a turn finishes.
- **Later / Dismiss:** Dismisses the popup without stealing focus and leaves the request at Antigravity's normal terminal prompt (`force_ask`).
- **Turn Finished:** Displays a distinct completion card with the final assistant response (falling back to your prompt) when `agy` finishes a turn (`Stop` with `fullyIdle: true`).

## Key Features

- **Non-focus-stealing overlay:** Appears at the bottom-right of your screen without interrupting typing.
- **Smart foreground skip:** If the originating terminal or VS Code window is already active in the foreground, approvals and turn-finished notifications pass straight through without popping up a card.
- **Interactive question alerts (`ask_question`):** Surfaces **Open terminal** and **Dismiss** cards when `agy` prompts you with a multiple-choice question.
- **Completion summaries & terminal jump:** **Turn Finished** cards preview the latest LLM output with a slim scrollable view and an **Open terminal** button.
- **Sticky overlapping deck:** Concurrent `agy` sessions stack cleanly and expand on hover.
- **Accidental-click protection:** `Approve` has a brief `600ms` cooldown when a card first arrives.
- **Sound & theme toggles:** Bottom-left round controls let you mute/unmute arrival chimes and cycle through 9 dark card background colors (`#272E3C`, `#1C1C1E`, `#2C2C2E`, `#000000`, `#16222E`, `#14261C`, `#2A1730`, `#2E1D14`, `#0F2529`).
- **System tray pause/resume:** Temporarily pause popups from the tray icon without uninstalling hooks.
- **Fail-safe & private:** Localhost IPC is restricted to a per-session token in `%LOCALAPPDATA%\agy-pop\ipc.json`. If `agy-pop` is closed, paused, or times out, pending requests safely fall back to Antigravity's terminal prompt—never silently approving.
- **Headless-safe:** `agy -p` / `--print` sessions are detected and never held.

## Installation

### Option 1: Download the Installer (Recommended)

No Rust, Node.js, or terminal setup required.

1. Download the latest Windows installer (`agy-pop_*_x64-setup.exe`) from the **[GitHub Releases page](https://github.com/ruxy1212/agy-pop/releases)**.
2. Double-click the installer to install `agy-pop`. *(If Windows SmartScreen appears, click **More info → Run anyway**.)*
3. Launch **agy-pop**. It will run in the system tray and automatically register its Antigravity hook in `~/.gemini/config/hooks.json`.

You can pause popups or uninstall the hook anytime directly from the **agy-pop** system tray icon.

---

### Option 2: Build & Run from Source Code (Developers)

#### Prerequisites
- [Rust](https://www.rust-lang.org/) toolchain
- [Node.js](https://nodejs.org/) + [pnpm](https://pnpm.io/)
- Antigravity CLI (`agy`)

#### Run in Development
```powershell
pnpm install
cargo build --manifest-path src-tauri\Cargo.toml --bin agy-pop-hook
.\src-tauri\target\debug\agy-pop-hook.exe install
pnpm tauri dev
```

#### Build a Standalone Release Locally
```powershell
pnpm tauri build
cargo build --release --manifest-path src-tauri\Cargo.toml --bin agy-pop-hook

New-Item -ItemType Directory -Force "$env:LOCALAPPDATA\Programs\agy-pop"
Copy-Item .\src-tauri\target\release\agy-pop.exe "$env:LOCALAPPDATA\Programs\agy-pop\"
Copy-Item .\src-tauri\target\release\agy-pop-hook.exe "$env:LOCALAPPDATA\Programs\agy-pop\"
& "$env:LOCALAPPDATA\Programs\agy-pop\agy-pop-hook.exe" install
```

Launch `%LOCALAPPDATA%\Programs\agy-pop\agy-pop.exe` (optionally add a shortcut to `shell:startup`). To uninstall hooks at any time:
```powershell
& "$env:LOCALAPPDATA\Programs\agy-pop\agy-pop-hook.exe" uninstall
```

## macOS (Experimental)

Experimental universal macOS builds (`agy-pop_*_universal.dmg`, Apple Silicon & Intel, macOS 13+) are built alongside Windows releases when available. They are **unsigned and untested on real Mac hardware**.

- **First launch (Gatekeeper):** Because the `.dmg` is not notarized by Apple, macOS will block it on first open. Go to **System Settings → Privacy & Security → Open Anyway**, or run:
  ```bash
  xattr -cr /Applications/agy-pop.app
  ```
- **What works:**
  - Menu bar icon (no Dock icon), pause/resume, install/uninstall hooks, quit
  - Localhost IPC server and hook registration in `~/.gemini/config/hooks.json`
  - Sticky overlapping popup cards, Markdown rendering, Approve / Later / Dismiss, sound chime, and background theme switcher
- **What's still left out on macOS:**
  - **Click-through transparent areas:** the full `440×640` overlay region still intercepts clicks/hovers underneath (Win32 `SetWindowRgn` is Windows-only).
  - **Open terminal & smart foreground skip:** macOS window enumeration, foreground detection, and terminal targeting are not yet implemented.
  - **Headless `agy -p` / `--print` detection:** process-chain and command-line inspection is currently Windows-only.
  - **Full-screen Spaces & native template tray icon:** floating over macOS full-screen apps and monochrome menu bar template icons are not yet configured.
  - **Code signing & notarization:** requires an Apple Developer account.

*(If you test the macOS build, please open an issue with your macOS version, chip, and whether `agy-pop-hook` was bundled inside `/Applications/agy-pop.app/Contents/MacOS/`.)*

## Future & Roadmap

- **Full macOS & Linux parity:** native macOS click-through (`set_ignore_cursor_events`), window targeting/foreground detection, headless detection, and Linux (Wayland/X11) support.
- **Exact multi-window targeting:** Optional lightweight VS Code extension to register individual window IDs when multiple windows share the same workspace name.
- **Richer diffs & customization:** Inline syntax-highlighted diffs for `edit_file`, configurable card placement, and custom notification sounds.
- **Direct `ask_question` replies:** Answer multiple-choice prompts directly from the popup if Antigravity hooks add structured response support.

## Contributing

Issues and pull requests are welcome!
- Found a bug or an `agy` edge case? Open an issue with your `agy --version` and OS details.
- Want to add a feature or platform support? Fork the repo, run `cargo test --manifest-path src-tauri\Cargo.toml` and `pnpm build`, and open a PR.

## License

Licensed under the [GNU General Public License v3.0 (GPL-3.0)](LICENSE).
