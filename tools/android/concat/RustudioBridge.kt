// SPDX-License-Identifier: AGPL-3.0-or-later
package app.concat.editor

import android.content.Context

/** How RuStudio's MCP tool reaches the engine the editor screens use. */
object RustudioBridge {
    @JvmStatic
    fun call(context: Context, request: ByteArray): ByteArray {
        val app = context.applicationContext as ConcatApplication
        val reply = app.engine.getOrThrow().call(String(request, Charsets.UTF_8))
        return reply.toByteArray(Charsets.UTF_8)
    }
}
