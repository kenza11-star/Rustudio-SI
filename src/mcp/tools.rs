//! The tools the MCP server offers: name, group, whether a call changes
//! something, the description an agent reads and the input schema. Every
//! tool is always listed (a client may cache the list); a call to one whose
//! group is off in the panel fails with a message saying which switch.

use serde_json::{json, Value as J};

use super::settings::Group;

pub struct ToolDef {
    pub name: &'static str,
    pub group: Group,
    /// Changes the place, the session or the files (confirmation applies).
    pub write: bool,
    /// Writes the edit DataModel: refused during Play, and needs the live
    /// group when the open place is a Team Create session.
    pub doc_write: bool,
    pub description: &'static str,
    /// The `properties` of the input object schema, as JSON text.
    pub props: &'static str,
    pub required: &'static [&'static str],
}

const PATH: &str = r##"{"type": "string", "description": "An instance path as GetFullName gives it (\"Workspace.Map.Door\", \"game.ServerScriptService.Main\"; a name with dots or brackets is written [\"a.b\"]), or an id from get_tree (\"#1a2b…\")"}"##;

macro_rules! tool {
    ($name:literal, $group:ident, $write:literal, $doc:literal, $desc:literal, $props:expr, [$($req:literal),*]) => {
        ToolDef { name: $name, group: Group::$group, write: $write, doc_write: $doc, description: $desc, props: $props, required: &[$($req),*] }
    };
}

pub static TOOLS: &[ToolDef] = &[
    // ---- read
    tool!("bee_inspect", Read, false, false,
        "Inspect a rig before animating (rig path/id, defaults to focused Clip Editor+ actor). Returns exact part names, parent joints, rest transforms, saved clips, actors, and active tracks, frames, markers and event module. Use get_tree to locate Models. Edit mode only.",
        r#"{"rig":PATH}"#, []),
    tool!("bee_open", Edit, true, true,
        "Open Clip Editor+ and focus a rig, retaining other actors. Pass new_clip to create a named clip, saved_clip for an AnimSaves path/id, or neither to focus without replacing. Save dirty work before switching clips. Returns clip_id for edits.",
        r#"{"rig":PATH,"new_clip":{"type":"string"},"saved_clip":PATH,"fps":{"type":"integer","minimum":1,"maximum":120,"description":"New clips only, default 30."}}"#, ["rig"]),
    tool!("bee_edit", Edit, true, true,
        "One undoable Clip Editor+ batch on the focused clip. Poses run in list order. copy_frame copies sampled tracks, mirror swaps Left/Right and reflects X. Then key joints in order. Local position in unscaled studs and XYZ Euler rotation in degrees (omitted components keep sampled values). ik_target solves the limb to a world position in studs, optional rotation is world XYZ. Easing is applied to the written keys. Markers share the linked event ModuleScript; edit its source with set_source. Follow with bee_sample to measure motion.",
        r#"{"clip_id":{"type":"string"},"looping":{"type":"boolean"},"poses":{"type":"array","maxItems":256,"items":{"type":"object","required":["frame"],"properties":{"frame":{"type":"integer","minimum":0},"copy_frame":{"type":"integer","minimum":0},"mirror":{"type":"boolean"},"easing":{"enum":["Linear","Smooth","Snappy","EaseIn","EaseOut","Bounce","Elastic","Constant"]},"joints":{"type":"array","items":{"type":"object","required":["part"],"properties":{"part":{"type":"string"},"position":VEC3,"rotation":VEC3,"ik_target":VEC3,"delete":{"type":"boolean"},"easing":{"enum":["Linear","Smooth","Snappy","EaseIn","EaseOut","Bounce","Elastic","Constant"]}}}}}}},"markers":{"type":"array","maxItems":256,"items":{"type":"object","required":["frame","name"],"properties":{"frame":{"type":"integer","minimum":0},"name":{"type":"string"},"parameter":{"type":"string"},"delete":{"type":"boolean"}}}}}"#, ["clip_id"]),
    tool!("bee_sample", Read, false, false,
        "Sample the focused clip at increasing frame numbers without moving the playhead. Returns local and world transforms (XYZ degrees), displacement from first sample, largest step, and endpoint errors. Sample planted feet across stance for slide, first and last frames for loop seams. World transforms are unavailable for bones.",
        r#"{"clip_id":{"type":"string"},"frames":{"type":"array","minItems":1,"maxItems":128,"items":{"type":"integer","minimum":0}},"parts":{"type":"array","minItems":1,"maxItems":64,"items":{"type":"string"}}}"#, ["clip_id","frames","parts"]),
    tool!("bee_seek", Edit, true, true,
        "Pause and pose all Clip Editor+ actors and scene tracks at a focused clip frame without firing marker scripts. Use screenshot next for visual review.",
        r#"{"clip_id":{"type":"string"},"frame":{"type":"integer","minimum":0}}"#, ["clip_id","frame"]),
    tool!("bee_clip", Edit, true, true,
        "Undo or redo a focused clip edit, or save the clip into the rig's AnimSaves. Save updates a previously opened clip; replacing another same-name save needs overwrite. Use save_place separately to persist the place.",
        r#"{"clip_id":{"type":"string"},"action":{"enum":["undo","redo","save"]},"overwrite":{"type":"boolean"}}"#, ["clip_id","action"]),
    tool!("session_info", Read, false, false,
        "This rustudio window: pid, title, the open place (file, Roblox place, live Team Create session), mode (edit / play / run and the side shown), whether it has unsaved changes, instance count, which MCP tool groups are on, and the other rustudio windows with MCP on (their URLs), and `workspace`: which workspace is active (roblox_studio or drawing_studio). The tools below drive roblox_studio and are rejected while it is not active; a call may add \"workspace\" to say which workspace it is meant for.",
        "{}", []),
    tool!("get_tree", Read, false, false,
        "Lists instances under a path, paged: path, class, id and child count each. Without filters it lists `depth` levels (default 1); with `class` / `name` it searches the whole subtree. Use `offset` with the returned `next_offset` for more.",
        r#"{"path": {"type": "string", "description": "Where to start (default \"game\"); a path or an id"},
            "depth": {"type": "integer", "minimum": 1, "maximum": 64},
            "class": {"type": "string", "description": "Only instances of this class or a subclass (IsA), e.g. \"LuaSourceContainer\", \"BasePart\""},
            "name": {"type": "string", "description": "Only names containing this (case-insensitive)"},
            "offset": {"type": "integer", "minimum": 0},
            "limit": {"type": "integer", "minimum": 1, "maximum": 2000, "description": "Default 200"}}"#, []),
    tool!("get_properties", Read, false, false,
        "An instance's class, path, properties (as project-file JSON: [x, y, z], enum names, …), attributes and tags. Lists the properties the instance has stored, or the ones named in `properties` (with defaults). Script Source is left out unless named (its length is given): use get_source.",
        r#"{"path": PATH, "properties": {"type": "array", "items": {"type": "string"}}}"#, ["path"]),
    tool!("get_source", Read, false, false,
        "A script's Source, optionally a line range (1-based, inclusive). Lines come back numbered.",
        r#"{"path": PATH, "start_line": {"type": "integer", "minimum": 1}, "end_line": {"type": "integer", "minimum": 1}}"#, ["path"]),
    tool!("get_bytecode", Read, false, false,
        "Compiles a script (by `path` in the open place, using its live editor buffer if open, or inline `source`) with Roblox Studio's Luau compiler and returns disassembled Luau bytecode, compiler optimization remarks, annotated CodeGen IR or native x86_64/ARM64 assembly, or raw hex, plus instruction/size stats and O0 optimization delta. Useful for verifying inlining, FASTCALL lowering, closure captures, and `--!native` type specialization.",
        r#"{"path": PATH,
            "source": {"type": "string", "description": "Inline Luau source to compile instead of reading a script from the place"},
            "mode": {"enum": ["bytecode", "remarks", "ir", "asm", "hex"], "description": "Output view (default \"bytecode\")"},
            "opt_level": {"type": "integer", "minimum": 0, "maximum": 2, "description": "Luau optimization level: 0 none, 1 baseline (Studio edit), 2 full + inlining (default 2)"},
            "debug_level": {"type": "integer", "minimum": 0, "maximum": 2, "description": "Debug info level: 0 none, 1 lines + names (default), 2 full locals"},
            "type_info_level": {"type": "integer", "minimum": 0, "maximum": 1, "description": "Type info level: 0 native modules only, 1 all modules (default 1)"},
            "target": {"enum": ["host", "x64_sysv", "x64_win", "arm64"], "description": "Native CodeGen target for ir/asm modes (default \"host\")"},
            "include_source": {"type": "boolean", "description": "Interleave source lines (default true)"},
            "include_remarks": {"type": "boolean", "description": "Include compiler optimization remarks (default true)"},
            "include_constants": {"type": "boolean", "description": "Include constants table (default false)"},
            "include_locals": {"type": "boolean", "description": "Include local variable live ranges (default false)"},
            "include_types": {"type": "boolean", "description": "Include bytecode type annotations (default false)"},
            "function": {"type": "string", "description": "Optional case-insensitive substring filter on function headers (e.g. \"stepVelocity\") to return only matching functions"},
            "max_lines": {"type": "integer", "minimum": 1, "maximum": 10000, "description": "Maximum output lines returned (default 400)"}}"#, []),
    tool!("grep_scripts", Read, false, false,
        "Searches every script's Source for a substring (case-sensitive); returns path:line: text for each match.",
        r#"{"pattern": {"type": "string"}, "limit": {"type": "integer", "minimum": 1, "maximum": 2000, "description": "Default 200 matches"}}"#, ["pattern"]),
    tool!("read_output", Read, false, false,
        "The Output panel's lines since a cursor (each line has a `seq`; pass the returned `next` back as `since` to tail). Filter by level and text. The first call without `since` returns the last `limit` lines.",
        r#"{"since": {"type": "integer", "minimum": 0}, "levels": {"type": "array", "items": {"enum": ["print", "info", "warn", "error"]}}, "contains": {"type": "string"}, "limit": {"type": "integer", "minimum": 1, "maximum": 5000, "description": "Default 200"}}"#, []),
    tool!("screenshot", Read, false, false,
        "A PNG of the 3D view once everything in sight has loaded (or after 20 s). Returned as an image; with `path` it is also saved there.",
        r#"{"path": {"type": "string", "description": "Also save the PNG here (absolute path)"}}"#, []),
    tool!("list_plugins", Read, false, false,
        "The Studio plugins loaded in this window: id, name, file, whether running, errors.",
        "{}", []),
    tool!("file_sync_status", Read, false, false,
        "File Sync (the File Sync button): the Rojo / Argon project attached to this window's place, if any — project file, place, mapped paths and whether the place has them, changes waiting for an OK (with the reason: threshold, live guard, attach preview), live script commits being followed (sent / conflict), the last sync, the error, the settings that matter, and the last `log_lines` log entries (each change with its file and, in live places, sent / confirmed / failed).",
        r#"{"log_lines": {"type": "integer", "minimum": 0, "maximum": 500, "description": "Default 30"}}"#, []),
    tool!("file_sync_diff", Read, false, false,
        "Compares every file of the attached project with the open place and lists what \"files win\" would change now (create / set / delete, with the file each comes from); changes nothing. Use it to see whether the window has what's on disk. source_diffs adds line diffs of script sources.",
        r#"{"source_diffs": {"type": "boolean", "description": "Default false"}, "diff_lines": {"type": "integer", "minimum": 1, "maximum": 5000, "description": "Lines per script diff, default 200"}}"#, []),
    tool!("team_create_status", Read, false, false,
        "The live Team Create session of this window, if any: joining / connected, place and universe, script_editing_mode (\"live\" for Live Scripting vs \"drafts\" for Collaborative Editing), instance count, edits that could not be sent (unsynced) and why, the edits sent in the last 10 s (a disconnect may still drop those), script drafts (path, submitted, conflicting) and script commits waiting for the server. The server doesn't acknowledge plain edits: a rejected one ends the connection, and edits that can't be sent are warned about in the Output (team_create_wait collects them).",
        "{}", []),
    tool!("capture_profile", Read, false, false,
        "Records a live MicroProfiler + Luau Script Profiler capture from this window for `seconds` (default 3) and returns the structured JSON report (frame times, lanes, hottest scopes with self/incl ms & source locations, frame spikes with culprits, counters, and top Luau scripts/functions). Works in Edit or Play mode. Pass `save_path` to also write a `.rsprof` (opens in View > MicroProfiler or profile_diff) or `.json` Chrome trace.",
        r#"{"seconds": {"type": "number", "minimum": 0.2, "maximum": 60, "description": "Duration to record in seconds (default 3)"},
            "scripts": {"type": "boolean", "description": "Also run the Luau Script Profiler during the capture (default true)"},
            "exact": {"type": "boolean", "description": "Exact per-function Luau timing instead of sampling (slower; implies scripts, default false)"},
            "sample_hz": {"type": "integer", "minimum": 50, "maximum": 10000, "description": "Luau Script Profiler sampling frequency in Hz (default 1000)"},
            "instr": {"type": "boolean", "description": "Also count retired CPU instructions (Linux) / cycles (Windows) per scope (default false)"},
            "gpu": {"type": "boolean", "description": "Include GPU pass timing (default true)"},
            "top": {"type": "integer", "minimum": 1, "maximum": 200, "description": "Top scopes / scripts / functions to include (default 25)"},
            "spikes": {"type": "integer", "minimum": 0, "maximum": 50, "description": "Worst display frames to include with culprits (default 5)"},
            "save_path": {"type": "string", "description": "Optional absolute path to also save the capture (.rsprof native or .json Chrome trace)"}}"#, []),
    tool!("profile_diff", Read, false, false,
        "Compares two saved profiler captures (.rsprof or Chrome trace) and returns frame deltas, verdicts, and the top changed scopes.",
        r#"{"before": {"type": "string", "description": "Absolute path to the baseline capture file"},
            "after": {"type": "string", "description": "Absolute path to the new capture file"},
            "top": {"type": "integer", "minimum": 1, "maximum": 200, "description": "Top changed scopes to include (default 25)"}}"#, ["before", "after"]),
    tool!("inspect_pixel", Read, false, false,
        "Inspects one pixel in the 3D viewport and returns every path that produced it: pass-by-pass HDR/sRGB color waterfall (scene, split water/glass, SSAO, WorldGui/FX, ForceField, DoF, Bloom, SunRays, Blur, tonemap, adornments, highlights), per-fragment WGSL shading math and overdraw count, multi-hit 3D world geometry/terrain stack, lighting/shadow/lightgrid/local-light attribution, and 2D GUI layers. Pass normalized `u`/`v` (0..1) or display pixel `x`/`y` (defaults to viewport center).",
        r#"{"u": {"type": "number", "minimum": 0, "maximum": 1, "description": "Normalized horizontal viewport coordinate (0=left, 1=right)"},
            "v": {"type": "number", "minimum": 0, "maximum": 1, "description": "Normalized vertical viewport coordinate (0=top, 1=bottom)"},
            "x": {"type": "integer", "minimum": 0, "description": "Display texture X pixel coordinate (overrides u when set)"},
            "y": {"type": "integer", "minimum": 0, "description": "Display texture Y pixel coordinate (overrides v when set)"},
            "include_shader_probe": {"type": "boolean", "description": "Also capture WGSL @group(3) shading terms and overdraw count when supported (default true)"}}"#, []),
    // ---- edit
    tool!("run_luau", Edit, true, false,
        "Runs Luau like the Command Bar and returns the chunk's return values (as JSON; Instances as full names) and the Output printed while it ran. target \"edit\" (default) runs in the edit DataModel (needs no Play; on a live Team Create place its writes reach the server and need the live group); \"server\" / \"client\" run in the Play DataModels (Play group). The chunk may yield (task.wait); it is waited for up to `timeout` seconds.",
        r#"{"code": {"type": "string"}, "target": {"enum": ["edit", "server", "client"]}, "timeout": {"type": "number", "minimum": 0.1, "maximum": 600, "description": "Seconds, default 15"}}"#, ["code"]),
    tool!("get_selection", Read, false, false,
        "Read the current editor selection, including paths and exact IDs.", "{}", []),
    tool!("set_selection", Edit, true, false,
        "Select up to 256 instances atomically. Every path must resolve in the edit document.",
        r#"{"paths":{"type":"array","maxItems":256,"items":PATH}}"#, ["paths"]),
    tool!("clear_selection", Edit, true, false, "Clear the editor selection.", "{}", []),
    tool!("set_part_position", Edit, true, true,
        "Move a BasePart in world space, keeping its orientation.",
        r#"{"path":PATH,"position":VEC3}"#, ["path","position"]),
    tool!("set_part_orientation", Edit, true, true,
        "Set world Orientation in degrees, preserving the BasePart position.",
        r#"{"path":PATH,"orientation":VEC3}"#, ["path","orientation"]),
    tool!("set_part_size", Edit, true, true,
        "Set BasePart size in studs without moving it.",
        r#"{"path":PATH,"size":VEC3}"#, ["path","size"]),
    tool!("set_properties", Edit, true, true,
        "Sets properties, attributes and tags of one instance as one undo step. Values are project-file JSON (Rojo): true, 4, \"Neon\", [1, 2, 3], [r, g, b] (0-1, or 0-255 when a part's Color has a component above 1), {\"Vector3\": [1,2,3]} for an explicit type. Name renames. Attributes: {name: value or null to remove}. Everything is checked before anything changes.",
        r#"{"path": PATH, "properties": {"type": "object"}, "attributes": {"type": "object"}, "tags": {"type": "array", "items": {"type": "string"}, "description": "Replaces the instance's tags"}}"#, ["path"]),
    tool!("set_source", Edit, true, true,
        "Replaces a script's Source (one undo step). On a live Team Create place this syncs automatically in Live Scripting mode, or makes a private draft when Collaborative Editing is enabled (commit drafts with team_create_commit_drafts).",
        r#"{"path": PATH, "source": {"type": "string"}}"#, ["path", "source"]),
    tool!("create_instance", Edit, true, true,
        "Creates an instance under `parent` with optional name and properties (project-file JSON values). Returns its path and id.",
        r#"{"parent": PATH, "class": {"type": "string"}, "name": {"type": "string"}, "properties": {"type": "object"}}"#, ["parent", "class"]),
    tool!("clone_instance", Edit, true, true,
        "Copies an instance (with its descendants) under `parent` (default: its own parent). Returns the copy's path and id.",
        r#"{"path": PATH, "parent": PATH}"#, ["path"]),
    tool!("delete_instances", Edit, true, true,
        "Deletes instances (and their descendants) in one undo step. Services and the DataModel can't be deleted.",
        r#"{"paths": {"type": "array", "items": PATH}}"#, ["paths"]),
    tool!("move_instance", Edit, true, true,
        "Moves an instance under a new parent and/or renames it.",
        r#"{"path": PATH, "parent": PATH, "name": {"type": "string"}}"#, ["path"]),
    tool!("insert_model", Edit, true, true,
        "Inserts the instances of a .rbxm / .rbxmx file under `parent` (default Workspace).",
        r#"{"file": {"type": "string", "description": "Absolute path"}, "parent": PATH}"#, ["file"]),
    tool!("apply_project", Edit, true, true,
        "Pushes a Rojo / Argon project into the open place: reads the project file (or the folder's default.project.json), compares every instance it maps with the place, and creates what's missing, sets what differs (script Source included) and, with delete_extra, deletes what the project's folders no longer have. dry_run (the default) only reports the plan. Applied as one undo step; on a live Team Create place script changes sync automatically in Live Scripting mode or become drafts to commit when Collaborative Editing is enabled.",
        r#"{"project": {"type": "string", "description": "A *.project.json or a folder with one"}, "dry_run": {"type": "boolean", "description": "Default true"}, "delete_extra": {"type": "boolean", "description": "Delete place instances under mapped folders that the project doesn't have (default false)"}}"#, ["project"]),
    tool!("file_sync_attach", Edit, true, true,
        "Attaches a Rojo / Argon project to the open place (any place: a file, a Roblox place, a live Team Create session) as the File Sync button does: files saved on disk from then on reach the place (and the Team Create server). on_attach: \"preview\" (default: the differences wait, see file_sync_status; file_sync_apply makes the files win), \"files\" (applied at once, still waiting over the threshold / in live places), \"place\" (the place is kept; only later file changes sync). remember (default true) attaches it again when this place opens.",
        r#"{"project": {"type": "string", "description": "A *.project.json or a folder with one (absolute)"}, "on_attach": {"enum": ["preview", "files", "place"]}, "remember": {"type": "boolean"}}"#, ["project"]),
    tool!("file_sync_apply", Edit, true, true,
        "Applies the File Sync changes waiting for an OK (planned again against the files and the place as they are now), or with all=true makes the whole place match every file now; skip=true drops the waiting changes instead. Returns the log of what changed. In a live place, script sources are committed and followed (file_sync_status).",
        r#"{"all": {"type": "boolean"}, "skip": {"type": "boolean"}}"#, []),
    tool!("file_sync_detach", Edit, true, false,
        "Detaches the File Sync project (files stop syncing). forget=true also stops it attaching again when this place opens.",
        r#"{"forget": {"type": "boolean"}}"#, []),
    tool!("undo", Edit, true, true, "Undoes the last change (as Ctrl+Z).", "{}", []),
    tool!("redo", Edit, true, true, "Redoes the last undone change (as Ctrl+Y).", "{}", []),
    tool!("load_plugin", Edit, true, false,
        "Loads a Studio plugin file (.rbxm / .rbxmx / .lua / .luau) into the open window, as if it were in the Plugins folder (it runs at once).",
        r#"{"file": {"type": "string", "description": "Absolute path"}}"#, ["file"]),
    tool!("reload_plugin", Edit, true, false,
        "Reads a loaded plugin's file again and restarts it (by id or name from list_plugins).",
        r#"{"plugin": {"type": ["string", "integer"]}}"#, ["plugin"]),
    tool!("unload_plugin", Edit, true, false,
        "Stops and removes a loaded plugin (by id or name).",
        r#"{"plugin": {"type": ["string", "integer"]}}"#, ["plugin"]),
    tool!("ui_action", Edit, true, false,
        "Runs an editor menu / ribbon action by id, as clicking it: e.g. \"save\", \"test\", \"stop\", \"group\", \"panel_output\", or a plugin's \"plugin-button:TOOLBAR/BUTTON\" / \"plugin-action:ID\".",
        r#"{"action": {"type": "string"}}"#, ["action"]),
    // ---- play
    tool!("play", Play, true, false,
        "Starts a test session and waits until it runs: mode \"play\" (Play: server + your client, the default) or \"run\" (server only). Returns the session's state.",
        r#"{"mode": {"enum": ["play", "run"]}}"#, []),
    tool!("stop", Play, true, false, "Stops Play / Run and waits until the editor is back in edit mode.", "{}", []),
    tool!("send_input", Play, true, false,
        "Sends keyboard and mouse input to the window as a person would (in Play the game gets it). Each step: {\"key\": \"W\", \"hold\": 0.5} (egui key names: A-Z, Num0-9, Space, Enter, Escape, Tab, ArrowUp…, F1…), {\"click\": [x, y]} (3D view pixels), {\"type\": \"text\"}, {\"wheel\": notches}, {\"move\": [dx, dy]} (raw mouse motion), with optional \"at\" seconds from now. Waits until the last step has happened.",
        r#"{"steps": {"type": "array", "items": {"type": "object"}}}"#, ["steps"]),
    tool!("set_camera", Play, true, false,
        "Moves the editor camera (edit mode or the server view): position [x, y, z], yaw and pitch in degrees, optional vertical fov.",
        r#"{"position": {"type": "array", "items": {"type": "number"}}, "yaw": {"type": "number"}, "pitch": {"type": "number"}, "fov": {"type": "number"}}"#, ["position"]),
    // ---- places
    tool!("open_place", Places, true, false,
        "Opens a place or model file (.rbxl / .rbxlx / .rbxm / .rbxmx) or a project folder / *.project.json, replacing the open place. Refuses when the open place has unsaved changes unless discard_changes is true.",
        r#"{"file": {"type": "string"}, "discard_changes": {"type": "boolean"}}"#, ["file"]),
    tool!("open_roblox_place", Places, true, false,
        "Opens a place from Roblox (as File > Open from Roblox), optionally a version or as a local copy, and waits until it has loaded.",
        r#"{"place_id": {"type": "integer"}, "version": {"type": "integer"}, "local_copy": {"type": "boolean"}, "discard_changes": {"type": "boolean"}}"#, ["place_id"]),
    tool!("join_team_create", Places, true, false,
        "Joins a Team Create session (universe and place ids) and waits until its DataModel is in (up to 3 minutes).",
        r#"{"universe_id": {"type": "integer"}, "place_id": {"type": "integer"}, "discard_changes": {"type": "boolean"}}"#, ["universe_id", "place_id"]),
    tool!("save_place", Places, true, false,
        "Writes the open place to a file (.rbxl binary or .rbxlx XML by extension). By default a copy: the window keeps its place (a live Team Create session stays live). copy=false makes the file the place's own (as File > Save As), not allowed for live places.",
        r#"{"file": {"type": "string", "description": "Absolute path"}, "copy": {"type": "boolean", "description": "Default true"}}"#, ["file"]),
    tool!("upload_asset", Places, true, false,
        "Uploads a local asset file to Roblox using the signed-in account (or a group) and returns its asset_id, content_id (rbxassetid://<id>), optional revision_id, and for Decal/Image uploads the resolved image_asset_id / image_content_id usable directly in ImageLabel.Image / Decal.Texture / SurfaceAppearance. Pass `asset_id` to push a new version of an existing asset (PATCH). Uses chunked multipart upload automatically above 7 MiB and retries HTTP 429/5xx automatically. Supported formats: images (.png, .jpg, .jpeg, .bmp, .tga -> Decal), audio (.mp3, .ogg, .wav, .flac -> Audio), models/animations/meshes (.rbxm, .rbxmx, .fbx, .obj, .gltf, .glb -> Model or Animation).",
        r#"{"file": {"type": "string", "description": "Absolute path to the local asset file"},
            "display_name": {"type": "string", "description": "Asset name on Roblox (defaults to the file stem)"},
            "description": {"type": "string", "description": "Asset description (default empty)"},
            "asset_type": {"enum": ["Decal", "Image", "Audio", "Model", "Animation"], "description": "Optional Roblox asset type override (inferred from file extension by default; Image maps to Decal)"},
            "group_id": {"type": "integer", "minimum": 1, "description": "Optional Roblox group ID to upload under when creating a new asset (omit for your personal account)"},
            "asset_id": {"type": "integer", "minimum": 1, "description": "Optional existing asset ID to update via PATCH instead of creating a new asset"},
            "expected_price": {"type": "integer", "minimum": 0, "description": "Optional expected Robux price (creationContext.expectedPrice)"},
            "resolve_image_id": {"type": "boolean", "description": "For Decal/Image uploads, also resolve the underlying Image asset ID (default true)"}}"#, ["file"]),
    tool!("upload_assets", Places, true, false,
        "Batch-uploads a folder (`dir`) and/or a list of local asset files (`files`) to Roblox in parallel using a bounded worker pool with shared CSRF and automatic HTTP 429/5xx retry. Returns a manifest mapping every file to its asset_id, content_id, optional revision_id, and resolved image_asset_id / image_content_id (for Decals), plus any per-file errors. Pass `manifest_path` to also write the JSON manifest to disk.",
        r#"{"dir": {"type": "string", "description": "Optional absolute path to a folder of asset files to upload (unsupported files in the folder are skipped and reported)"},
            "recursive": {"type": "boolean", "description": "When `dir` is set, also scan subdirectories (default false)"},
            "files": {"type": "array", "description": "Optional list of absolute file paths or objects {file, display_name?, description?, asset_type?, asset_id?}", "items": {"oneOf": [{"type": "string"}, {"type": "object", "properties": {"file": {"type": "string"}, "display_name": {"type": "string"}, "description": {"type": "string"}, "asset_type": {"enum": ["Decal", "Image", "Audio", "Model", "Animation"]}, "asset_id": {"type": "integer", "minimum": 1}}, "required": ["file"]}]}},
            "group_id": {"type": "integer", "minimum": 1, "description": "Optional Roblox group ID to upload new assets under (omit for your personal account)"},
            "expected_price": {"type": "integer", "minimum": 0, "description": "Optional expected Robux price (creationContext.expectedPrice)"},
            "resolve_image_id": {"type": "boolean", "description": "For Decal/Image uploads, also resolve the underlying Image asset ID (default true)"},
            "concurrency": {"type": "integer", "minimum": 1, "maximum": 32, "description": "Parallel upload workers (default 12)"},
            "manifest_path": {"type": "string", "description": "Optional absolute path to also save the resulting JSON manifest"}}"#, []),
    // ---- live
    tool!("team_create_commit_drafts", Live, true, false,
        "Commits live script drafts to the Team Create server (all of them, or the given scripts), as the script tab's Commit button. Only needed when Collaborative Editing (Drafts) is enabled; in Live Scripting mode script edits sync automatically. Reports what was sent; the server confirms commits asynchronously (see team_create_status).",
        r#"{"paths": {"type": "array", "items": PATH}}"#, []),
    tool!("team_create_discard_drafts", Live, true, false,
        "Throws away live script drafts (all, or the given scripts) and puts the server's Source back (only applies when Collaborative Editing / Drafts mode is enabled).",
        r#"{"paths": {"type": "array", "items": PATH}}"#, []),
    tool!("team_create_wait", Live, false, false,
        "Waits until the live session has had no edit sent for `quiet` seconds (default 3) and no pending script commits, or `timeout` (default 30). Reports whether the connection is still up, edits that failed or were not sent since `since` (a seq from team_create_status), and the drafts left. Use after a batch of writes before verifying.",
        r#"{"quiet": {"type": "number", "minimum": 0, "maximum": 60}, "timeout": {"type": "number", "minimum": 1, "maximum": 600}}"#, []),
    // ---- draw (Drawing Studio workspace)
    tool!("draw_info", Draw, false, false,
        "Drawing Studio state: canvas size and paper, every layer (index 0 = bottom, id, name, visibility, opacity, blend, locks, clipping), the active layer, selection bounds, symmetry, the working brush with every parameter, current and secondary color, palette, undo/redo depth and memory. Coordinates are canvas pixels, origin top-left, x right, y down. Also returns the reference picture (name, size, where it sits on the canvas as reference.fit, scale) and the autosave state. Pass palette:N (1-32) for the reference's N dominant colors, samples:[[x,y],...] (up to 64 canvas points, radius 0-32) for the drawing's color and the reference's color at each point with a hint on what to change, presets:true to also list brush presets, blend modes and filters. Only works while drawing_studio is the active workspace.",
        r##"{"presets":{"type":"boolean"},"palette":{"type":"integer","minimum":1,"maximum":32},"samples":{"type":"array","maxItems":64,"items":{"type":"array","items":{"type":"number"},"minItems":2,"maxItems":2}},"radius":{"type":"number","minimum":0,"maximum":32},"layer":{"description":"A layer to sample instead of the whole picture."}}"##, []),
    tool!("draw_view", Draw, false, false,
        "Returns the picture as a PNG image so you can SEE what you drew. Optional region {x,y,width,height} to zoom in (up to 8x), max_size (longest side in px, default 768, max 2048), layer to view one layer alone, grid N to overlay coordinate gridlines every N canvas pixels (darker every 5th). Transparent areas show as a gray checkerboard. Call this after drawing to check your work; canvas x = region.x + image_x / scale. source: canvas (default), reference (the picture you are asked to redraw, same coordinates), overlay (reference laid over the drawing, opacity 0-1), diff (heat map of where they differ), side_by_side (drawing left, reference right, same region and grid). The overlay, diff and side_by_side views (and metrics:true on any view) add compare{} to the text: similarity 0-100 (an estimate: half color, half edges), an 8x8 tile grid of per-tile similarity, and worst_areas: canvas rectangles to zoom into and fix, each with both average colors and a hint (too light, too dark, too much red, shape differs...). Zoom with region on a worst area for detail. labels:false hides the coordinate numbers that grid draws. image:false returns only the text (cheap re-checks).",
        r##"{"region":{"type":"object","properties":{"x":{"type":"integer"},"y":{"type":"integer"},"width":{"type":"integer"},"height":{"type":"integer"}}},"max_size":{"type":"integer","minimum":64,"maximum":2048},"layer":{"description":"A layer: its index (0 = bottom) or its name. Omit to use the active layer."},"grid":{"type":"integer","minimum":4},"labels":{"type":"boolean"},"source":{"enum":["canvas","reference","overlay","diff","side_by_side"]},"opacity":{"type":"number","minimum":0,"maximum":1},"metrics":{"type":"boolean"},"image":{"type":"boolean"}}"##, []),
    tool!("draw_canvas", Draw, true, false,
        "Canvas and files. action: new {width,height,paper (color, or \"transparent\")} starts a fresh drawing (max 8192 px a side, 16.7M pixels; the old drawing and its undo history are discarded); open {path or data(base64)} opens a .rsd project, or a .png/.jpg as a one-layer drawing, a layered .psd (8-bit RGB), or an ibisPaint .ipv (experimental: layers, order, names, visibility, opacity; see import_notes); save {path, format png|jpg|rsd|psd|ipv, layer?, paper?} writes a flattened picture (png/jpg), a layered .psd, a copy of an existing .ipv with your layer edits (ipv: template path or the opened .ipv; same canvas size and layer count, normal blend only) or the layered project (rsd; default folder is the app drawings folder); resize {width,height,anchor,scale_content}; crop {x,y,width,height}; flip {direction}; rotate {degrees 90|180|270}; paper {paper}; import_image {path or data(base64), name, fit contain|cover|stretch|original} adds a picture as a new layer. reference_set {path or data(base64), name, canvas keep|match, size, palette} loads the picture to redraw (never part of the drawing; it persists with the drawing): keep centers it on the current canvas with its aspect kept (reference.fit says where), match first makes an empty canvas of its shape (size = long side, default 1024); reference_clear; reference_info {palette}. Files: path is relative to the app drawings folder, or absolute inside it or inside a file/folder the person picked on screen; other locations, \"..\", and anything but .png/.jpg/.rsd/.psd/.ipv are refused; use data (base64) to pass bytes directly. Resize, crop, flip and rotate are undoable.",
        r##"{"action":{"enum":["new","open","save","resize","crop","flip","rotate","paper","import_image","reference_set","reference_clear","reference_info","info"]},"canvas":{"enum":["keep","match"]},"size":{"type":"integer","minimum":64,"maximum":8192},"palette":{"type":"integer","minimum":1,"maximum":32},"width":{"type":"integer"},"height":{"type":"integer"},"x":{"type":"integer"},"y":{"type":"integer"},"paper":{"description":"A color: \"#rrggbb\", \"#rrggbbaa\", a name (red, blue, ...), {r,g,b,a} 0-255, {h (0-360), s, v (0-1)} or [r,g,b]."},"path":{"type":"string"},"data":{"type":"string","description":"Base64 file bytes"},"format":{"enum":["png","jpg","rsd","psd","ipv"]},"template":{"type":"string"},"layer":{"description":"A layer: its index (0 = bottom) or its name. Omit to use the active layer."},"anchor":{"description":"top_left, top, top_right, left, center, right, bottom_left, bottom, bottom_right, or [ax, ay] 0-1"},"scale_content":{"type":"boolean"},"direction":{"enum":["horizontal","vertical"]},"degrees":{"type":"integer"},"name":{"type":"string"},"fit":{"enum":["contain","cover","stretch","original"]}}"##, ["action"]),
    tool!("draw_layer", Draw, true, false,
        "Layers. action: list, add {name, position, fill, and any of the properties below}, delete, duplicate, select (make active), rename {name}, move {to: new index}, merge_down, flatten (all visible layers into one), clear (erase the layer or the selection), set {properties}, stages {skip?} (adds the workflow layers Flats, Shadows, Highlights, Construction, Rough sketch, Line art, Details; skip any of flats shadows highlights construction sketch lineart details when the person asks). Target a layer with layer (index, 0 = bottom, or name) or layer_id; default is the active layer. Properties: visible, opacity 0-1, blend (normal multiply screen overlay darken lighten color_dodge color_burn hard_light soft_light difference exclusion add subtract divide hue saturation color luminosity), locked (no edits), alpha_lock (painting keeps transparency), clip (clipped to the layer below). Draw line art, color and shading on separate layers.",
        r##"{"action":{"enum":["list","add","delete","duplicate","select","rename","move","merge_down","flatten","clear","set","stages"]},"skip":{"type":"array","items":{"enum":["flats","shadows","highlights","construction","sketch","lineart","details"]}},"layer":{"description":"A layer: its index (0 = bottom) or its name. Omit to use the active layer."},"layer_id":{"type":"integer"},"name":{"type":"string"},"position":{"type":"integer"},"to":{"type":"integer"},"fill":{"description":"A color: \"#rrggbb\", \"#rrggbbaa\", a name (red, blue, ...), {r,g,b,a} 0-255, {h (0-360), s, v (0-1)} or [r,g,b]."},"visible":{"type":"boolean"},"opacity":{"type":"number","minimum":0,"maximum":1},"blend":{"type":"string"},"locked":{"type":"boolean"},"alpha_lock":{"type":"boolean"},"clip":{"type":"boolean"}}"##, ["action"]),
    tool!("draw_brush", Draw, true, false,
        "The working brush used by draw_stroke and draw_shape (they can override it per stroke). action: set (default; apply a preset and/or any parameter), get, list (every preset with its parameters). Presets: pens (Dip Pen, G-Pen, Felt Pen, Digital Pen, Technical Pen, Marker, Highlighter, Calligraphy), pencils and dry media (Pencil, Mechanical Pencil, Charcoal, Crayon, Chalk), paint (Round Brush, Flat Brush, Fan Brush, Oil Brush, Acrylic, Watercolor), airbrush and spray (Airbrush, Soft Airbrush, Spray, Splatter, Stipple), tools (Eraser, Soft Eraser, Smudge, Blender, Blur). Brush opacity caps a whole stroke (it does not stack where a stroke overlaps itself); flow builds up per dab. save {name} keeps the current brush as your own preset (up to 32, kept across restarts; reuse with preset:name in draw_brush), delete {name} removes it.",
        r##"{"action":{"enum":["set","get","list","save","delete"]},"name":{"type":"string"},"preset":{"type":"string","description":"A brush preset name from draw_brush list (e.g. G-Pen, Pencil, Watercolor, Airbrush, Eraser, Smudge)."},"kind":{"enum":["paint","eraser","smudge","blur"]},"eraser":{"type":"boolean","description":"Shortcut for kind eraser."},"tip":{"enum":["round","square","bristle"]},"size":{"type":"number","minimum":0.5,"maximum":1000,"description":"Diameter in canvas pixels."},"opacity":{"type":"number","minimum":0,"maximum":1,"description":"Stroke opacity cap 0-1."},"flow":{"type":"number","minimum":0,"maximum":1,"description":"Per-dab strength 0-1; low builds up gradually."},"hardness":{"type":"number","minimum":0,"maximum":1,"description":"0 soft edge .. 1 hard edge."},"spacing":{"type":"number","minimum":0.01,"maximum":5,"description":"Distance between dabs as a fraction of the size."},"angle":{"type":"number","description":"Tip rotation in degrees."},"angle_follow":{"type":"boolean","description":"Tip turns to follow the stroke direction."},"roundness":{"type":"number","minimum":0.05,"maximum":1,"description":"Minor/major axis 0.05-1."},"scatter":{"type":"number","minimum":0,"maximum":5,"description":"Random dab offset as a fraction of the size."},"count":{"type":"integer","minimum":1,"maximum":40,"description":"Dabs per spacing step (spray)."},"size_jitter":{"type":"number","minimum":0,"maximum":1},"opacity_jitter":{"type":"number","minimum":0,"maximum":1},"angle_jitter":{"type":"number","minimum":0,"maximum":1},"pressure_size":{"type":"number","minimum":0,"maximum":1,"description":"How much pressure changes size 0-1."},"pressure_opacity":{"type":"number","minimum":0,"maximum":1,"description":"How much pressure changes opacity 0-1."},"min_size":{"type":"number","minimum":0,"maximum":1,"description":"Smallest size factor at zero pressure."},"stabilization":{"type":"number","minimum":0,"maximum":1,"description":"Smoothing of the pointer 0-1 (live drawing)."},"taper_start":{"type":"number","minimum":0,"maximum":1,"description":"Thin the stroke start 0-1."},"taper_end":{"type":"number","minimum":0,"maximum":1,"description":"Thin the stroke end 0-1."},"grain":{"type":"number","minimum":0,"maximum":1,"description":"Paper-grain texture strength 0-1."},"grain_scale":{"type":"number","minimum":0.5,"maximum":64,"description":"Grain cell size in px."},"mix":{"type":"number","minimum":0,"maximum":1,"description":"Mix with canvas color 0-1 (oil, watercolor)."}}"##, []),
    tool!("draw_color", Draw, true, false,
        "Colors. action: set {color, secondary} (the drawing color, and the secondary color used as the second gradient stop), get, swap, pick {x,y,sample canvas|layer,set,source canvas|reference,radius} (eyedropper: returns the color at a pixel and by default makes it the drawing color; source reference reads the reference picture at that canvas point, averaged over radius 0-64 px), palette_add {color}, palette_remove {color}.",
        r##"{"action":{"enum":["set","get","swap","pick","palette_add","palette_remove"]},"color":{"description":"A color: \"#rrggbb\", \"#rrggbbaa\", a name (red, blue, ...), {r,g,b,a} 0-255, {h (0-360), s, v (0-1)} or [r,g,b]."},"secondary":{"description":"A color: \"#rrggbb\", \"#rrggbbaa\", a name (red, blue, ...), {r,g,b,a} 0-255, {h (0-360), s, v (0-1)} or [r,g,b]."},"x":{"type":"integer"},"y":{"type":"integer"},"sample":{"enum":["canvas","layer"]},"set":{"type":"boolean"},"source":{"enum":["canvas","reference"]},"radius":{"type":"number","minimum":0,"maximum":64}}"##, []),
    tool!("draw_stroke", Draw, true, false,
        "This is how to draw: work like a human digital artist. Good presets: Sketch 2B (rough sketch), Manga Pen or G-Pen (lineart), Ink Brush, Hair Strand, Soft Shade and Skin Blender (shading), plus your saved brushes by name. Sketch on its own layer, then clean lineart, flat colors, shading and highlights on separate layers, with many brush strokes, varied pressure and fitting presets, checking with draw_view. Draws brush strokes along point paths on the active layer (or on `layer`). Each stroke: points [[x,y] or [x,y,pressure 0-1], ...], optional color, brush overrides (either a nested brush object or the brush fields directly: preset, size, opacity, hardness, ...), smooth (default true: curves through the points; false: straight segments), pressure (constant 0-1). Pressure varies line width and opacity for brushes that respond to it, so give pressure values for expressive pen lines. Up to 500 strokes and 100000 points per call, all one undo step. Eraser/smudge/blur presets work as strokes too. Honors the selection, symmetry, alpha lock and locked layers. hand (per stroke or for all) makes exact point lists look hand drawn: {wobble: px of sideways wander, pressure 0-1: unevenness, passes 1-5, seed} or true; use passes 2-4 with low opacity for construction and rough sketch, 1 pass and small wobble for line art. Method: construction before detail (gesture line, head and ribcage and pelvis volumes, limb axes, perspective horizon), then silhouette and composition, rough sketch, refined sketch, line art with heavier weight on shadow side and outer contour, flat colors from a small palette, one light direction for shadows then highlights, details last. After each stage call draw_view, check proportions, pose, perspective, line quality and color, and fix mistakes with eraser or undo before going on.",
        r##"{"strokes":{"type":"array","minItems":1,"maxItems":500,"items":{"type":"object","properties":{"points":{"type":"array","items":{"type":"array","items":{"type":"number"},"minItems":2,"maxItems":3,"description":"[x, y] or [x, y, pressure 0-1]"}},"color":{"description":"A color: \"#rrggbb\", \"#rrggbbaa\", a name (red, blue, ...), {r,g,b,a} 0-255, {h (0-360), s, v (0-1)} or [r,g,b]."},"brush":{"type":"object"},"smooth":{"type":"boolean"},"pressure":{"type":"number","minimum":0,"maximum":1},"preset":{"type":"string","description":"A brush preset name from draw_brush list (e.g. G-Pen, Pencil, Watercolor, Airbrush, Eraser, Smudge)."},"kind":{"enum":["paint","eraser","smudge","blur"]},"eraser":{"type":"boolean","description":"Shortcut for kind eraser."},"tip":{"enum":["round","square","bristle"]},"size":{"type":"number","minimum":0.5,"maximum":1000,"description":"Diameter in canvas pixels."},"opacity":{"type":"number","minimum":0,"maximum":1,"description":"Stroke opacity cap 0-1."},"flow":{"type":"number","minimum":0,"maximum":1,"description":"Per-dab strength 0-1; low builds up gradually."},"hardness":{"type":"number","minimum":0,"maximum":1,"description":"0 soft edge .. 1 hard edge."},"spacing":{"type":"number","minimum":0.01,"maximum":5,"description":"Distance between dabs as a fraction of the size."},"angle":{"type":"number","description":"Tip rotation in degrees."},"angle_follow":{"type":"boolean","description":"Tip turns to follow the stroke direction."},"roundness":{"type":"number","minimum":0.05,"maximum":1,"description":"Minor/major axis 0.05-1."},"scatter":{"type":"number","minimum":0,"maximum":5,"description":"Random dab offset as a fraction of the size."},"count":{"type":"integer","minimum":1,"maximum":40,"description":"Dabs per spacing step (spray)."},"size_jitter":{"type":"number","minimum":0,"maximum":1},"opacity_jitter":{"type":"number","minimum":0,"maximum":1},"angle_jitter":{"type":"number","minimum":0,"maximum":1},"pressure_size":{"type":"number","minimum":0,"maximum":1,"description":"How much pressure changes size 0-1."},"pressure_opacity":{"type":"number","minimum":0,"maximum":1,"description":"How much pressure changes opacity 0-1."},"min_size":{"type":"number","minimum":0,"maximum":1,"description":"Smallest size factor at zero pressure."},"stabilization":{"type":"number","minimum":0,"maximum":1,"description":"Smoothing of the pointer 0-1 (live drawing)."},"taper_start":{"type":"number","minimum":0,"maximum":1,"description":"Thin the stroke start 0-1."},"taper_end":{"type":"number","minimum":0,"maximum":1,"description":"Thin the stroke end 0-1."},"grain":{"type":"number","minimum":0,"maximum":1,"description":"Paper-grain texture strength 0-1."},"grain_scale":{"type":"number","minimum":0.5,"maximum":64,"description":"Grain cell size in px."},"mix":{"type":"number","minimum":0,"maximum":1,"description":"Mix with canvas color 0-1 (oil, watercolor)."}},"required":["points"]}},"layer":{"description":"A layer: its index (0 = bottom) or its name. Omit to use the active layer."},"smooth":{"type":"boolean"},"hand":{"description":"Hand-drawn variation for all strokes: true or {wobble, pressure, passes, seed}. A stroke's own hand overrides it."}}"##, ["strokes"]),
    tool!("draw_shape", Draw, true, false,
        "Refused unless person_asked_for_shapes is true. Only for geometric objects the person asks for (boxes, UI, diagrams). Never build illustrations or characters from shapes; paint them with draw_stroke. Draws geometric shapes with the working brush (outline) and/or a solid fill. Each shape has a type: line {from,to}, polyline {points, closed?}, rect {x,y,width,height,radius?}, ellipse {cx,cy,rx,ry} or {x,y,width,height}, polygon {points}, regular_polygon {cx,cy,radius,sides,rotation?}, star {cx,cy,radius,points,inner_ratio?,rotation?}, bezier {points: 4 points (start, control, control, end) or 3n+1 for a chain, closed?}. Options per shape: fill (a color: solid, anti-aliased fill of a closed shape), fill_opacity, stroke (default true), color (outline color), and brush overrides (size, preset, ...). Up to 500 shapes per call, one undo step.",
        r##"{"person_asked_for_shapes":{"type":"boolean"},"shapes":{"type":"array","minItems":1,"maxItems":500,"items":{"type":"object","properties":{"type":{"enum":["line","polyline","rect","ellipse","polygon","regular_polygon","star","bezier"]},"from":{"type":"array","items":{"type":"number"},"minItems":2,"maxItems":2,"description":"[x, y]"},"to":{"type":"array","items":{"type":"number"},"minItems":2,"maxItems":2,"description":"[x, y]"},"points":{"type":"array","items":{"type":"array","items":{"type":"number"},"minItems":2,"maxItems":2,"description":"[x, y]"}},"closed":{"type":"boolean"},"x":{"type":"number"},"y":{"type":"number"},"width":{"type":"number"},"height":{"type":"number"},"radius":{"type":"number"},"cx":{"type":"number"},"cy":{"type":"number"},"rx":{"type":"number"},"ry":{"type":"number"},"sides":{"type":"integer"},"inner_ratio":{"type":"number"},"rotation":{"type":"number"},"fill":{"description":"A color: \"#rrggbb\", \"#rrggbbaa\", a name (red, blue, ...), {r,g,b,a} 0-255, {h (0-360), s, v (0-1)} or [r,g,b]."},"fill_opacity":{"type":"number","minimum":0,"maximum":1},"stroke":{"type":"boolean"},"color":{"description":"A color: \"#rrggbb\", \"#rrggbbaa\", a name (red, blue, ...), {r,g,b,a} 0-255, {h (0-360), s, v (0-1)} or [r,g,b]."},"brush":{"type":"object"},"preset":{"type":"string","description":"A brush preset name from draw_brush list (e.g. G-Pen, Pencil, Watercolor, Airbrush, Eraser, Smudge)."},"kind":{"enum":["paint","eraser","smudge","blur"]},"eraser":{"type":"boolean","description":"Shortcut for kind eraser."},"tip":{"enum":["round","square","bristle"]},"size":{"type":"number","minimum":0.5,"maximum":1000,"description":"Diameter in canvas pixels."},"opacity":{"type":"number","minimum":0,"maximum":1,"description":"Stroke opacity cap 0-1."},"flow":{"type":"number","minimum":0,"maximum":1,"description":"Per-dab strength 0-1; low builds up gradually."},"hardness":{"type":"number","minimum":0,"maximum":1,"description":"0 soft edge .. 1 hard edge."},"spacing":{"type":"number","minimum":0.01,"maximum":5,"description":"Distance between dabs as a fraction of the size."},"angle":{"type":"number","description":"Tip rotation in degrees."},"angle_follow":{"type":"boolean","description":"Tip turns to follow the stroke direction."},"roundness":{"type":"number","minimum":0.05,"maximum":1,"description":"Minor/major axis 0.05-1."},"scatter":{"type":"number","minimum":0,"maximum":5,"description":"Random dab offset as a fraction of the size."},"count":{"type":"integer","minimum":1,"maximum":40,"description":"Dabs per spacing step (spray)."},"size_jitter":{"type":"number","minimum":0,"maximum":1},"opacity_jitter":{"type":"number","minimum":0,"maximum":1},"angle_jitter":{"type":"number","minimum":0,"maximum":1},"pressure_size":{"type":"number","minimum":0,"maximum":1,"description":"How much pressure changes size 0-1."},"pressure_opacity":{"type":"number","minimum":0,"maximum":1,"description":"How much pressure changes opacity 0-1."},"min_size":{"type":"number","minimum":0,"maximum":1,"description":"Smallest size factor at zero pressure."},"stabilization":{"type":"number","minimum":0,"maximum":1,"description":"Smoothing of the pointer 0-1 (live drawing)."},"taper_start":{"type":"number","minimum":0,"maximum":1,"description":"Thin the stroke start 0-1."},"taper_end":{"type":"number","minimum":0,"maximum":1,"description":"Thin the stroke end 0-1."},"grain":{"type":"number","minimum":0,"maximum":1,"description":"Paper-grain texture strength 0-1."},"grain_scale":{"type":"number","minimum":0.5,"maximum":64,"description":"Grain cell size in px."},"mix":{"type":"number","minimum":0,"maximum":1,"description":"Mix with canvas color 0-1 (oil, watercolor)."}},"required":["type"]}},"layer":{"description":"A layer: its index (0 = bottom) or its name. Omit to use the active layer."}}"##, ["shapes"]),
    tool!("draw_fill", Draw, true, false,
        "Fills on the active layer (or `layer`), limited to the selection when there is one. mode: bucket {x,y,tolerance 0-255 default 24,contiguous default true,sample layer|canvas (what to compare: the layer, or everything visible, use canvas to fill inside line art drawn on another layer),expand px default 1 (grows the fill under line edges),color,opacity}; all {color,opacity} (fill the layer or selection); clear (erase the layer or selection); gradient {kind linear|radial,from [x,y],to [x,y],stops [{pos 0-1,color}] or colors [c1,c2,...] (default: drawing color to secondary color),opacity}.",
        r##"{"mode":{"enum":["bucket","all","clear","gradient"]},"x":{"type":"integer"},"y":{"type":"integer"},"tolerance":{"type":"integer","minimum":0,"maximum":255},"contiguous":{"type":"boolean"},"sample":{"enum":["layer","canvas"]},"expand":{"type":"integer","minimum":0,"maximum":32},"color":{"description":"A color: \"#rrggbb\", \"#rrggbbaa\", a name (red, blue, ...), {r,g,b,a} 0-255, {h (0-360), s, v (0-1)} or [r,g,b]."},"opacity":{"type":"number","minimum":0,"maximum":1},"kind":{"enum":["linear","radial"]},"from":{"type":"array","items":{"type":"number"},"minItems":2,"maxItems":2,"description":"[x, y]"},"to":{"type":"array","items":{"type":"number"},"minItems":2,"maxItems":2,"description":"[x, y]"},"stops":{"type":"array","items":{"type":"object","properties":{"pos":{"type":"number"},"color":{"description":"A color: \"#rrggbb\", \"#rrggbbaa\", a name (red, blue, ...), {r,g,b,a} 0-255, {h (0-360), s, v (0-1)} or [r,g,b]."}}}},"colors":{"type":"array","items":{"description":"A color: \"#rrggbb\", \"#rrggbbaa\", a name (red, blue, ...), {r,g,b,a} 0-255, {h (0-360), s, v (0-1)} or [r,g,b]."}},"layer":{"description":"A layer: its index (0 = bottom) or its name. Omit to use the active layer."}}"##, []),
    tool!("draw_select", Draw, true, false,
        "Selections limit every drawing tool, fill, filter and transform to an area. action: rect {x,y,width,height}, ellipse {x,y,width,height}, polygon {points} (lasso), wand {x,y,tolerance default 32,contiguous,sample layer|canvas} (magic wand), all, none, invert, feather {amount px}, grow {amount}, shrink {amount}, info. mode combines with the existing selection: replace (default), add, subtract, intersect. The selection is undoable.",
        r##"{"action":{"enum":["rect","ellipse","polygon","wand","all","none","invert","feather","grow","shrink","info"]},"mode":{"enum":["replace","add","subtract","intersect"]},"x":{"type":"number"},"y":{"type":"number"},"width":{"type":"number"},"height":{"type":"number"},"points":{"type":"array","items":{"type":"array","items":{"type":"number"},"minItems":2,"maxItems":2,"description":"[x, y]"}},"tolerance":{"type":"integer"},"contiguous":{"type":"boolean"},"sample":{"enum":["layer","canvas"]},"amount":{"type":"integer"},"layer":{"description":"A layer: its index (0 = bottom) or its name. Omit to use the active layer."}}"##, ["action"]),
    tool!("draw_filter", Draw, true, false,
        "Applies an effect to the active layer (or `layer`), inside the selection when there is one. filter: gaussian_blur {radius}, motion_blur {angle,distance}, sharpen {amount,radius}, brightness_contrast {brightness -1..1,contrast -1..1}, hue_saturation {hue degrees,saturation -1..1,lightness -1..1}, invert, grayscale, posterize {levels}, threshold {level 0-255}, levels {black,white 0-1,gamma}, noise {amount 0-1}, pixelate {size}.",
        r##"{"filter":{"enum":["gaussian_blur","motion_blur","sharpen","brightness_contrast","hue_saturation","invert","grayscale","posterize","threshold","levels","noise","pixelate"]},"radius":{"type":"number"},"angle":{"type":"number"},"distance":{"type":"number"},"amount":{"type":"number"},"brightness":{"type":"number"},"contrast":{"type":"number"},"hue":{"type":"number"},"saturation":{"type":"number"},"lightness":{"type":"number"},"levels":{"type":"integer"},"level":{"type":"integer"},"black":{"type":"number"},"white":{"type":"number"},"gamma":{"type":"number"},"size":{"type":"integer"},"layer":{"description":"A layer: its index (0 = bottom) or its name. Omit to use the active layer."}}"##, ["filter"]),
    tool!("draw_transform", Draw, true, false,
        "Moves, rotates, scales or flips the active layer's content (or `layer`); with a selection, only the selected pixels move and the selection moves with them. op: move {dx,dy}, rotate {degrees,pivot}, scale {scale or sx,sy,pivot}, flip {direction horizontal|vertical}. The pivot defaults to the selection center, else the canvas center. smooth (bilinear) defaults to true for rotate and scale.",
        r##"{"op":{"enum":["move","rotate","scale","flip"]},"dx":{"type":"number"},"dy":{"type":"number"},"degrees":{"type":"number"},"scale":{"type":"number"},"sx":{"type":"number"},"sy":{"type":"number"},"pivot":{"type":"array","items":{"type":"number"},"minItems":2,"maxItems":2,"description":"[x, y]"},"direction":{"enum":["horizontal","vertical"]},"smooth":{"type":"boolean"},"layer":{"description":"A layer: its index (0 = bottom) or its name. Omit to use the active layer."}}"##, ["op"]),
    tool!("draw_edit", Draw, true, false,
        "History and clipboard. action: undo {steps}, redo {steps}, copy (the active layer, or the selection of it), cut, paste {dx,dy,name} (as a new layer, optionally offset), delete (erase the layer or selection content). Every other draw_* call is exactly one undo step.",
        r##"{"action":{"enum":["undo","redo","copy","cut","paste","delete"]},"steps":{"type":"integer","minimum":1,"maximum":200},"dx":{"type":"number"},"dy":{"type":"number"},"name":{"type":"string"},"layer":{"description":"A layer: its index (0 = bottom) or its name. Omit to use the active layer."}}"##, ["action"]),
    tool!("draw_symmetry", Draw, true, false,
        "Mirror drawing: mode none, horizontal (left/right across the canvas center), vertical, both, or radial {count 2-16} (rotated copies around the center). Applies to strokes and shapes. mode get reports the current setting.",
        r##"{"mode":{"enum":["none","horizontal","vertical","both","radial","get"]},"count":{"type":"integer","minimum":2,"maximum":16}}"##, ["mode"]),
    tool!("motion_info", Motion, false, false,
        "Motion X (video editing) state: project, scene size/fps/duration, layer count, undo state, autosave, units, and that no rendering engine is connected (nothing is previewed or exported as video). presets:true also lists layer types, property names, easings and animation presets. Only works while motion_x is the active workspace.",
        r##"{"presets":{"type":"boolean"}}"##, []),
    tool!("motion_project", Motion, true, true,
        "Motion X project. action: new {title,name,width,height,fps,duration (ms),bgcolor}, open {name | path | data (scene XML)}, save {path?} (AbsentMotion scene XML), settings {title,width,height,fps,duration,bgcolor}, undo, redo, bookmark_add {t ms}, bookmark_remove {t}, export_xml, list. Files stay inside the Motion X folder or files picked on screen. Only works while motion_x is the active workspace.",
        r##"{"action":{"enum":["new","open","save","settings","undo","redo","bookmark_add","bookmark_remove","export_xml","list"]},"title":{"type":"string"},"name":{"type":"string"},"path":{"type":"string"},"data":{"type":"string"},"width":{"type":"integer"},"height":{"type":"integer"},"fps":{"type":"integer"},"duration":{"type":"integer"},"bgcolor":{"type":"string"},"t":{"type":"integer"}}"##, ["action"]),
    tool!("motion_layers", Motion, true, false,
        "Layers on the timeline (times in ms). action: list, get {layer} (properties, effects, XML), shapes (built-in shape names), add {type shape|text|image|video|audio|null|camera|light, label, start, end, x, y, width, height, fill, shape, text, font_size, color, align, media, parent, index} or add {layers:[...]} for many at once, update {layer,label,start,end,hidden,text,font_size,font,align,wrap_width,parent}, delete, duplicate, move {index}, split {at ms; layers without keyframes}, trim {start,end}.",
        r##"{"action":{"enum":["list","get","shapes","add","update","delete","duplicate","move","split","trim"]},"layer":{"description":"A layer: its id (number), its label, or {index}."},"layers":{"type":"array","maxItems":200},"type":{"type":"string"},"label":{"type":"string"},"start":{"type":"integer"},"end":{"type":"integer"},"x":{"type":"number"},"y":{"type":"number"},"width":{"type":"number"},"height":{"type":"number"},"fill":{"type":"string"},"shape":{"type":"string"},"text":{"type":"string"},"font_size":{"type":"number"},"font":{"type":"string"},"color":{"type":"string"},"align":{"enum":["left","center","right"]},"wrap_width":{"type":"number"},"media":{"type":"string"},"opacity":{"type":"number"},"parent":{},"index":{"type":"integer"},"at":{"type":"integer"},"hidden":{"type":"boolean"}}"##, ["action"]),
    tool!("motion_props", Motion, true, false,
        "Read or set layer properties: location [x,y], scale [x,y], rotation, pivot, skew, opacity 0..1, fillColor, gain, property.<name>, effect.<effect>.<param>. action get {layer,property}; set {layer,property,value} or {layer,values:{property:value}}. Pass at (seconds from layer start) to write a keyframe instead of a static value.",
        r##"{"action":{"enum":["get","set"]},"layer":{"description":"A layer: its id (number), its label, or {index}."},"property":{"type":"string"},"value":{},"values":{"type":"object"},"at":{"type":"number"},"easing":{"type":"string"}}"##, ["action", "layer"]),
    tool!("motion_keys", Motion, true, false,
        "Keyframes (t in seconds from the layer start). action: list {layer, property?}, add {property, t, value, easing} or add {property, keys:[{t,value,easing}]}, remove {property,t}, clear {property, value?}. easing e.g. 'cubicBezier 0.42 0 0.58 1', 'bounce 0.3 0.8'.",
        r##"{"action":{"enum":["list","add","remove","clear"]},"layer":{"description":"A layer: its id (number), its label, or {index}."},"property":{"type":"string"},"t":{"type":"number"},"value":{},"easing":{"type":"string"},"keys":{"type":"array","maxItems":1000}}"##, ["action", "layer"]),
    tool!("motion_effects", Motion, true, false,
        "Effects and filters on a layer (from AbsentMotion's 253-effect catalog; find them with motion_catalog). action: list, add {effect, params:{id:value}, position}, set {effect (id or position), params, at?, easing?}, remove, move {effect,position}, hide, show.",
        r##"{"action":{"enum":["list","add","set","remove","move","hide","show"]},"layer":{"description":"A layer: its id (number), its label, or {index}."},"effect":{"description":"Effect id/name, or its position on the layer."},"params":{"type":"object"},"position":{"type":"integer"},"at":{"type":"number"},"easing":{"type":"string"}}"##, ["action", "layer"]),
    tool!("motion_catalog", Motion, false, false,
        "Search the effect catalog: action search {query, category, limit} (default), get {id} (parameters with types, defaults, ranges, options), categories.",
        r##"{"action":{"enum":["search","get","categories"]},"query":{"type":"string"},"category":{"type":"string"},"limit":{"type":"integer"},"id":{"type":"string"}}"##, []),
    tool!("motion_animate", Motion, true, false,
        "Animation presets written as normal keyframes: fade_in, fade_out, slide_in, slide_out (direction), zoom_in, zoom_out, pop, spin (amount=turns), pulse (count, amount), shake (amount px), float (amount, count), blink (count), beat (jedag-jedug zoom punches: bpm, amount), slow_zoom (cinematic push over the whole layer). layer or layers[], duration and delay ms, stagger ms between layers, replace:true to overwrite existing keyframes.",
        r##"{"preset":{"type":"string"},"layer":{"description":"A layer: its id (number), its label, or {index}."},"layers":{"type":"array"},"duration":{"type":"integer"},"delay":{"type":"integer"},"stagger":{"type":"integer"},"direction":{"enum":["left","right","up","down"]},"distance":{"type":"number"},"amount":{"type":"number"},"count":{"type":"integer"},"bpm":{"type":"number"},"replace":{"type":"boolean"}}"##, ["preset"]),
    tool!("motion_media", Motion, true, true,
        "Images, video and audio of the project. action: list, import {path (inside the Motion X or drawings folder, or a file picked on screen) | data (base64) + name with extension, duration_ms for mp3}, remove {name}. png, jpg, mp4, m4a, mov, wav, mp3. Then add it with motion_layers add {type image|video|audio, media:name}.",
        r##"{"action":{"enum":["list","import","remove"]},"path":{"type":"string"},"data":{"type":"string"},"name":{"type":"string"},"duration_ms":{"type":"integer"}}"##, ["action"]),
    tool!("motion_view", Motion, false, false,
        "See the project as a PNG. source timeline (default; bars, keyframes, playhead) or layout (positions, sizes and opacity of layers at time t ms). It is NOT a video render: effects, rotation, fonts and media pixels are not drawn.",
        r##"{"source":{"enum":["timeline","layout"]},"t":{"type":"integer"},"max_size":{"type":"integer","minimum":64,"maximum":1600}}"##, []),
];

/// Tools that require native disk/plugin access are hidden on `wasm32`.
pub fn available_on_target(name: &str) -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        !matches!(
            name,
            "file_sync_status"
                | "file_sync_diff"
                | "file_sync_attach"
                | "file_sync_apply"
                | "file_sync_detach"
                | "insert_model"
                | "apply_project"
                | "load_plugin"
                | "reload_plugin"
                | "unload_plugin"
                | "list_plugins"
                | "profile_diff"
                | "send_input"
                | "open_place"
                | "save_place"
                | "upload_asset"
                | "upload_assets"
        )
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = name;
        true
    }
}

pub fn find(name: &str) -> Option<&'static ToolDef> {
    TOOLS.iter().find(|t| t.name == name && available_on_target(t.name))
}

/// The `tools/list` entries.
pub fn list() -> Vec<J> {
    TOOLS
        .iter()
        .filter(|t| available_on_target(t.name))
        .map(|t| {
            let props: J = serde_json::from_str(&t.props.replace("PATH", PATH).replace("VEC3", r#"{"type":"array","items":{"type":"number"},"minItems":3,"maxItems":3}"#)).expect("tool schema JSON");
            let mut schema = json!({ "type": "object", "properties": props });
            if !t.required.is_empty() {
                schema["required"] = json!(t.required);
            }
            json!({
                "name": t.name,
                "description": format!("[{}] {}", t.group.key(), t.description),
                "inputSchema": schema,
                "annotations": {
                    "readOnlyHint": !t.write,
                    "destructiveHint": t.write,
                    "openWorldHint": matches!(t.group, Group::Live | Group::Places),
                },
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_schema_parses_and_names_are_unique() {
        let list = list();
        assert_eq!(list.len(), TOOLS.len());
        let mut names: Vec<&str> = TOOLS.iter().map(|t| t.name).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), TOOLS.len());
        for t in &list {
            let props = t["inputSchema"]["properties"].as_object().unwrap();
            for r in t["inputSchema"]["required"].as_array().into_iter().flatten() {
                assert!(props.contains_key(r.as_str().unwrap()), "{}: required {r} isn't a property", t["name"]);
            }
        }
        // Read tools never write; live tools are the live group's.
        assert!(TOOLS.iter().filter(|t| t.group == Group::Read).all(|t| !t.write && !t.doc_write));
        assert!(find("team_create_commit_drafts").is_some_and(|t| t.group == Group::Live));
    }
}
