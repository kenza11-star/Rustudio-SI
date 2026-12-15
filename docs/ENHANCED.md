# RuStudio Enhanced for Android

Unofficial derivative of [rustudio-org/rustudio](https://github.com/rustudio-org/rustudio/tree/bf65533fee50b2aa4f6a172b92237b16b1100588), version 0.11.2. Modified on 14 December 2026 for the Rustudio-Enhanced project. The upstream authors' [credits](../CREDITS.md), [GPL-3.0-only license](../LICENSE) and vendored notices remain in this source tree.

## Opening and using the editor

The Android application ID is `io.github.kenza11star.rustudioenhanced`. It installs alongside the official app and uses a separate private data directory. Export your place from the original app, open the copy in Enhanced and sign in again if required. The project formats, existing toolbar, Explorer, Properties, plugins, live collaboration protocol and editor layout are unchanged. The Android updater looks for the Enhanced release manifest. The official app's signing key cannot update this package.

1. Open **MCP → General** and enable MCP. Review **Permissions** first. Live Team Create writes are disabled by default. The local endpoint and upstream OAuth relay still work through their original controls.
2. For minimized work, tap **Start background work** while the editor is visible. Allow notifications. Confirm that the panel says **Service active** and that the notification is visible. Stop through the notification or the General page. This is a session choice. There is no boot receiver, automatic restart, battery exemption or wake lock.
3. For the existing gateway, expand **Permanent MCP gateway**, enter the existing private connect code, keep bearer authentication enabled, then select **Enable permanent URL**. Use **Copy permanent MCP URL**. A copied URL is not a connection test. The worker reports allocation and registration separately. Wait for registration before connecting.
4. Open **MCP → Activity** for the AI Control Center. **Pause** holds new calls. **Resume** releases eligible queued calls. **Take Over** declines waiting calls, stops spectating and blocks new calls. **Stop MCP** turns off the transports. A started upload, Luau evaluation or other side effect may finish. Check project state before resubmitting any interrupted write.
5. **Spectate selections and edits** opts into selection changes. **Follow camera** frames a resolved scene part. A cursor marks the target of an actual successful object call for three seconds. It never interpolates a path. Move, Rotate and Scale use viewport handle projection and observed CFrame or size differences. Script changes use the existing buffer synchronization, open the actual tab and show the first differing line. No synthetic keystrokes are generated.
6. Expand an activity row for arguments, results and available before/after values. **Replay activity** scrubs the in-memory records without executing anything. **Undo AI** is only available for a single supported edit at the unchanged top of the current undo stack, outside Play and live Team Create. Scripts and arbitrary Luau are excluded.

The additional tools are `get_selection`, `set_selection`, `clear_selection`, `set_part_position`, `set_part_orientation` and `set_part_size`. The selection setter resolves the entire list before changing it. Transform calls use the editor’s undo stack, world coordinates and native YXZ orientation in degrees. The server catalog is based on official upstream. Third-party mobile forks can expose additional custom tools that this build does not implement.

## Network trust

The permanent route is `https://rustudio-seven.vercel.app/api/mcp/<private-code>`. The app sends the code, a provider HTTPS endpoint and a separate random bearer credential to the existing `/api/register` endpoint. The gateway and LocalTunnel are trusted intermediaries. LocalTunnel terminates HTTPS and uses a **plaintext reverse TCP connection** to the device. Use only on a trusted network and keep the URL secret. The permanent route is off by default. Use the upstream TLS WebSocket relay when that transport risk is unacceptable. No code, personal URL or signing material is built in. The private settings file uses the app sandbox and Android backup is disabled.

The reverse socket only serves the MCP handler. It accepts its own short-lived bearer token even when the local server has a different token. Reconnection uses capped exponential backoff. Closing the socket leaves a stale remote mapping until replacement or expiry, avoiding deletion of a newer session on another device. Only one editor should use a given code at a time. Do not connect two devices with the same code.

## Safety and limits

- Jobs still run on the editor thread. The scheduler limits queued, confirmation and pending calls to 32 combined, queued payloads to 16 MiB, asynchronous operations to eight, and asynchronous writers to one. Up to four calls start per tick within a cooperative four-millisecond dispatch budget. A single synchronous tool can exceed that budget. Existing tools keep their individual timeout and transaction semantics.
- Queued work expires after 90 seconds. Confirmation retains the upstream two-minute timeout. Write approval is rechecked against document identity, place revision, Team Create state and current permissions at execution. A later conflicting edit can require a fresh request. Changes from outside MCP still use the editor's existing collaboration and undo rules.
- Android keeps an atomic operation journal in private storage. After termination, outstanding entries open paused for review. Mutation payloads are never saved or replayed. For supported saved reads, **Inspect current state locally** is available only for a matching file path or cloud place ID with read permission. The old network request cannot be reattached. Review the current state and dismiss the records before resuming. Unsaved projects have no durable identity.
- Auto-Recovery uses the existing suspend flush and background snapshot worker. Dirty local MCP changes shorten the next checkpoint delay. Two preceding revisions are kept as hard links on supported storage and appear under **File → Open Auto Saves**. The normal recovery prompt handles the active version. Checkpoints cannot guarantee recovery of changes after the last finished snapshot. Live Team Create and drafts keep the upstream server and draft storage paths.
- While suspended, the existing winit loop skips surface draws. A running foreground service permits only the data tools listed in [policy.rs](../src/mcp/policy.rs). Screenshot, input, arbitrary Luau, UI and place-loading calls need a visible editor. Foreground services do not guarantee CPU time, network access or protection from process death. Android special-use services require a suitable declaration and may be subject to store review.
- The timeline holds 200 calls. Object details are limited to the first eight resolved direct targets and a bounded property sample. Opaque scripts, plugin activity, batch operations and nested edits do not produce inferred cursor events. Local MCP sessions get a short hashed ID. The upstream relay only supplies a client label on requests, so same-name clients can share a color. CPU is measured per core, RAM uses platform memory statistics and MCP latency is admission to result including approvals. Network transit is excluded. No speed or battery savings have been benchmarked.

## Build and signing

The Rust workspace uses eframe and egui 0.36.2, vendored winit 0.30.13, wgpu 30.0.1, mlua 0.12.2 with Luau, Rapier 0.36.1, android-activity 0.6.1, tungstenite 0.30.0 and ureq 3.5.0. The lockfile and dependencies are unchanged. The Android cdylib starts through NativeActivity. The shell build uses the NDK linker, javac, D8, aapt2, zipalign and apksigner directly.

Use stable Rust, the aarch64-linux-android target, JDK 17, SDK platform 35, build tools 35 and NDK r27c. Set ANDROID_SDK_ROOT and ANDROID_NDK_HOME when outside the default locations.

```sh
rustup target add aarch64-linux-android
tools/android/build-apk.sh --arm64
tools/android/verify-apk.sh target/android/rustudio-0.11.2-arm64-v8a.apk arm64-v8a
cargo test --locked -p rustudio --lib -- mcp:: autosave:: native_loop::
node --test scripts/mcp-relay.test.mjs scripts/mcp-split.test.mjs
```

The Node tests need Node 22 or newer and HAProxy. Linux Rust tests require the ALSA and udev development packages. The manual **Android APK** workflow supports ARM64, ARMv7, x86_64 and ARM64 + x86_64. Preview builds generate a debug key when needed. Debug installations may require an export and uninstall before installing a build signed with another key. Never uninstall before exporting private projects.

Publishing requires main, passing Android and regression jobs, and repository secrets `ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASS`, `ANDROID_KEY_ALIAS` and `ANDROID_KEY_PASS`. Use one securely backed-up keystore for all production updates. The publish job attaches the APK, exact Git source archive, update manifest and SHA-256 sums. The manifest covers the chosen ABI, so prefer universal for both supported 64-bit architectures.

## Device acceptance checks

On a spare copy, check the original editing tools, open/save, undo, scripts and Team Create. Deny notifications and confirm background work stays off. Grant permission and minimize. Check a real tree read and a simple local edit over MCP, then confirm a screenshot is refused. Switch networks, verify reconnect, resume and inspect the actual selection and undo stack. Pause a write, modify its target manually, then verify stale work fails. Stop the service and confirm processing stops while hidden. Terminate the process on a disposable project and check the recovery prompt, older versions and the interrupted queue before allowing new work.

## Editor V2 candidate

- On supported landscape displays, the MCP window opens as a movable floating panel instead of covering the viewport. Portrait and very short displays retain the existing layout. The existing footer and permissions are preserved.
- HTTP editor reply waits now check transport shutdown at bounded intervals. Stopping a transport releases waiting workers; it does not cancel an already dispatched mutation or guarantee its outcome. The permanent gateway closes a newly allocated socket if stopped during registration.
- Regression coverage checks landscape panel width, completed replies, stopped transports and timeout reporting. Device acceptance: drag the MCP title bar, verify Copy URL and Done, confirm joystick/viewport gestures outside the panel, and stop MCP during a pending call on a disposable project. This change does not modify the endpoint, authentication, project formats, renderer, or physics.

### Recovery and Android workspace follow-up

- Android requests either landscape orientation. System multi-window or compatibility policies can override orientation.
- AI Control Center displays recently seen client names and their most recent unfinished tool call, plus the actual transient Auto-Recovery status. It does not infer a model or platform from an unidentified client.
- Reject new remote calls while interrupted journal records or errors remain unresolved. Local recovery review remains available.
- Failed Auto-Recovery worker starts or writes retain a pending checkpoint for retry, and historical recovery entries clear the prompt without becoming writable history slots.
- Regression tests added for recovery admission and history adoption; Android device validation and native CI required before release.

### AI Control Cursor

MCP → Activity → AI Control Cursor enables a paint-only viewport overlay, independent of Spectate and Follow camera. Each resolved client target receives a colored cursor with its client name and real MCP tool name. Consecutive resolved parts from the same client interpolate for 300 ms between their projected positions; this is a visualization of observed calls, not a remote mouse trajectory. Targets remain visible for up to five seconds. The overlay does not select instances or move the camera unless the separate Spectate option is enabled. Opaque calls without a resolved target remain in the activity list; no fake positions are generated. Script edits with an identified first changed line retain the script marker. Take Over hides the cursor and transport shutdown clears markers. The toggle is per editor session and defaults off. Native regression tests cover interpolation endpoints and independent toggle state. Device testing remains required.

### Custom gateway and update signing

The default origin is the verified project domain https://rustudio-seven.vercel.app. Older settings without a gateway_origin field inherit that value. To use another compatible gateway, disable the gateway in MCP Settings, edit its HTTPS origin, then enable it again. Keep the existing private code to retain the exact permanent URL when using the same origin. No private codes or tokens are embedded in the APK. This setting expects the RuStudio gateway registration protocol, not an arbitrary third-party MCP endpoint.

Normal manual Android builds default to stable_signing=true and require the four existing signing secrets. Missing signing credentials fail the build instead of silently substituting a debug key. The application ID is unchanged; stable builds use the monotonic workflow run number. In-place installation requires the same original signing certificate (or valid signing lineage) and an acceptable version code. An ephemeral debug key from an older hosted runner cannot be reconstructed from an APK. If the installed certificate differs, preserve/export projects before any one-time migration. Publish remains main-only; no secret values are committed.

### No manual connect code

On Android, fresh settings default to the personal Vercel gateway. An existing valid private connection identity is reused. Otherwise a random identity is created locally and persisted before registration. The Settings panel has no manual connect-code field; copy the complete private MCP URL once, keep it confidential, and reuse it across tunnel reconnects and compatible APK updates. Existing explicit gateway-off settings are respected. Clearing application data/uninstalling may erase the identity. The master MCP switch and tool-group permissions still apply. Custom origins remain opt-in; the underlying gateway continues to use a private routing identity rather than a publicly writable anonymous endpoint.
