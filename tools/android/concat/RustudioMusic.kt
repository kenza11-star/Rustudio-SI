// SPDX-License-Identifier: AGPL-3.0-or-later
package app.concat.editor

import android.Manifest
import android.content.ClipData
import android.content.ClipboardManager
import android.content.ContentUris
import android.content.Context
import android.content.pm.PackageManager
import android.media.MediaPlayer
import android.net.Uri
import android.os.Build
import android.provider.MediaStore
import android.widget.Toast
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import java.io.File
import java.io.IOException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

private data class PhoneSong(val uri: Uri, val name: String, val title: String, val artist: String, val seconds: Int)

private fun phoneSongs(context: Context, query: String): List<PhoneSong> {
    val found = mutableListOf<PhoneSong>()
    val columns = arrayOf(
        MediaStore.Audio.Media._ID,
        MediaStore.Audio.Media.DISPLAY_NAME,
        MediaStore.Audio.Media.TITLE,
        MediaStore.Audio.Media.ARTIST,
        MediaStore.Audio.Media.DURATION,
    )
    context.contentResolver.query(
        MediaStore.Audio.Media.EXTERNAL_CONTENT_URI, columns, null, null,
        "${MediaStore.Audio.Media.DATE_ADDED} DESC",
    )?.use {
        while (it.moveToNext() && found.size < 200) {
            val name = it.getString(1) ?: continue
            val title = it.getString(2) ?: name
            val artist = it.getString(3) ?: ""
            if (query.isNotBlank() && !"$name $title $artist".contains(query.trim(), ignoreCase = true)) continue
            val uri = ContentUris.withAppendedId(MediaStore.Audio.Media.EXTERNAL_CONTENT_URI, it.getLong(0))
            found += PhoneSong(uri, name, title, artist, (it.getLong(4) / 1000).toInt())
        }
    }
    return found
}

private fun time(seconds: Int) = "%d:%02d".format(seconds / 60, seconds % 60)

/** The song menu: search, listen, and put a song on the timeline. */
@Composable
fun RustudioMusicDialog(onDismiss: () -> Unit, onPick: (File) -> Unit) {
    val context = LocalContext.current
    val app = context.applicationContext as ConcatApplication
    val scope = rememberCoroutineScope()
    var online by remember { mutableStateOf(true) }
    var query by remember { mutableStateOf("") }
    var songs by remember { mutableStateOf(emptyList<RustudioSongs.Song>()) }
    var mine by remember { mutableStateOf(emptyList<PhoneSong>()) }
    var busy by remember { mutableStateOf(false) }
    var note by remember { mutableStateOf("Cari judul, genre atau suasana (phonk, epic, lofi).") }
    var playing by remember { mutableStateOf("") }
    val player = remember { arrayOfNulls<MediaPlayer>(1) }

    fun stop() {
        player[0]?.release()
        player[0] = null
        playing = ""
    }
    DisposableEffect(Unit) { onDispose { stop() } }

    fun listen(key: String, set: (MediaPlayer) -> Unit) {
        if (playing == key) return stop()
        stop()
        try {
            val next = MediaPlayer()
            player[0] = next
            set(next)
            next.setOnPreparedListener { it.start() }
            next.setOnCompletionListener { stop() }
            next.prepareAsync()
            playing = key
        } catch (error: Exception) {
            stop()
            note = "Tidak bisa diputar: ${error.message}"
        }
    }

    fun work(job: suspend () -> Unit) {
        if (busy) return
        busy = true
        scope.launch {
            try {
                job()
            } catch (error: Exception) {
                note = "Gagal: ${error.message}"
            }
            busy = false
        }
    }

    fun searchPhone() = work {
        mine = withContext(Dispatchers.IO) { phoneSongs(context, query) }
        note = if (mine.isEmpty()) "Tidak ada lagu yang cocok di HP." else "${mine.size} lagu di HP"
    }

    val permission = if (Build.VERSION.SDK_INT >= 33) Manifest.permission.READ_MEDIA_AUDIO else Manifest.permission.READ_EXTERNAL_STORAGE
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        if (granted) searchPhone() else note = "Izin membaca lagu ditolak."
    }
    fun phone() {
        if (context.checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED) searchPhone() else ask.launch(permission)
    }

    fun search() {
        if (!online) return phone()
        if (query.isBlank()) return
        work {
            note = "Mencari..."
            songs = withContext(Dispatchers.IO) { RustudioSongs.search(query, 1) }
            note = if (songs.isEmpty()) "Tidak ketemu. Coba kata lain." else "Lagu berlisensi bebas. Cantumkan kredit di videomu."
        }
    }

    fun addOnline(song: RustudioSongs.Song) = work {
        note = "Mengunduh ${song.title}..."
        val file = withContext(Dispatchers.IO) { RustudioSongs.download(song, app.mediaDir) }
        val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        clipboard.setPrimaryClip(ClipData.newPlainText("credit", song.credit))
        Toast.makeText(context, "Lagu dipasang. Kredit disalin.", Toast.LENGTH_LONG).show()
        stop()
        onPick(file)
        onDismiss()
    }

    fun addPhone(song: PhoneSong) = work {
        val file = withContext(Dispatchers.IO) {
            val target = File(app.mediaDir, "${System.currentTimeMillis()}-${song.name.replace('/', '_')}")
            val input = context.contentResolver.openInputStream(song.uri) ?: throw IOException("Lagu tidak bisa dibuka")
            input.use { from -> target.outputStream().use { from.copyTo(it, 1 shl 20) } }
            target
        }
        stop()
        onPick(file)
        onDismiss()
    }

    Dialog(onDismissRequest = onDismiss, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Surface(Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.surface) {
            Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("Lagu", Modifier.weight(1f), style = MaterialTheme.typography.titleLarge)
                    TextButton(onClick = onDismiss) { Text("Tutup") }
                }
                Row {
                    TextButton(onClick = { stop(); online = true; note = "Cari judul, genre atau suasana." }) {
                        Text(if (online) "[ Online ]" else "Online")
                    }
                    TextButton(onClick = { stop(); online = false; phone() }) {
                        Text(if (online) "Di HP" else "[ Di HP ]")
                    }
                }
                Row(verticalAlignment = Alignment.CenterVertically) {
                    OutlinedTextField(query, { query = it }, Modifier.weight(1f), singleLine = true, label = { Text("Cari lagu") })
                    TextButton(onClick = { search() }) { Text("Cari") }
                }
                if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
                Text(note, style = MaterialTheme.typography.bodySmall)
                LazyColumn(Modifier.fillMaxWidth().weight(1f)) {
                    if (online) {
                        items(songs, key = { it.id }) { song ->
                            SongRow(song.title, "${song.creator} - ${time(song.seconds)} - ${song.license}", playing == song.id,
                                onListen = { listen(song.id) { it.setDataSource(song.url) } }, onAdd = { addOnline(song) })
                        }
                    } else {
                        items(mine, key = { it.uri.toString() }) { song ->
                            SongRow(song.title, "${song.artist} - ${time(song.seconds)}", playing == song.uri.toString(),
                                onListen = { listen(song.uri.toString()) { it.setDataSource(context, song.uri) } }, onAdd = { addPhone(song) })
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun SongRow(title: String, about: String, playing: Boolean, onListen: () -> Unit, onAdd: () -> Unit) {
    Row(Modifier.fillMaxWidth().clickable(onClick = onListen).padding(vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Text(title, maxLines = 1, style = MaterialTheme.typography.bodyLarge)
            Text(about, maxLines = 1, style = MaterialTheme.typography.bodySmall)
        }
        TextButton(onClick = onListen) { Text(if (playing) "Stop" else "Putar") }
        TextButton(onClick = onAdd) { Text("Pakai") }
    }
}
