// SPDX-License-Identifier: AGPL-3.0-or-later
package app.concat.editor

import android.content.Context
import android.util.Base64
import java.io.File
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.flow.MutableSharedFlow
import org.json.JSONArray
import org.json.JSONObject

/**
 * How RuStudio's MCP tool reaches the engine the editor screens use. Concat's
 * requests go straight through; `rustudio.*` ones handle the phone's files.
 */
object RustudioBridge {
    /** Project folders an agent has just changed, for an open editor to show. */
    val changed = MutableSharedFlow<String>(extraBufferCapacity = 64, onBufferOverflow = BufferOverflow.DROP_OLDEST)

    private val edits = setOf(
        "edit.apply", "edit.undo", "edit.redo", "project.setVideo", "media.import",
        "captions.place", "captions.edit", "captions.import",
        "clips.freeze", "clips.replace", "clips.reverse", "clips.useReversed",
    )
    private val media = setOf("png", "jpg", "jpeg", "webp", "gif", "mp4", "mov", "webm", "mkv", "mp3", "m4a", "wav", "aac", "ogg", "flac", "srt")

    @JvmStatic
    fun call(context: Context, request: ByteArray): ByteArray {
        val app = context.applicationContext as ConcatApplication
        val reply = try {
            answer(app, JSONObject(String(request, Charsets.UTF_8)))
        } catch (error: Exception) {
            JSONObject().put("error", JSONObject().put("code", "failed").put("message", error.message ?: error.toString()))
        }
        return reply.toString().toByteArray(Charsets.UTF_8)
    }

    private fun answer(app: ConcatApplication, request: JSONObject): JSONObject {
        val method = request.optString("method")
        if (method.startsWith("rustudio.")) return JSONObject().put("result", files(app, method, request))
        var frame: String? = null
        if (method == "preview.frame") {
            frame = request.optString("output").ifEmpty { File(app.cacheDir, "mcp-frame.png").absolutePath }
            File(frame).delete()
            request.put("output", frame)
        }
        // A new project needs a folder to be made in; agents need not know it.
        if (method == "project.create" && request.optString("location").isEmpty()) {
            request.put("location", app.projectsDir.absolutePath)
        }
        val reply = JSONObject(app.engine.getOrThrow().call(request.toString()))
        if (!reply.has("error")) {
            if (method in edits) changed.tryEmit(request.optString("path"))
            if (frame != null) reply.put("frame", frame)
        }
        return reply
    }

    private fun roots(app: ConcatApplication): List<File> =
        listOfNotNull(app.filesDir, app.getExternalFilesDir(null))

    private fun inside(app: ConcatApplication, file: File): Boolean =
        roots(app).any { file.canonicalPath.startsWith(it.canonicalPath + File.separator) }

    private fun named(name: String): String {
        val safe = File(name).name.replace(Regex("[^A-Za-z0-9 ._-]"), "_")
        require(safe.substringAfterLast('.', "").lowercase() in media) { "not a media file name: $name" }
        return safe
    }

    private fun files(app: ConcatApplication, method: String, request: JSONObject): JSONObject = when (method) {
        "rustudio.files" -> {
            val found = JSONArray()
            roots(app).asSequence()
                .flatMap { it.walkTopDown().maxDepth(8) }
                .filter { it.isFile && it.extension.lowercase() in media }
                .sortedByDescending { it.lastModified() }
                .take(200)
                .forEach { found.put(JSONObject().put("path", it.absolutePath).put("bytes", it.length())) }
            JSONObject()
                .put("files", found)
                .put("projectsDir", app.projectsDir.absolutePath)
                .put("mediaDir", app.mediaDir.absolutePath)
                .put("exportsDir", File(app.mediaDir.parentFile, "exports").apply { mkdirs() }.absolutePath)
        }
        "rustudio.write" -> {
            val file = File(app.mediaDir, named(request.getString("name")))
            val bytes = Base64.decode(request.getString("data"), Base64.DEFAULT)
            if (request.optBoolean("append")) file.appendBytes(bytes) else file.writeBytes(bytes)
            JSONObject().put("path", file.absolutePath).put("bytes", file.length())
        }
        "rustudio.publish" -> {
            val from = File(request.getString("file"))
            require(from.isFile && inside(app, from)) { "only files made in this app can be published" }
            val folder = File("/storage/emulated/0/Download/rustudio/video").apply { mkdirs() }
            val to = from.copyTo(File(folder, named(from.name)), overwrite = true)
            JSONObject().put("path", to.absolutePath)
        }
        "rustudio.songs" -> {
            val found = JSONArray()
            RustudioSongs.search(request.getString("q"), request.optInt("page", 1)).forEach { found.put(it.json()) }
            JSONObject().put("songs", found)
        }
        "rustudio.song_get" -> {
            val song = RustudioSongs.one(request.getString("id"))
            val file = RustudioSongs.download(song, app.mediaDir)
            song.json().put("path", file.absolutePath)
        }
        else -> throw IllegalArgumentException("unknown method $method")
    }
}
