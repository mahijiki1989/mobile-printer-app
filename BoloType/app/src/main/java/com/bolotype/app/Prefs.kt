package com.bolotype.app

import android.content.Context

/** Language modes: Hindi, English, or auto-detect between the two. */
enum class LangMode(val code: String, val label: String, val short: String) {
    HINDI("hi", "हिंदी", "हि"),
    ENGLISH("en", "English", "EN"),
    AUTO("auto", "Auto (हि/EN)", "A");

    fun next(): LangMode = entries[(ordinal + 1) % entries.size]

    companion object {
        fun of(code: String?): LangMode = entries.firstOrNull { it.code == code } ?: HINDI
    }
}

object Prefs {
    private const val FILE = "bolo"

    private fun sp(c: Context) = c.getSharedPreferences(FILE, Context.MODE_PRIVATE)

    fun langMode(c: Context): LangMode = LangMode.of(sp(c).getString("lang_mode", LangMode.HINDI.code))
    fun setLangMode(c: Context, m: LangMode) = sp(c).edit().putString("lang_mode", m.code).apply()

    /** The language of the last auto-detected dictation: the fallback for the next one. */
    fun lastAutoLang(c: Context): String = sp(c).getString("last_auto", "hi") ?: "hi"
    fun setLastAutoLang(c: Context, l: String) = sp(c).edit().putString("last_auto", l).apply()

    fun bubbleX(c: Context): Int = sp(c).getInt("bubble_x", -1)
    fun bubbleY(c: Context): Int = sp(c).getInt("bubble_y", 400)
    fun setBubblePos(c: Context, x: Int, y: Int) = sp(c).edit().putInt("bubble_x", x).putInt("bubble_y", y).apply()

    /** Engine: false = TinyASR (offline, default), true = the phone's Google speech recognizer. */
    fun useGoogle(c: Context): Boolean = sp(c).getBoolean("google", false)
    fun setUseGoogle(c: Context, on: Boolean) = sp(c).edit().putBoolean("google", on).apply()

    fun bubbleWanted(c: Context): Boolean = sp(c).getBoolean("bubble_on", false)
    fun setBubbleWanted(c: Context, on: Boolean) = sp(c).edit().putBoolean("bubble_on", on).apply()
}
