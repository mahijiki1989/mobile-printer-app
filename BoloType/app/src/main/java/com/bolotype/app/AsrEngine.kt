package com.bolotype.app

import android.annotation.SuppressLint
import android.content.Context
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import android.os.Handler
import android.os.Looper
import android.util.Log
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.Executors
import kotlin.math.sqrt

/** Receives a dictation's results, on the main thread. */
interface DictationListener {
    fun onListening(listening: Boolean) {}
    /** The mic is off and the last words are being written. */
    fun onProcessing() {}
    /** Text that is not final yet: show it (replaces the previous partial). "" clears it. */
    fun onPartial(text: String) {}
    /** Final text to insert. [joinFirst]: glue it to the text before, without a space. */
    fun onCommit(text: String, joinFirst: Boolean) {}
    fun onLanguage(code: String) {}
    fun onLevel(level: Float) {}
    fun onError(message: String) {}
    /** Always the last call of a dictation, also after cancel or an error. */
    fun onEnd() {}
}

/**
 * The offline recognizer (TinyASR Hindi + English). One dictation at a time; a new one starts only after the previous
 * one has finished. Recording starts at once: the audio waits in the native thread's queue while a model loads.
 * All native calls run on one thread, pinned to the fast CPU cores. Public functions: main thread only.
 */
object AsrEngine {
    private const val TAG = "BoloAsr"
    private const val RATE = 16000
    private const val CHUNK = 1600 // 100 ms

    /**
     * Continuous dictation: pauses never stop it; the text stays and speech after a pause continues it. Only a mic
     * left on by mistake is switched off: after this long with no speech at all.
     */
    private const val IDLE_OFF = RATE * 60 * 5
    private const val VOICE_RMS = 0.008f

    private val main = Handler(Looper.getMainLooper())
    private val exec = Executors.newSingleThreadExecutor { r ->
        Thread(r, "bolo-asr").apply { priority = Thread.MAX_PRIORITY }
    }

    // native-thread state
    private val models = HashMap<String, Long>()
    private var lid = 0L
    private var lidTried = false
    private var threads = 0

    /** True once at least one model is loaded. */
    @Volatile var ready = false; private set

    // main-thread state
    private var current: Dictation? = null
    private var gen = 0

    /** Test hook (set only by the debug build's receiver): a 16 kHz mono 16-bit WAV played in place of the mic. */
    @Volatile var debugWav: String? = null

    /** Whether [listener]'s dictation is running (recording or writing its last words). */
    fun isBusy(listener: DictationListener): Boolean = current?.l === listener || GoogleSpeech.isBusy(listener)

    fun isRecording(listener: DictationListener): Boolean =
        current?.let { it.l === listener && it.active } == true || GoogleSpeech.isRecording(listener)

    private fun codesFor(mode: LangMode) = when (mode) {
        LangMode.HINDI -> listOf("hi")
        LangMode.ENGLISH -> listOf("en")
        LangMode.AUTO -> listOf("hi", "en")
    }

    /** Loads the models for [mode] in the background; [done] runs on the main thread with (ok, error). */
    fun preload(ctx: Context, mode: LangMode, progress: ((String) -> Unit)? = null, done: ((Boolean, String?) -> Unit)? = null) {
        val app = ctx.applicationContext
        exec.execute {
            val err = try { load(app, codesFor(mode), progress); null } catch (t: Throwable) {
                Log.e(TAG, "load failed", t); t.message ?: t.toString()
            }
            main.post { done?.invoke(err == null, err) }
        }
    }

    /** Native thread. */
    private fun load(app: Context, codes: List<String>, progress: ((String) -> Unit)?) {
        val missing = codes.filter { it !in models }
        if (missing.isEmpty() && (codes.size < 2 || lidTried)) return
        val t0 = System.currentTimeMillis()
        ModelManager.prepare(app) { name -> main.post { progress?.invoke("Unpacking $name…") } }
        if (threads == 0) threads = NativeAsr.pinFastCores().coerceAtLeast(1)
        val vad = ModelManager.file(app, ModelManager.VAD).absolutePath
        for (code in missing) {
            main.post { progress?.invoke("Loading ${if (code == "hi") "Hindi" else "English"} model…") }
            val name = if (code == "hi") ModelManager.HINDI else ModelManager.ENGLISH
            val m = NativeAsr.loadModel(ModelManager.file(app, name).absolutePath, vad)
            if (m == 0L) throw IllegalStateException("$name: ${NativeAsr.lastError()}")
            NativeAsr.setThreads(m, threads)
            models[code] = m
            ready = true
            Log.i(TAG, "loaded $name langs=${NativeAsr.modelLangs(m)}")
        }
        if (codes.size > 1 && !lidTried) {
            lidTried = true
            lid = NativeAsr.lidLoad(
                ModelManager.file(app, ModelManager.LID).readBytes(),
                ModelManager.file(app, ModelManager.VAD).readBytes(), threads
            )
            if (lid == 0L) Log.w(TAG, "tinylid failed to load: auto-detect off")
        }
        Log.i(TAG, "ready in ${System.currentTimeMillis() - t0} ms, threads=$threads, v${NativeAsr.version()}")
    }

    /** Starts listening for [listener]. A running dictation is stopped first (its text is still delivered). */
    fun start(ctx: Context, mode: LangMode, listener: DictationListener) {
        if (Prefs.useGoogle(ctx)) {
            stop(); GoogleSpeech.cancel(null)
            GoogleSpeech.start(ctx, mode, listener)
            return
        }
        GoogleSpeech.cancel(null)
        val my = ++gen
        val app = ctx.applicationContext
        val cur = current
        if (cur != null) {
            cur.stop()
            cur.then = { if (gen == my) launch(app, mode, listener) }
        } else {
            launch(app, mode, listener)
        }
    }

    private fun launch(app: Context, mode: LangMode, listener: DictationListener) {
        val d = Dictation(app, mode, listener)
        current = d
        d.begin()
    }

    /** Stops [listener]'s dictation (or any, with null): the last words are still written. */
    fun stop(listener: DictationListener? = null) {
        GoogleSpeech.stop(listener)
        val cur = current ?: return
        if (listener != null && cur.l !== listener) return
        gen++
        cur.stop()
    }

    /** Stops [listener]'s dictation and drops what it has not written yet. */
    fun cancel(listener: DictationListener? = null) {
        GoogleSpeech.cancel(listener)
        val cur = current ?: return
        if (listener != null && cur.l !== listener) return
        gen++
        cur.cancel()
    }

    // ---- one dictation ----

    private class Dictation(val ctx: Context, val mode: LangMode, val l: DictationListener) {
        @Volatile var active = false
        @Volatile private var cancelled = false
        var then: (() -> Unit)? = null

        // native-thread state
        private var session = 0L
        private var lang = if (mode == LangMode.AUTO) Prefs.lastAutoLang(ctx) else mode.code
        private var auto = mode == LangMode.AUTO
        private var locked = !auto
        private var audio = FloatArray(if (auto) RATE * 8 else 0)
        private var audioLen = 0
        private var nextCheck = 0
        private val checks = intArrayOf(RATE * 3 / 2, RATE * 3, RATE * 5)
        private val pending = StringBuilder()
        private var pendingJoin = false
        private var lastPartial = ""
        private var sure = false

        fun begin() {
            active = true
            l.onListening(true)
            l.onLanguage(lang)
            exec.execute {
                try {
                    load(ctx, codesFor(mode), null)
                    if (auto && lid == 0L) { auto = false; locked = true }
                    openSession(lang)
                } catch (t: Throwable) {
                    Log.e(TAG, "load", t)
                    ErrorLog.add(ctx, "load: $t")
                    post { l.onError("Model error: ${t.message ?: t}") }
                    active = false
                }
            }
            Thread({ record() }, "bolo-mic").apply { priority = Thread.MAX_PRIORITY; start() }
        }

        fun stop() {
            if (!active) return
            active = false
            if (!cancelled) l.onProcessing()
        }

        fun cancel() {
            cancelled = true
            active = false
        }

        /** Posts a result, unless the dictation was cancelled. */
        private fun post(r: () -> Unit) = main.post { if (!cancelled) r() }

        /** Opens the microphone: 16 kHz mono 16-bit (supported on every phone), trying a few audio sources. */
        @SuppressLint("MissingPermission")
        private fun openMic(): AudioRecord {
            val fmt = AudioFormat.ENCODING_PCM_16BIT
            val min = AudioRecord.getMinBufferSize(RATE, AudioFormat.CHANNEL_IN_MONO, fmt)
            val size = maxOf(if (min > 0) min else 0, CHUNK * 2 * 8)
            var why = "Mic nahi khula"
            for (src in intArrayOf(
                MediaRecorder.AudioSource.VOICE_RECOGNITION, MediaRecorder.AudioSource.MIC,
                MediaRecorder.AudioSource.DEFAULT
            )) {
                val r = try { AudioRecord(src, RATE, AudioFormat.CHANNEL_IN_MONO, fmt, size) } catch (t: Throwable) {
                    if (t is SecurityException) throw t
                    why = "Mic error: ${t.message}"; Log.w(TAG, "AudioRecord src=$src", t); continue
                }
                if (r.state != AudioRecord.STATE_INITIALIZED) { r.release(); why = "Mic nahi mila (src $src)"; continue }
                try { r.startRecording() } catch (t: Throwable) { r.release(); why = "Mic start error: ${t.message}"; continue }
                if (r.recordingState != AudioRecord.RECORDSTATE_RECORDING) {
                    r.release(); why = "Mic busy hai (koi aur app use kar raha hai)"; continue
                }
                Log.i(TAG, "mic open: source=$src buffer=$size")
                return r
            }
            throw IllegalStateException(why)
        }

        /** Plays [path] (16 kHz mono 16-bit WAV) in real time as if it came from the microphone. */
        private fun recordFromWav(path: String) {
            val bytes = java.io.File(path).readBytes()
            val start = 44
            val total = (bytes.size - start) / 2
            var pos = 0
            var next = System.nanoTime()
            while (active && pos < total) {
                val n = minOf(CHUNK, total - pos)
                val buf = FloatArray(CHUNK)
                for (i in 0 until n) {
                    val o = start + (pos + i) * 2
                    buf[i] = ((bytes[o].toInt() and 0xFF) or (bytes[o + 1].toInt() shl 8)).toShort() / 32768f
                }
                pos += n
                exec.execute { feed(buf, n) }
                next += 100_000_000L
                val wait = (next - System.nanoTime()) / 1_000_000
                if (wait > 0) Thread.sleep(wait)
            }
            Thread.sleep(300) // like a user who taps stop a moment after speaking
        }

        @SuppressLint("MissingPermission")
        private fun record() {
            var rec: AudioRecord? = null
            try {
                val wav = debugWav
                if (wav != null) { recordFromWav(wav); return }
                rec = openMic()
                var total = 0
                var quiet = 0
                var speech = false
                val pcm = ShortArray(CHUNK)
                var loudest = 0f
                while (active) {
                    var got = 0
                    while (got < CHUNK && active) {
                        val r = rec.read(pcm, got, CHUNK - got)
                        if (r < 0) throw IllegalStateException("Mic read error $r")
                        if (r == 0) Thread.sleep(5)
                        got += r
                    }
                    if (got == 0) continue
                    val buf = FloatArray(CHUNK)
                    for (i in 0 until got) buf[i] = pcm[i] / 32768f
                    var sum = 0.0
                    for (i in 0 until got) sum += buf[i] * buf[i]
                    val level = sqrt(sum / got).toFloat()
                    main.post { if (!cancelled) l.onLevel(level) }
                    val n = got
                    exec.execute { feed(buf, n) }
                    total += n
                    if (level > loudest) loudest = level
                    if (total == RATE * 3 && loudest == 0f) {
                        post { l.onError("Mic se awaaz nahi aa rahi (koi aur app mic use kar raha hai ya mic privacy OFF hai)") }
                    }
                    if (level >= VOICE_RMS) { speech = true; quiet = 0 } else quiet += n
                    val autoStop = quiet >= IDLE_OFF
                    if (autoStop && active) {
                        Log.i(TAG, "auto-stop after ${total / RATE}s (speech=$speech)")
                        active = false
                        main.post { if (!cancelled) l.onProcessing() }
                    }
                }
            } catch (t: Throwable) {
                Log.e(TAG, "record", t)
                val msg = if (t is SecurityException) "Mic permission chahiye: BoloType app kholke Allow karo" else (t.message ?: t.toString())
                ErrorLog.add(ctx, "record: $t")
                post { l.onError(msg) }
            } finally {
                active = false
                try { rec?.stop() } catch (_: Throwable) {}
                rec?.release()
                exec.execute { finish() }
            }
        }

        // ---- on the native thread ----

        private fun openSession(code: String) {
            if (session != 0L) NativeAsr.sessionFree(session)
            session = 0L
            val model = models[code] ?: models.values.firstOrNull() ?: return
            session = NativeAsr.sessionNew(model, code, 0)
            if (session == 0L) {
                val e = NativeAsr.lastError()
                ErrorLog.add(ctx, "session: $e")
                post { l.onError(e) }
            }
        }

        private fun feed(buf: FloatArray, n: Int) {
            if (cancelled || session == 0L) return
            if (!locked) {
                if (audioLen + n > audio.size) audio = audio.copyOf(maxOf(audio.size * 2, audioLen + n))
                System.arraycopy(buf, 0, audio, audioLen, n)
                audioLen += n
            }
            handle(NativeAsr.sessionPush(session, buf, n))
            if (!locked && nextCheck < checks.size && audioLen >= checks[nextCheck]) {
                val idx = nextCheck++
                detect(when (idx) { 0 -> 0.85f; 1 -> 0.72f; else -> 0.6f }, last = idx == checks.size - 1)
            }
        }

        /** Language detection (auto mode). Switches when sure enough; locks the language when sure or [last]. */
        private fun detect(minP: Float, last: Boolean) {
            val r = NativeAsr.lidDetect(lid, audio, audioLen, "hi,en")
            var code = lang
            var p = 0f
            if (r != null) {
                val parts = r.split('|')
                code = parts[0].substringBefore('-').lowercase()
                p = parts.getOrNull(1)?.toFloatOrNull() ?: 0f
            }
            Log.i(TAG, "lid @${audioLen / RATE.toFloat()}s: $r (current $lang)")
            val confident = r != null && p >= minP
            val guess = r != null && last && p >= 0.4f
            if ((confident || guess) && code != lang && models.containsKey(code)) {
                lang = code
                pending.setLength(0)
                pendingJoin = false
                lastPartial = ""
                openSession(code)
                post { l.onLanguage(code) }
                if (session != 0L) handle(NativeAsr.sessionPush(session, audio, audioLen))
            }
            if (confident) sure = true
            if (confident || last) lock()
        }

        private fun lock() {
            if (locked) return
            locked = true
            audio = FloatArray(0)
            if (pending.isNotEmpty()) {
                val text = pending.toString()
                val join = pendingJoin
                pending.setLength(0)
                post { l.onCommit(text, join) }
            }
            val p = lastPartial
            post { l.onPartial(p) }
        }

        private fun finish() {
            try {
                if (session != 0L && !cancelled) {
                    if (!locked && audioLen > RATE / 2) detect(0.6f, last = true)
                    // With nothing open (the last partial empty), finish() has only silence left, from which the
                    // Hindi model can invent a phrase: drop its words then.
                    val nothingOpen = lastPartial.isBlank()
                    handle(NativeAsr.sessionFinish(session), dropCommits = nothingOpen)
                    lock()
                    if (mode == LangMode.AUTO && sure) Prefs.setLastAutoLang(ctx, lang)
                }
            } finally {
                if (session != 0L) NativeAsr.sessionFree(session)
                session = 0L
            }
            main.post {
                if (!cancelled) l.onPartial("")
                l.onListening(false)
                l.onEnd()
                if (current === this) current = null
                then?.invoke()
            }
        }

        private fun handle(json: String?, dropCommits: Boolean = false) {
            if (json.isNullOrEmpty() || cancelled) return
            val events = try { JSONArray(json) } catch (e: Exception) { return }
            var committed = false
            var partial: String? = null
            for (i in 0 until events.length()) {
                val e = events.optJSONObject(i) ?: continue
                when (e.optString("type")) {
                    "commit" -> {
                        val (text, join) = words(e.optJSONArray("words"))
                        if (text.isEmpty()) continue
                        if (dropCommits) { Log.i(TAG, "dropped after-silence words: $text"); continue }
                        committed = true
                        if (locked) {
                            post { l.onCommit(text, join) }
                        } else {
                            if (pending.isEmpty()) pendingJoin = join else if (!join) pending.append(' ')
                            pending.append(text)
                        }
                    }
                    "partial" -> {
                        val open = words(e.optJSONArray("open")).first
                        val (tail, tailJoin) = words(e.optJSONArray("tail"))
                        partial = when {
                            tail.isEmpty() -> open
                            open.isEmpty() || tailJoin -> open + tail
                            else -> "$open $tail"
                        }
                    }
                }
            }
            if (partial == null && committed) partial = ""
            val p = partial ?: return
            lastPartial = p
            val shown = if (locked) p else listOf(pending.toString(), p).filter { it.isNotEmpty() }.joinToString(" ")
            post { l.onPartial(shown) }
        }

        private fun words(arr: JSONArray?): Pair<String, Boolean> {
            if (arr == null || arr.length() == 0) return "" to false
            val sb = StringBuilder()
            var firstJoin = false
            for (i in 0 until arr.length()) {
                val w: JSONObject = arr.optJSONObject(i) ?: continue
                var t = w.optString("text")
                if (lang == "hi" && t.length > 1 && t.endsWith('.') && t[t.length - 2] in '\u0900'..'\u097F') {
                    t = t.dropLast(1) + "।" // Hindi full stop
                }
                val join = w.optBoolean("join", false)
                if (sb.isEmpty()) firstJoin = join else if (!join) sb.append(' ')
                sb.append(t)
            }
            return sb.toString() to firstJoin
        }
    }
}
