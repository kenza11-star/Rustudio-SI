# RuStudio Enhanced for Android

Unofficial derivative of [rustudio-org/rustudio](https://github.com/rustudio-org/rustudio/tree/bf65533fee50b2aa4f6a172b92237b16b1100588), version 0.11.2. Modified on 14 December 2026 for the Rustudio-Enhanced project. The upstream authors' [credits](../CREDITS.md), [GPL-3.0-only license](../LICENSE) and vendored notices remain in this source tree.

## Opening and using the editor

The Android application ID is `io.github.kenza11star.rustudioenhanced`. It installs alongside the official app and uses a separate private data directory. Export your place from the original app, open the copy in Enhanced and sign in again if required. The project formats, existing toolbar, Explorer, Properties, plugins, live collaboration protocol and editor layout are unchanged. The Android updater looks for the Enhanced release manifest. The official app's signing key cannot update this package.

1. Open **MCP → General** and enable MCP. Review **Permissions** first. Live Team Create writes are disabled by default. The local endpoint and upstream OAuth relay still work through their original controls.
2. For minimized work, tap **Start background work** while the editor is visible. Allow notifications. Confirm that the panel says **Service active** and that the notification is visible. Stop through the notification or the General page. This is a session choice. There is no boot receiver, automatic restart, battery exemption or wake lock.
3. For the existing gateway, expand **Permanent MCP gateway**, enter the existing private connect code, keep bearer authentication enabled, then select **Enable permanent URL**. Use **Copy permanent MCP URL**. A copied URL is not a connection test. The worker reports allocation and registration separately. Wait for registration before connecting.
4. Open **MCP → Activity** for the AI Control Center. **Pause** holds new calls. **Resume** releases eligible queued calls. **Take Over** declines waiting calls, stops spectating and blocks new calls. **Stop MCP** turns off the transports. A started upload, Luau evaluation or other side effect may finish. Check project state before resubmitting any interrupted write.
5. **Spectate selections and edits** opts into selection changes. **Follow camera** frames a resolved scene part. A cursor marks the target of an actual successful object call for three seconds. The cursor may visually interpolate between measured targets when motion is enabled; this is not a replay of pointer input. Move, Rotate and Scale use viewport handle projection and observed CFrame or size differences. Script changes use the existing buffer synchronization, open the actual tab and show the first differing line. No synthetic keystrokes are generated.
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


## Enhanced live observation and memory guard

Successful visible operations now animate the cursor between measured positions for the same client and document, or from a measured pre-edit position to the actual target. The transition lasts 240 ms and is display-only. No input is synthesized, no geometry is interpolated, and the first observation, off-screen origins and missing transforms use the direct marker. The existing MCP Activity panel has an Instant cursor option to reduce motion, real running/queued/approval states, elapsed time, and the latest completed background operation. Android checks its cached low-memory signal before dispatching a minimized write; if memory is low the write is rejected, not queued for blind replay. Reads and foreground editing retain their existing rules. This is a cooperative protection, not a guarantee against process death. No new dependencies, permissions, MCP tools, or layout replacements.


## Android floating MCP console

The MCP window uses a compact default size on mobile, is movable, resizable and collapsible, and retains original theme and approval dialogs. Live shows connected client-reported identities, platform classification, actual outstanding operations, bounded path/file targets, elapsed time, and searchable history. Unknown platforms are explicit. The window blocks new viewport gestures only within its bounds; approval modals remain modal. Android uses sensorLandscape both in the manifest and native orientation bridge. The Android Assistant entry is an MCP-only redirect: provider API key UI and provider worker tick/send/retry are disabled; existing stored credentials are not deleted and other platform builds retain upstream Assistant. MCP bearer authentication remains enabled as before. No new dependencies or tool schemas. Device verification is required for touch, collapse, landscape and background behavior.


The collapsed window title reports the actual outstanding call count. Runtime includes recovery snapshot status, last successful age, errors, manual local recovery save and the existing Auto Saves browser. Copy MCP prefers the enabled permanent private URL outside the direct connection JSON page. Android orientation controls no longer advertise portrait/auto, and the separate Assistant toolbar button is suppressed. Spectator mode no longer takes selection or opens a script merely to observe; camera follow is opt-in and yields to active touch navigation. Per-session write blocking, docking presets and exact model detection are not implemented by this patch.


### Preview APK provenance
The Android workflow supports manual dispatch and a narrowly scoped push trigger when its own workflow file changes on enhanced-live-runtime-v2. It builds ARM64 by default, requires the targeted regression job first, and includes BUILD-INFO.txt and the exact commit in the artifact name. Debug preview version names include the workflow build number. Release publishing still requires signing secrets and main. Debug builds may be signed by different ephemeral runner keys: do not uninstall an existing installation with unsaved work. Back up projects and use a stable private signing key for future in-place updates. The spectator regression now checks passive selection preservation and marker emission, with a separate explicit camera-follow and navigation case.


## Android owned gateway only (Build 3)
Android no longer starts the upstream web.rustudio.org relay. Existing permanent gateway identities are preserved. New installations generate a private random rs_ identity, save it locally before network registration, and register through https://rustudio-seven.vercel.app when the user enables MCP. The master server toggle remains explicit; local authentication stays enabled. The Connect page copies the private URL or corresponding headerless remote configuration without showing the secret on screen. Advanced local JSON remains available with its own bearer token. Optional migration accepts the full old URL (or existing key) while MCP is off; Android package isolation prevents automatic reading of another app's private data. A registered tunnel status is not proof of a successful end-to-end tool call. LocalTunnel remains an underlying transport provider, with TLS termination and an unencrypted reverse hop. No secret is embedded in the APK or committed. Desktop/iOS/web upstream behavior remains unchanged.

## Build 4: MCP-only, custom gateway, stable update key

This build continues enhanced-live-runtime-v2, retaining the Android Assistant disablement, owned gateway only, automatic identity persistence and the passive animated cursor. The existing Spectate switch is labeled AI Control Cursor. The optional Custom MCP gateway accepts a compatible bare HTTPS origin while MCP is off; restoring default uses rustudio-seven.vercel.app. Existing private identity is preserved and no manual code input is required for new installs. The optional old URL import remains for migration. No arbitrary MCP server is treated as a registration service.

Automatic builds on this branch now require the original Android signing secrets. Debug previews are manual opt-in only. The stable version code remains 1200000 + workflow run number. In-place updates are possible only when the installed APK has the matching signing certificate and package ID; a lost ephemeral debug key cannot be recovered from an APK. Never uninstall a working installation before exporting projects. This is a build gate, not proof that signing secrets are configured or that an existing installation matches.

## Multi-AI runtime and update protection

Session-local per-client read-only/block controls recheck permission at dispatch; max eight outstanding calls per client label. They are operational controls, not authenticated identity ACLs. Active operations may finish. Existing revision checks and single-writer scheduler remain. Registration timing and retry attempts are measured separately from end-to-end MCP calls. Historical recovery selection clears the prompt; failed snapshot workers retain retry eligibility. Android graphics presets apply existing quality, resolution, shading, AO and FPS settings. Updater rejects wrong package, non-newer versionCode and differing current signer sets before installation (signing rotation needs a separate migration path). No model/provider API keys or upstream relay added. AGENTS.md defines MCP-only direction. Dedicated object locks, task delegation, schema cache, encrypted reverse transport, advanced LOD/texture streaming, persistent task context, thermal management, automatic backups and beta release feed remain future work. No device performance or compatibility measurements yet.

## Follow-up: bounded collaboration and update memory

Cancel queued calls per client from Client access & workload; only unstarted calls and approval requests are cancelled. Already-started operations are not falsely reported cancelled. Cache the static platform tool schemas, leaving runtime authorization unchanged. Keep five prior recovery revisions per active entry (existing global dismissed retention still applies). Android update downloads stream through a bounded 64 KiB buffer into a partial file, validate SHA-256, then sync and rename; failed downloads remove the partial file. Existing installer signer/package/version checks remain. Added targeted regression tests and included update:: in the Android regression gate. No changes to the owned Vercel origin, provider Assistant disablement, package ID or signing requirements.

### Reconnect regression fixture

Build 8 compiled and ran 75 tests: 73 passed, one failed in the simulated zombie WebSocket reconnect, one live external relay smoke test was ignored. The reconnect fixture now holds the second socket open until the client explicitly acknowledges observing the recovered session, with a bounded deadline. Production transport behavior and Android owned gateway are unchanged. Stable signing remains mandatory; Build 7 independently failed because the original signing key secret was absent. The fix requires a fresh CI result.

### Build 10: preview signing restored on request

Build 9 passed 74 regression tests with zero failures and one external relay smoke test ignored; Android packaging failed because the original signing secret was missing. Automatic branch builds and default manual artifact builds now explicitly use debug preview signing. A normal Android APK still requires a certificate. Stable signing remains available when selected and is mandatory for publication from main. There is no automatic fallback after stable signing is requested. BUILD-INFO.txt records the signing mode. A preview is not guaranteed to update a previous APK in place. Never delete a working installation before exporting projects. All regression and APK verification gates remain enabled.

### Background reliability follow-up

Native low-memory callbacks now invalidate the current RAM sample instead of permanently latching a flag. Android reports current system RAM separately from available app-storage volume. The foreground service holds a partial CPU wake lock only while the explicitly enabled service is active; the notification Stop action and service destruction release it. A bounded startup grace period avoids tearing down transports while foreground promotion is pending, and no jobs run during the grace period. Reverse sockets poll before HTTP parsing instead of closing after an idle read timeout; incomplete requests retain the existing bounded parser timeout. Android starts with the observation cursor enabled, retains measured markers for eight seconds, and shows actual active/recent operation labels even without geometry targets. Background operations never move the user's camera. No change to origin, authentication, signing policy or headless allowlist. OS process termination, network changes and external provider outages remain possible. Live Android verification and gateway diagnostics are still required.
