package com.bolotype.app

import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.speech.RecognitionListener
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer
import android.util.Log

/**
 * The phone's own speech recognizer (Google), as a second engine. It listens continuously by starting a new
 * recognition after each result, until stopped. Main thread only.
 */
object GoogleSpeech {
    private const val TAG = "BoloGoogle"
    private val main = Handler(Looper.getMainLooper())
    private var cur: Run? = null

    fun available(c: Context) = SpeechRecognizer.isRecognitionAvailable(c)

    fun isBusy(l: DictationListener) = cur?.l === l
    fun isRecording(l: DictationListener) = cur?.let { it.l === l && it.active } == true

    fun start(ctx: Context, mode: LangMode, l: DictationListener) {
        cur?.end(keepText = true)
        val r = Run(ctx.applicationContext, mode, l)
        cur = r
        r.begin()
    }

    fun stop(l: DictationListener?) { cur?.takeIf { l == null || it.l === l }?.stopListening() }
    fun cancel(l: DictationListener?) { cur?.takeIf { l == null || it.l === l }?.end(keepText = false) }

    private class Run(val ctx: Context, val mode: LangMode, val l: DictationListener) : RecognitionListener {
        var active = false
        private var sr: SpeechRecognizer? = null
        private var finishing = false
        private var ended = false
        private var failures = 0
        private val lang = when (mode) { LangMode.ENGLISH -> "en-IN"; else -> "hi-IN" }

        fun begin() {
            if (!SpeechRecognizer.isRecognitionAvailable(ctx)) {
                l.onError("Google speech is phone mein nahi hai (Google app install/update karo)")
                l.onEnd(); if (cur === this) cur = null
                return
            }
            active = true
            l.onListening(true)
            l.onLanguage(if (mode == LangMode.ENGLISH) "en" else "hi")
            listen()
        }

        private fun listen() {
            sr?.destroy()
            val r = SpeechRecognizer.createSpeechRecognizer(ctx)
            sr = r
            r.setRecognitionListener(this)
            val i = Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH).apply {
                putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
                putExtra(RecognizerIntent.EXTRA_LANGUAGE, lang)
                putExtra(RecognizerIntent.EXTRA_LANGUAGE_PREFERENCE, lang)
                putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true)
                putExtra(RecognizerIntent.EXTRA_CALLING_PACKAGE, ctx.packageName)
                putExtra(RecognizerIntent.EXTRA_SPEECH_INPUT_COMPLETE_SILENCE_LENGTH_MILLIS, 2500L)
                putExtra(RecognizerIntent.EXTRA_SPEECH_INPUT_POSSIBLY_COMPLETE_SILENCE_LENGTH_MILLIS, 2000L)
            }
            r.startListening(i)
        }

        fun stopListening() {
            if (!active) return
            active = false
            finishing = true
            l.onProcessing()
            sr?.stopListening()
            // If no result comes back, end anyway.
            main.postDelayed({ end(keepText = true) }, 4000)
        }

        fun end(keepText: Boolean) {
            if (ended) return
            ended = true
            active = false
            sr?.destroy(); sr = null
            if (keepText) l.onPartial("")
            l.onListening(false)
            l.onEnd()
            if (cur === this) cur = null
        }

        private fun text(b: Bundle?): String =
            b?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)?.firstOrNull()?.trim() ?: ""

        override fun onPartialResults(b: Bundle?) {
            if (ended) return
            val t = text(b)
            if (t.isNotEmpty()) failures = 0
            l.onPartial(t)
        }

        override fun onResults(b: Bundle?) {
            if (ended) return
            val t = text(b)
            failures = 0
            l.onPartial("")
            if (t.isNotEmpty()) l.onCommit(t, false)
            if (active) listen() else end(keepText = true)
        }

        override fun onError(error: Int) {
            if (ended) return
            Log.i(TAG, "error $error")
            val quiet = error == SpeechRecognizer.ERROR_NO_MATCH || error == SpeechRecognizer.ERROR_SPEECH_TIMEOUT
            // Errors that end for good; anything else (server disconnected 11, busy, client, network...) is retried.
            val fatal = error == SpeechRecognizer.ERROR_INSUFFICIENT_PERMISSIONS || error == 12 || error == 13
            if (active && quiet) {
                main.postDelayed({ if (active && !ended) listen() }, 50)
                return
            }
            if (active && !fatal && ++failures <= 3) {
                Log.i(TAG, "retry $failures after error $error")
                main.postDelayed({ if (active && !ended) listen() }, 300L * failures)
                return
            }
            if (!quiet && !finishing) {
                val msg = when (error) {
                    SpeechRecognizer.ERROR_NETWORK, SpeechRecognizer.ERROR_NETWORK_TIMEOUT ->
                        "Google: internet nahi hai (offline ke liye Google ka Hindi offline pack download karo, ya TinyASR engine chuno)"
                    SpeechRecognizer.ERROR_INSUFFICIENT_PERMISSIONS -> "Google: mic permission nahi hai"
                    SpeechRecognizer.ERROR_AUDIO -> "Google: mic error"
                    11 -> "Google server se connection toot gaya — dobara mic dabao (ya TinyASR offline engine chuno)"
                    12, 13 -> "Google: ye language phone mein available nahi hai (Google app → Settings → Voice → Offline speech mein Hindi download karo)"
                    else -> "Google speech error $error"
                }
                l.onError(msg)
                ErrorLog.add(ctx, msg)
            }
            end(keepText = true)
        }

        override fun onRmsChanged(rmsdB: Float) {
            if (!ended) l.onLevel(((rmsdB + 2f) / 12f).coerceIn(0f, 1f) * 0.08f)
        }

        override fun onReadyForSpeech(params: Bundle?) {}
        override fun onBeginningOfSpeech() {}
        override fun onBufferReceived(buffer: ByteArray?) {}
        override fun onEndOfSpeech() {}
        override fun onEvent(eventType: Int, params: Bundle?) {}
    }
}
