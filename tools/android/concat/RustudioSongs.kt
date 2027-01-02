// SPDX-License-Identifier: AGPL-3.0-or-later
package app.concat.editor

import java.io.File
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import java.net.URLEncoder
import org.json.JSONObject

/**
 * Songs under open licences, found through Openverse (Jamendo, Wikimedia,
 * Freesound). Only licences that allow the song in an edited video are asked
 * for. Calls block: run them off the main thread.
 */
object RustudioSongs {
    private const val API = "https://api.openverse.org/v1/audio/"
    private const val LIMIT = 40L * 1024 * 1024

    data class Song(
        val id: String,
        val title: String,
        val creator: String,
        val license: String,
        val seconds: Int,
        val url: String,
        val type: String,
        val credit: String,
    ) {
        fun json(): JSONObject = JSONObject()
            .put("id", id).put("title", title).put("creator", creator)
            .put("license", license).put("seconds", seconds).put("credit", credit)
    }

    private fun open(url: String): HttpURLConnection {
        val connection = URL(url).openConnection() as HttpURLConnection
        connection.connectTimeout = 15_000
        connection.readTimeout = 30_000
        connection.setRequestProperty("User-Agent", "RuStudio (https://github.com/kenza11-star/Rustudio-SI)")
        val code = connection.responseCode
        if (code == 429) throw IOException("The song catalogue is busy (too many requests). Try again in a minute.")
        if (code !in 200..299) throw IOException("The song catalogue answered $code")
        return connection
    }

    private fun fetch(url: String): JSONObject =
        JSONObject(open(url).inputStream.bufferedReader().use { it.readText() })

    private fun song(o: JSONObject): Song {
        fun text(key: String) = if (o.isNull(key)) "" else o.optString(key)
        return Song(
            id = text("id"),
            title = text("title").ifEmpty { "Untitled" },
            creator = text("creator").ifEmpty { "Unknown" },
            license = "CC ${text("license").uppercase()} ${text("license_version")}".trim(),
            seconds = (o.optLong("duration", 0) / 1000).toInt(),
            url = text("url"),
            type = text("filetype"),
            credit = text("attribution"),
        )
    }

    fun search(query: String, page: Int): List<Song> {
        val q = URLEncoder.encode(query.trim(), "UTF-8")
        val found = fetch("$API?q=$q&page=${page.coerceIn(1, 12)}&page_size=20&category=music&license_type=modification")
            .getJSONArray("results")
        return (0 until found.length()).map { song(found.getJSONObject(it)) }.filter { it.url.startsWith("https://") }
    }

    fun one(id: String): Song {
        require(id.matches(Regex("[0-9a-fA-F-]{36}"))) { "not a song id: $id" }
        return song(fetch("$API$id/"))
    }

    /** Saves the song into [folder], with its credit line beside it. */
    fun download(song: Song, folder: File): File {
        val type = song.type.lowercase().takeIf { it in setOf("mp3", "ogg", "wav", "flac", "m4a") } ?: "mp3"
        val name = "${song.title} - ${song.creator}".replace(Regex("[^A-Za-z0-9 ._-]"), "_").take(80)
        folder.mkdirs()
        val target = File(folder, "$name ${song.id.take(8)}.$type")
        if (target.length() > 0) return target
        require(song.url.startsWith("https://")) { "the song has no safe download address" }
        val part = File(folder, target.name + ".part")
        try {
            open(song.url).inputStream.use { input ->
                part.outputStream().use { output ->
                    val buffer = ByteArray(1 shl 16)
                    var total = 0L
                    while (true) {
                        val read = input.read(buffer)
                        if (read < 0) break
                        total += read
                        if (total > LIMIT) throw IOException("The song file is over 40 MB")
                        output.write(buffer, 0, read)
                    }
                }
            }
            if (part.length() == 0L || !part.renameTo(target)) throw IOException("The download came out empty")
        } finally {
            part.delete()
        }
        File(folder, target.nameWithoutExtension + ".credit.txt").writeText(song.credit)
        return target
    }
}
