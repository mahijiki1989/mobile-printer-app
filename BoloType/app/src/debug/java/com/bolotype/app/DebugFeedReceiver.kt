package com.bolotype.app

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.util.Log

/** adb shell am broadcast -a com.bolotype.app.DEBUG_WAV -n com.bolotype.app/.DebugFeedReceiver --es wav /data/local/tmp/x.wav [--es lang hi|en|auto] [--ez start true] */
class DebugFeedReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        AsrEngine.debugWav = intent.getStringExtra("wav")
        intent.getStringExtra("lang")?.let { Prefs.setLangMode(context, LangMode.of(it)) }
        Log.i("BoloDebug", "debugWav=${AsrEngine.debugWav} lang=${Prefs.langMode(context)}")
        if (intent.getBooleanExtra("start", false)) {
            AsrEngine.start(context, Prefs.langMode(context), object : DictationListener {
                private val sb = StringBuilder()
                override fun onPartial(text: String) { Log.i("BoloDebug", "PARTIAL $text") }
                override fun onCommit(text: String, joinFirst: Boolean) {
                    if (sb.isNotEmpty() && !joinFirst) sb.append(' ')
                    sb.append(text)
                    Log.i("BoloDebug", "COMMIT $text")
                }
                override fun onLanguage(code: String) { Log.i("BoloDebug", "LANG $code") }
                override fun onError(message: String) { Log.i("BoloDebug", "ERROR $message") }
                override fun onEnd() { Log.i("BoloDebug", "FINAL $sb") }
            })
        }
    }
}
