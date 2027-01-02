# Workspaces

RuStudio-SI opens on a landscape workspace launcher with two entries:

- **Roblox Studio**: the whole existing editor, unchanged.
- **Drawing Studio**: the layered paint engine in `src/drawing` (see DRAWING.md).

Exactly one workspace is active at a time. Roblox Studio is active by default.

## Where things are

| File | Role |
| --- | --- |
| `src/workspace.rs` | The router: `Workspace`, `Router`, the switch rules and `Router::authorize`. No MCP, no UI. |
| `src/workspace_ui.rs` | The launcher screen. |
| `src/drawing/` | Drawing Studio: engine, MCP tools (`api.rs`) and screen (`ui.rs`). |
| `src/mcp/workspace_gate.rs` | Meets the MCP scheduler: `Mcp::link()` (live status), `Editor::switch_workspace`. |
| `src/mcp/mod.rs` | `mcp_gate` calls `Router::authorize`; `mcp_run` removes the `workspace` argument before a handler sees it. |
| `src/app.rs` | The `workspaces` field, the startup hook, the frame hook. |
| `src/start_page.rs`, `src/start_page/mobile.rs` | A Workspaces button back to the launcher (shown only when the launcher is on). |

## MCP

There is still one MCP connection (the existing server, relay and gateway). The router
adds one check in `mcp_gate`, which `admit` runs when a call arrives and `pump` runs again
just before it executes:

- Tools named `draw_*` belong to `drawing_studio`; every other tool except `session_info`
  belongs to `roblox_studio`. While another workspace is active the call is rejected before
  any handler runs, and nothing is changed.
- A call may name `"workspace": "roblox_studio" | "drawing_studio"`. Naming a workspace
  that is not active, that the tool doesn't belong to, or one that doesn't exist is rejected.
  The argument is removed before the handler, so tools that refuse unknown fields still work.
- `session_info` always answers and reports `workspace.active`.
- Switching away from Roblox Studio rejects the calls already queued or waiting for approval.

A switch is refused (and the reason shown on the launcher) while Play is running, a place
is loading, or an MCP write is in flight. The open place stays in memory when you leave
Roblox Studio.

## When the launcher shows

On Android: at startup when nothing else is opening (not in the test loop), and from the
Start Page's Workspaces button. Elsewhere: only with `RUSTUDIO_WORKSPACES=1`. Without it the
router still gates MCP calls, but Roblox Studio is the only reachable workspace.

The active workspace is not saved between runs; every run starts on Roblox Studio.

The drawing is. It stays in memory while another workspace is active, is written to the
autosave folder when the Drawing workspace is left, and is restored on the next run
(DRAWING.md, "Autosave"). Switching workspaces is up to the person; no tool switches it.

## Tests

`cargo test workspace` runs the router tests (`src/workspace.rs`) and the scheduler tests
(`src/mcp/workspace_gate.rs`): rejection while inactive, the same calls working again after
switching back, queued and awaiting-approval calls, the `workspace` argument, and the
blockers.

## Motion X

A third workspace, `motion_x`, for editing video. In the Android app it opens the Concat
editor (`tools/android/concat/`); agents drive it with the `motion_concat` tool, which sends
one Concat API request. Desktop builds have no video editor. The person switches to it from
the launcher, like the others.
