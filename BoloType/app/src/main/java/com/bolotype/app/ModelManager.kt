package com.bolotype.app

import android.content.Context
import java.io.File
import java.util.zip.GZIPInputStream

/** Unpacks the gzipped models shipped in assets/models into the app's private storage (once per app version). */
object ModelManager {
    const val HINDI = "hi-mr-ur.tzf"
    const val ENGLISH = "en-ru-uk.tzf"
    const val VAD = "silero_vad.onnx"
    const val LID = "tinylid.bin"
    private val ALL = listOf(HINDI, ENGLISH, VAD, LID)

    fun dir(c: Context) = File(c.filesDir, "models").apply { mkdirs() }

    fun file(c: Context, name: String) = File(dir(c), name)

    /** Makes sure every model is unpacked. Blocking: call off the main thread. */
    fun prepare(c: Context, progress: (String) -> Unit) {
        val version = c.packageManager.getPackageInfo(c.packageName, 0).longVersionCode
        for (name in ALL) {
            val out = file(c, name)
            val stamp = File(dir(c), "$name.stamp")
            if (out.exists() && stamp.exists() && stamp.readText() == version.toString()) continue
            progress(name)
            val tmp = File(dir(c), "$name.tmp")
            // The build tools unpack a .gz asset and drop the extension; accept both forms.
            val plain = runCatching { c.assets.open("models/$name") }.getOrNull()
            val input = plain ?: GZIPInputStream(c.assets.open("models/$name.gz").buffered(1 shl 16), 1 shl 16)
            input.use { src ->
                tmp.outputStream().buffered(1 shl 16).use { src.copyTo(it, 1 shl 16) }
            }
            out.delete()
            if (!tmp.renameTo(out)) throw IllegalStateException("cannot write $out")
            stamp.writeText(version.toString())
        }
    }
}
