#!/usr/bin/env python3
"""Turns a Concat checkout's Android project into the RuStudio APK project.

Usage: assemble.py CONCAT_DIR RUSTUDIO_STAGE

CONCAT_DIR has the engine already built (android-native/build-rust.sh).
RUSTUDIO_STAGE holds lib/<abi>/*.so and assets/ from tools/android/build-apk.sh.
Every edit checks its anchor, so a changed Concat fails here and not on the phone.
"""
import os
import re
import shutil
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

concat, stage = Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve()
here = Path(__file__).resolve().parent
root = here.parents[2]
app = concat / "android-native" / "app"
main = app / "src" / "main"


def sub(path, old, new):
    text = path.read_text()
    if text.count(old) != 1:
        sys.exit(f"{path}: expected one {old!r}, found {text.count(old)}")
    path.write_text(text.replace(old, new))


cargo = (root / "Cargo.toml").read_text()
version = re.search(r'^version = "(.*)"', cargo, re.M).group(1)
major, minor, patch = (int(x) for x in re.split(r"[-+]", version)[0].split("."))
code = int(os.environ.get("ANDROID_VERSION_CODE") or major * 10_000_000 + minor * 100_000 + patch * 1000 + 1)
name = version + os.environ.get("ANDROID_VERSION_NAME_SUFFIX", "")

gradle = app / "build.gradle.kts"
sub(gradle, 'applicationId = "app.concat.editor"', 'applicationId = "io.github.kenza11star.rustudioenhanced"')
sub(gradle, "minSdk = 26", "minSdk = 28")
sub(gradle, "versionCode = concatVersionCode", f"versionCode = {code}")
sub(gradle, "versionName = concatVersion", f'versionName = "{name}"')
java = (root / "tools" / "android" / "java").as_posix()
sub(gradle, "    sourceSets {\n", "    lint { checkReleaseBuilds = false }\n\n    sourceSets {\n")
sub(gradle, 'if (hasEngineBindings) java.srcDir("src/native/java")',
    f'if (hasEngineBindings) java.srcDir("src/native/java")\n            java.srcDir("{java}")')

sub(main / "java/app/concat/editor/ConcatApplication.kt", "private val engine: Result<EngineBridge>", "val engine: Result<EngineBridge>")
shutil.copy(here / "RustudioBridge.kt", main / "java/app/concat/editor/RustudioBridge.kt")

# An open editor shows what an agent changes through MCP.
model = main / "java/app/concat/editor/ui/editor/EditorViewModel.kt"
sub(model, "import app.concat.editor.R\n", "import app.concat.editor.R\nimport app.concat.editor.RustudioBridge\n")
anchor = "        // Scrubs, the latest one only: a drag sends far more than a frame can show.\n"
sub(model, anchor, """        viewModelScope.launch {
            RustudioBridge.changed.collect { changed ->
                if (changed == path) change("MCP") { api.get(path) }
            }
        }
""" + anchor)

# The song menu, under Audio.
for kt in ["RustudioSongs.kt", "RustudioMusic.kt"]:
    shutil.copy(here / kt, main / "java/app/concat/editor" / kt)
anchor = "    /** A picked SubRip file's subtitles as captions where it times them, one undo step (#918). */\n"
sub(model, anchor, """    /** A song already in the app's storage, laid down at the playhead. */
    fun addSong(file: File) {
        change(t(R.string.mediaPane_import)) {
            val after = api.import(path, file.absolutePath)
            val id = after.createdId ?: after.media.firstOrNull { it.path == file.absolutePath || File(it.path).name == file.name }?.id
            if (id == null) after else apply(Commands.addClipsInSequence(listOf(id), _ui.value.position))
        }
    }

""" + anchor)
screen = main / "java/app/concat/editor/ui/editor/EditorScreen.kt"
sub(screen, "import app.concat.editor.ui.components.ToolButton\n",
    "import app.concat.editor.ui.components.ToolButton\nimport app.concat.editor.RustudioMusicDialog\n")
anchor = "    val pickAudio = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris ->\n"
sub(screen, anchor, """    var songMenu by remember { mutableStateOf(false) }
    if (songMenu) RustudioMusicDialog(onDismiss = { songMenu = false }, onPick = { model.addSong(it) })
""" + anchor)
anchor = """addAudio = { pickAudio.launch(arrayOf("audio/*")) },\n"""
sub(screen, anchor, anchor + "                            addSong = { songMenu = true },\n")
sub(screen, "    val addAudio: () -> Unit,\n", "    val addAudio: () -> Unit,\n    val addSong: () -> Unit,\n")
anchor = "                Tool(ConcatIcons.Import, stringResource(R.string.sounds_sounds), onClick = a.addAudio),\n"
sub(screen, anchor, """                Tool(ConcatIcons.Music, "Lagu", onClick = a.addSong),\n""" + anchor)

# RuStudio's native libraries and bundled resources.
for abi in (stage / "lib").iterdir():
    out = main / "jniLibs" / abi.name
    out.mkdir(parents=True, exist_ok=True)
    for lib in abi.glob("*.so"):
        # Concat's build brings its own libc++_shared, from a newer NDK.
        if not (out / lib.name).exists():
            shutil.copy(lib, out / lib.name)
shutil.copytree(stage / "assets", main / "assets", dirs_exist_ok=True)

for density, size in [("mdpi", 48), ("hdpi", 64), ("xhdpi", 128), ("xxhdpi", 128), ("xxxhdpi", 256)]:
    shutil.copy(root / f"assets/icons/rustudio-{size}.png", main / f"res/mipmap-{density}/ic_launcher.png")

# One manifest: RuStudio's app and launcher, plus Concat's screens and services.
A = "http://schemas.android.com/apk/res/android"
ET.register_namespace("android", A)
ours = ET.parse(root / "tools/android/AndroidManifest.xml")
theirs = ET.parse(main / "AndroidManifest.xml")
m, c = ours.getroot(), theirs.getroot()
for key in ["package", f"{{{A}}}versionCode", f"{{{A}}}versionName"]:
    m.attrib.pop(key, None)
m.remove(m.find("uses-sdk"))

have = {p.get(f"{{{A}}}name") for p in m.findall("uses-permission")}
for child in list(c):
    if child.tag == "uses-permission" and child.get(f"{{{A}}}name") not in have:
        m.insert(0, child)
    elif child.tag == "queries":
        m.insert(0, child)

# The song menu lists the phone's songs.
for perm, top in [("android.permission.READ_MEDIA_AUDIO", None), ("android.permission.READ_EXTERNAL_STORAGE", "32")]:
    if not any(p.get(f"{{{A}}}name") == perm for p in m.findall("uses-permission")):
        node = ET.Element("uses-permission", {f"{{{A}}}name": perm})
        if top:
            node.set(f"{{{A}}}maxSdkVersion", top)
        m.insert(0, node)

our_app, their_app = m.find("application"), c.find("application")
our_app.attrib.pop(f"{{{A}}}extractNativeLibs", None)
our_app.set(f"{{{A}}}name", "app.concat.editor.ConcatApplication")
our_app.set(f"{{{A}}}localeConfig", their_app.get(f"{{{A}}}localeConfig"))
for child in list(their_app):
    if child.tag == "activity":
        for f in child.findall("intent-filter"):
            child.remove(f)
        child.set(f"{{{A}}}name", "app.concat.editor.MainActivity")
        child.set(f"{{{A}}}exported", "false")
        child.set(f"{{{A}}}theme", "@android:style/Theme.Material.NoActionBar")
    elif child.tag == "service":
        child.set(f"{{{A}}}name", "app.concat.editor.export.ExportService")
    our_app.append(child)
ours.write(main / "AndroidManifest.xml", encoding="utf-8", xml_declaration=True)
print(f"assembled {name} ({code})")
