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
    /** Text that is not final yet: show it (replaces the previous partial). "" clears it. */
    fun onPartial(text: String) {}
    /** Final text to insert. [joinFirst]: glue it to the text before, without a space. */
    fun onCommit(text: String, joinFirst: Boolean) {}
    fun onLanguage(code: String) {}
    fun onLevel(level: Float) {}
    fun onError(message: String) {}
    fun onEnd() {}
}

/**
 * The offline recognizer: loads the TinyASR Hindi + English models once and runs one dictation at a time.
 * All native calls run on one thread, pinned to the fast CPU cores.
 */
object AsrEngine {
    private const val TAG = "BoloAsr"
    private const val RATE = 16000
    private const val CHUNK = 1600 // 100 ms

    private val main = Handler(Looper.getMainLooper())
    private val exec = Executors.newSingleThreadExecutor { r ->
        Thread(r, "bolo-asr").apply { priority = Thread.MAX_PRIORITY }
    }

    private val models = HashMap<String, Long>()
    private var lid = 0L

    @Volatile var ready = false; private set
    @Volatile private var loading = false
    private val waiters = ArrayList<(Boolean, String?) -> Unit>()

    @Volatile private var current: Dictation? = null

    /** Test hook (set only by the debug build's receiver): a 16 kHz mono 16-bit WAV played in place of the mic. */
    @Volatile var debugWav: String? = null

    val isListening: Boolean get() = current?.active == true

    /** Loads the models if needed; [done] runs on the main thread with (ok, error). */
    fun ensureLoaded(ctx: Context, progress: ((String) -> Unit)? = null, done: (Boolean, String?) -> Unit) {
        if (ready) { done(true, null); return }
        synchronized(waiters) {
            waiters.add(done)
            if (loading) return
            loading = true
        }
        val app = ctx.applicationContext
        exec.execute {
            var err: String? = null
            try {
                val t0 = System.currentTimeMillis()
                ModelManager.prepare(app) { name -> main.post { progress?.invoke("Unpacking $name…") } }
                main.post { progress?.invoke("Loading models…") }
                val threads = NativeAsr.pinFastCores().coerceAtLeast(1)
                val vad = ModelManager.file(app, ModelManager.VAD).absolutePath
                for ((code, name) in listOf("hi" to ModelManager.HINDI, "en" to ModelManager.ENGLISH)) {
                    val m = NativeAsr.loadModel(ModelManager.file(app, name).absolutePath, vad)
                    if (m == 0L) throw IllegalStateException("$name: ${NativeAsr.lastError()}")
                    NativeAsr.setThreads(m, threads)
                    models[code] = m
                    Log.i(TAG, "loaded $name langs=${NativeAsr.modelLangs(m)}")
                }
                val lidBytes = ModelManager.file(app, ModelManager.LID).readBytes()
                val vadBytes = ModelManager.file(app, ModelManager.VAD).readBytes()
                lid = NativeAsr.lidLoad(lidBytes, vadBytes, threads)
                if (lid == 0L) Log.w(TAG, "tinylid failed to load: auto-detect off")
                ready = true
                Log.i(TAG, "ready in ${System.currentTimeMillis() - t0} ms, threads=$threads, v${NativeAsr.version()}")
            } catch (t: Throwable) {
                Log.e(TAG, "load failed", t)
                err = t.message ?: t.toString()
            }
            val list = synchronized(waiters) { loading = false; ArrayList(waiters).also { waiters.clear() } }
            main.post { list.forEach { it(err == null, err) } }
        }
    }

    /** Starts listening. Any running dictation is stopped first. Needs RECORD_AUDIO. */
    fun start(ctx: Context, mode: LangMode, listener: DictationListener) {
        current?.stop()
        val app = ctx.applicationContext
        ensureLoaded(app) { ok, err ->
            if (!ok) { listener.onError(err ?: "model error"); listener.onEnd(); return@ensureLoaded }
            val d = Dictation(app, mode, listener)
            current = d
            d.begin()
        }
    }

    fun stop() { current?.stop() }

    fun cancel() { current?.cancel() }

    fun toggle(ctx: Context, mode: LangMode, listener: DictationListener) {
        if (isListening) stop() else start(ctx, mode, listener)
    }

    // ---- one dictation ----

    private class Dictation(val ctx: Context, val mode: LangMode, val l: DictationListener) {
        @Volatile var active = false
        @Volatile private var cancelled = false
        private var recordThread: Thread? = null

        // Native-thread state
        private var session = 0L
        private var lang = if (mode == LangMode.AUTO) Prefs.lastAutoLang(ctx) else mode.code
        private val auto = mode == LangMode.AUTO && lid != 0L
        private var locked = !auto
        private var audio = FloatArray(RATE * 30)
        private var audioLen = 0
        private var nextCheck = 0
        private val checks = intArrayOf(RATE * 3 / 2, RATE * 3, RATE * 5)
        private val pending = StringBuilder()
        private var pendingJoin = false
        private var lastPartial = ""
        private var sure = false

        fun begin() {
            active = true
            exec.execute { openSession(lang) }
            post { l.onListening(true); l.onLanguage(lang) }
            recordThread = Thread({ record() }, "bolo-mic").apply { priority = Thread.MAX_PRIORITY; start() }
        }

        fun stop() {
            if (!active) return
            active = false
        }

        fun cancel() {
            cancelled = true
            active = false
        }

        private fun post(r: () -> Unit) = main.post { if (!cancelled) r() }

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
            // Like a user who taps stop a moment after speaking.
            Thread.sleep(300)
            active = false
        }

        @SuppressLint("MissingPermission")
        private fun record() {
            debugWav?.let { path ->
                try { recordFromWav(path) } catch (t: Throwable) { post { l.onError("wav: ${t.message}") } }
                active = false
                exec.execute { finish() }
                return
            }
            val min = AudioRecord.getMinBufferSize(RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_FLOAT)
            var rec: AudioRecord? = null
            try {
                rec = AudioRecord(
                    MediaRecorder.AudioSource.VOICE_RECOGNITION, RATE, AudioFormat.CHANNEL_IN_MONO,
                    AudioFormat.ENCODING_PCM_FLOAT, maxOf(min, CHUNK * 4 * 4)
                )
                if (rec.state != AudioRecord.STATE_INITIALIZED) throw IllegalStateException("Microphone unavailable")
                rec.startRecording()
                if (rec.recordingState != AudioRecord.RECORDSTATE_RECORDING) throw IllegalStateException("Microphone busy")
                while (active) {
                    val buf = FloatArray(CHUNK)
                    var got = 0
                    while (got < CHUNK && active) {
                        val r = rec.read(buf, got, CHUNK - got, AudioRecord.READ_BLOCKING)
                        if (r < 0) throw IllegalStateException("Microphone read error $r")
                        got += r
                    }
                    if (got == 0) continue
                    var sum = 0.0
                    for (i in 0 until got) sum += buf[i] * buf[i]
                    val level = sqrt(sum / got).toFloat()
                    post { l.onLevel(level) }
                    val n = got
                    exec.execute { feed(buf, n) }
                }
            } catch (t: Throwable) {
                Log.e(TAG, "record", t)
                val msg = if (t is SecurityException) "Microphone permission needed" else (t.message ?: "mic error")
                post { l.onError(msg) }
                active = false
            } finally {
                try { rec?.stop() } catch (_: Throwable) {}
                rec?.release()
                exec.execute { finish() }
            }
        }

        // ---- on the native thread ----

        private fun openSession(code: String) {
            if (session != 0L) NativeAsr.sessionFree(session)
            val model = models[code] ?: models.values.first()
            session = NativeAsr.sessionNew(model, code, 0)
            if (session == 0L) {
                val e = NativeAsr.lastError()
                post { l.onError(e) }
            }
        }

        private fun feed(buf: FloatArray, n: Int) {
            if (cancelled || session == 0L) return
            if (!locked) {
                if (audioLen + n > audio.size) audio = audio.copyOf(audio.size * 2)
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
                handle(NativeAsr.sessionPush(session, audio, audioLen))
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
            if (session != 0L) {
                if (!cancelled) {
                    if (!locked && audioLen > RATE / 2) detect(0.6f, last = true)
                    handle(NativeAsr.sessionFinish(session))
                    lock()
                    if (mode == LangMode.AUTO && sure) Prefs.setLastAutoLang(ctx, lang)
                }
                NativeAsr.sessionFree(session)
                session = 0L
            }
            post { l.onPartial(""); l.onListening(false); l.onEnd() }
            if (current === this) current = null
        }

        private fun handle(json: String?) {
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
                        val tail = words(e.optJSONArray("tail")).first
                        partial = listOf(open, tail).filter { it.isNotEmpty() }.joinToString(" ")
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
