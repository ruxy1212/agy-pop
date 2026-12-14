## Scope

A Tauri desktop app for Antigravity (`agy`) sessions that shows sticky, overlapping cards for command approvals, file approvals, and completed turns.

Approval cards show enough context to identify the request and offer:

- **Approve:** approve this request once—the screenshot’s option 1, “Yes, run command.”
- **Open terminal:** focus the requesting terminal/window and leave the request for Antigravity’s normal prompt.
- **Cancel:** dismiss the card without focusing the terminal; leave the request for Antigravity’s normal prompt, so you can attend to it manually later.

Here, “Cancel” cancels **the popup**, not the command. The hook must hand the request back to Antigravity; it must not deny it.

## Architecture

```text
agy → PreToolUse / Stop hooks ⇄ local IPC ⇄ Tauri app
```

The hook is short-lived; the app stays running. `PreToolUse` is where the notifier repo says it intercepts tool calls before execution; `Stop` is its source for completion events ([README: hooks](/.references/README.md#how-it-hooks-into-antigravity), [`src/hook.rs`](/.references/hook.rs)). This is the mechanism to test on your `agy` 1.5.28—not evidence that its behavior is already verified for that version.

## Phase 0: Verify the 1.5.28 contract

Record `agy --version` and test hooks in a throwaway project before building the approval flow. The repo’s fixtures are useful examples of the *1.5.18* payload shape, including `conversationId`, `cwd`, `toolCall.name`, and `toolCall.args` ([command fixture](/.references/pre_tool_use_run_command.json), [file fixture](/.references/pre_tool_use_write_file.json), [Stop fixture](/.references/stop.json)). Capture fresh payloads from your own setup; don’t assume the fixtures match 1.5.28.

Verify these points:

| # | Question to settle on 1.5.28 | Why it matters |
|---|---|---|
| 1 | Does `auto_approve` approve only the current request, equivalent to option 1—not either “always allow” choice? | Defines the Approve button |
| 2 | Does it still honor explicit deny rules? | Prevents the button overriding a configured restriction |
| 3 | Does `force_ask` return the held call to the normal terminal prompt? | Defines both Open terminal and Cancel |
| 4 | Do command and file-tool hooks fire in your CLI, VS Code, and standalone-terminal sessions? What are the exact tool names and payload fields? | Determines event coverage and card context |
| 5 | Does the payload or process ancestry identify the exact originating VS Code window or terminal? | Determines whether Open terminal can reliably target it |
| 6 | What happens when the app is unavailable, the hook times out, the terminal closes, or two approvals arrive at once? | Prevents lost or stuck requests |
| 7 | Can you detect `agy -p` reliably? | Avoids holding approvals for headless sessions |

Don’t implement approval until questions 1–3 are answered. Don’t promise exact-window switching until question 5 is answered for the terminals and operating systems you use.

## Phase 1: Decision contract

- **Approve** returns the verified one-shot decision for the request. The app must not choose a persistent permission option.
- **Open terminal** focuses the matching terminal/window, then returns `force_ask` to show the normal Antigravity prompt.
- **Cancel** hides the card without focusing anything, then returns `force_ask` to show the normal prompt. It does **not** return `deny`.
- **App unavailable, disconnect, or hold timeout** returns the verified safe handoff to the normal prompt; never silently approve.
- **Headless session** is not held for a desktop response.
- **Completion card dismissed** is simply hidden; there’s no pending tool request to release.

The hook returns a decision to Antigravity; it does not literally send the `1` keystroke shown in the screenshot. The spike must establish that the hook’s one-shot approval has the same intended effect.

## Phase 2: Hook

- Intercept `run_command` and the verified file write/edit tools. Do not intercept read-only tools or unrelated requests.
- Send a request ID, session ID, working directory, full command or file context, and all available origin/process metadata to the app. The repo’s [`src/payload.rs`](/.references/payload.rs) and fixtures show useful fields and candidate tool names, but they are based on 1.5.18 and must be checked against your payloads.
- Hold each request until the user chooses Approve, Open terminal, or Cancel. Make decisions idempotent: a request receives at most one answer.
- Add a watchdog that answers before the configured hook timeout. If the app or IPC fails, hand the request back to Antigravity’s prompt.
- Detect headless execution before holding, using only a method verified on your setup.

## Phase 3: Tauri app

- Keep the app running independently of hook processes and receive requests over local IPC.
- Show a sticky, always-on-top card for each pending approval; cards may partially overlap. Don’t steal focus when a card appears.
- Show the full command, or the file path and useful change context, plus the session/project identity where available.
- Keep Approve disabled briefly after a card appears to reduce accidental activation.
- Remove or resolve a pending card when its hook connection ends. A dismissed card hands the request back; it must not leave the hook waiting.
- Show Stop notifications as completed-turn cards, separate from pending approvals. Only announce the Stop cases you verify mean the session is finished.

## Phase 4: Open terminal

Try to map each hook request to a specific window using the verified metadata. `cwd` and process ancestry may help identify a session, but do not assume they uniquely identify a VS Code window or terminal tab.

If the hook cannot identify the exact VS Code window, test a small VS Code extension that registers its windows with the app and associates them with sessions. Treat standalone terminals separately and validate each terminal/OS combination; don’t claim reliable targeting where it isn’t supported.

## Phase 5: Install and safety

- Install only your named hook group; preserve all other hooks and configuration.
- Refuse to modify invalid JSON; make a one-time backup; uninstall only your group.
- Use local IPC restricted to the current user, with permissions appropriate to the OS.
- On restart or app failure, pending hooks must hand requests back to Antigravity rather than approve or wait indefinitely.

The repo’s [`src/hookcfg.rs`](/.references/hookcfg.rs) is a useful **behavioral reference** for named hook groups, preserving other entries, backups, invalid-JSON refusal, and uninstall scope. Its timeout values and measured behavior are not automatically right for your build.

## Phase 6: Acceptance tests

1. Approve runs the current command once and does not create a persistent allow rule.
2. Open terminal focuses the correct window and shows Antigravity’s normal prompt.
3. Cancel hides the card, does not focus a window, and leaves the normal prompt for manual attention.
4. File approval shows the correct path/context and approves only the current request.
5. A Stop event shows a completion card, not an approval card.
6. Two sessions can show overlapping cards and receive independent decisions.
7. Killing or restarting the app mid-hold returns the request to Antigravity’s prompt.
8. Explicit deny rules remain effective after Approve.
9. Headless sessions are not held.

## Reference

Use the repo’s README, fixtures, and hook-configuration behavior as references for what to test. Its fixtures and source comments explicitly describe measurements on `agy` 1.5.18, not 1.5.28.
