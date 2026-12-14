## Clean-room plan for the Tauri app

**One important limit:** nothing in the referenced repo verifies behavior on `agy` 1.5.28. The plan below is deliberately gated on testing your installed version; it does not treat 1.5.18 behavior as confirmed for you.

### 0. Verify the 1.5.28 contract before designing around it

Record `agy --version`. In a throwaway project, register a minimal hook that captures input and output, then run real sessions and verify:

- Whether project-level hooks run in your normal interactive terminal and VS Code sessions.
- The exact payload fields for `run_command`, file writes/edits, and `Stop`; identify session, working directory, command, file paths, and any process/window identifiers.
- Whether `auto_approve` does what you want for a single request—the screenshot’s option 1, **“Yes, run command”**—and does not select either persistent “always allow” option. The hook returns a policy decision; it does not press `1` in the terminal UI.
- Whether that decision still respects explicit deny rules.
- Whether `force_ask` hands the request to the normal terminal prompt, including when a prompt would otherwise be cached or a deny rule applies.
- What happens when the hook times out, the app is unavailable, the terminal closes, or two requests arrive at once.
- Whether `agy -p` can be detected reliably enough to avoid holding requests that have no interactive user.
- Whether the hook can identify the exact originating VS Code window or standalone terminal.

**Gate:** do not implement approval or window switching until the `auto_approve`, `force_ask`, deny-rule, and multi-window results are recorded for 1.5.28. The available docs describe decisions such as `auto_approve` and `force_ask`, but that is not proof of their exact behavior in your setup. ([Antigravity hooks docs](https://antigravity.google/docs/hooks))

### 1. Keep the scope to three event types

Use hooks for:

- **Command approval:** intercept `run_command` before execution.
- **File approval:** intercept the specific write/edit tools you choose. Do not assume file approvals will appear automatically; verify their tool names and gate them explicitly if needed.
- **Turn finished:** use `Stop` for a completion notification. This is a notification, not a held request. Verify which stop events mean the turn is truly finished, rather than cancelled or still running background work.

### 2. Define the decisions precisely

- **Approve:** return the verified one-shot decision corresponding to screenshot option 1. Never choose a persistent permission option.
- **Open terminal:** focus the requesting terminal/window, then release the request to Antigravity’s normal prompt.
- **Later / Dismiss:** dismiss the app card and release the request to the normal prompt **without** focusing the terminal. Do not return `deny`; that would cancel/block the command rather than leave it for you.
- **App unavailable, connection lost, or hold timeout:** hand the request back to the terminal prompt rather than silently approving it. Verify the exact fallback outcome on 1.5.28.
- **Headless session:** don’t hold it for a desktop response.

### 3. Build the hook-to-app boundary

Keep the hook short-lived and the Tauri app persistent. Have the hook send a request ID, event type, full command or file context, working directory, and available session/process metadata over a local IPC channel. The app should acknowledge receipt; each request must receive at most one decision. Add a watchdog comfortably inside Antigravity’s configured hook timeout.

Store no approval history. If the app or IPC fails, the hook must still finish predictably and hand the request back to Antigravity. Do not truncate command text in the data sent to the app; the UI may scroll or expand it.

### 4. Build the popup and focus behavior

Use an always-on-top Tauri window that **doesn’t steal focus on arrival**, with cards that can overlap visually and remain visible while you work. Each approval card should show the action, full command or relevant file paths/change context, and the originating session when known. A completion card should be distinct from an approval card.

Treat exact window selection as a separate, OS-specific feature—not something `code -r <cwd>` is assumed to solve. If the spike cannot distinguish multiple VS Code windows, a VS Code extension that registers its windows with the app may be necessary. Test standalone terminals separately; reliable cross-terminal focus may not be available without OS-specific integration.

### 5. Install, uninstall, and accept

Install only your app’s named hook group, preserve other configuration, refuse invalid JSON, and make uninstall remove only your group. Test against the 1.5.28 behaviors above, including two simultaneous sessions, approval, dismissal without focus, opening the correct window, app shutdown mid-request, file approval, completion notification, deny rules, and headless mode.

**The two release blockers are verified 1.5.28 decision behavior and exact-window focus.** If the latter cannot be proven for your terminal/editor combination, expose “Open terminal” only where the originating window is positively identified; don’t present a best-effort guess as reliable focus.


