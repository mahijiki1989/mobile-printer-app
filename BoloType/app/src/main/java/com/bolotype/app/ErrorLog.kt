package com.bolotype.app

import android.content.Context
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

/** The last errors, kept in a small file so the setup screen can show them (nothing leaves the phone). */
object ErrorLog {
    private fun file(c: Context) = File(c.filesDir, "errors.txt")

    @Synchronized
    fun add(c: Context, msg: String) {
        val f = file(c)
        val old = if (f.exists()) f.readLines().takeLast(30) else emptyList()
        val t = SimpleDateFormat("dd MMM HH:mm:ss", Locale.US).format(Date())
        f.writeText((old + "$t  $msg").joinToString("\n"))
    }

    fun read(c: Context): String = file(c).let { if (it.exists()) it.readText() else "" }

    fun clear(c: Context) { file(c).delete() }
}
