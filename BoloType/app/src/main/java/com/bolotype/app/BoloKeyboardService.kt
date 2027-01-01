package com.bolotype.app

import android.annotation.SuppressLint
import android.content.Intent
import android.content.pm.PackageManager
import android.inputmethodservice.InputMethodService
import android.os.Handler
import android.os.Looper
import android.view.HapticFeedbackConstants
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import android.view.inputmethod.EditorInfo
import android.widget.ImageButton
import android.widget.TextView
import kotlin.math.min

/** The voice keyboard: a big mic button, live text as you speak, and a few keys (punctuation, space, delete, enter). */
class BoloKeyboardService : InputMethodService() {
    private var mic: ImageButton? = null
    private var status: TextView? = null
    private var langChip: TextView? = null
    private var listening = false
    private val main = Handler(Looper.getMainLooper())

    @SuppressLint("ClickableViewAccessibility", "InflateParams")
    override fun onCreateInputView(): View {
        val v = layoutInflater.inflate(R.layout.keyboard_view, null)
        mic = v.findViewById(R.id.mic)
        status = v.findViewById(R.id.status)
        langChip = v.findViewById(R.id.lang)
        showLang()

        mic?.setOnClickListener { it.haptic(); toggle() }
        langChip?.setOnClickListener {
            it.haptic()
            val m = Prefs.langMode(this).next()
            Prefs.setLangMode(this, m)
            showLang()
            if (listening) { AsrEngine.stop(); main.postDelayed({ toggle() }, 250) }
        }
        v.findViewById<View>(R.id.switchKb).setOnClickListener {
            it.haptic()
            if (!switchToNextInputMethod(false)) {
                (getSystemService(INPUT_METHOD_SERVICE) as android.view.inputmethod.InputMethodManager).showInputMethodPicker()
            }
        }
        v.findViewById<View>(R.id.switchKb).setOnLongClickListener {
            (getSystemService(INPUT_METHOD_SERVICE) as android.view.inputmethod.InputMethodManager).showInputMethodPicker()
            true
        }
        for ((id, s) in listOf(R.id.comma to ",", R.id.period to "।", R.id.question to "?", R.id.dot to ".", R.id.excl to "!")) {
            v.findViewById<View>(id).setOnClickListener { it.haptic(); commitPlain(s) }
        }
        v.findViewById<View>(R.id.space).setOnClickListener { it.haptic(); commitPlain(" ") }
        v.findViewById<View>(R.id.enter).setOnClickListener { it.haptic(); enter() }
        v.findViewById<View>(R.id.backspace).setOnTouchListener(RepeatTouch { backspace() })
        return v
    }

    private fun View.haptic() = performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY)

    override fun onStartInputView(info: EditorInfo?, restarting: Boolean) {
        super.onStartInputView(info, restarting)
        showLang()
        AsrEngine.ensureLoaded(this) { ok, err -> if (!ok) status?.text = "Model error: $err" }
    }

    override fun onFinishInputView(finishingInput: Boolean) {
        if (listening) AsrEngine.stop()
        super.onFinishInputView(finishingInput)
    }

    private fun showLang() {
        langChip?.text = Prefs.langMode(this).label
    }

    private fun toggle() {
        if (listening) { AsrEngine.stop(); return }
        if (checkSelfPermission(android.Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            status?.text = "Mic permission do: BoloType app kholo"
            startActivity(Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            return
        }
        if (!AsrEngine.ready) status?.text = "Model load ho raha hai…"
        AsrEngine.start(this, Prefs.langMode(this), listener)
    }

    private val listener = object : DictationListener {
        override fun onListening(listening: Boolean) {
            this@BoloKeyboardService.listening = listening
            mic?.setBackgroundResource(if (listening) R.drawable.mic_rec_bg else R.drawable.mic_bg)
            mic?.setImageResource(if (listening) R.drawable.ic_stop else R.drawable.ic_mic)
            status?.text = if (listening) "सुन रहा हूँ… बोलिए" else "Mic dabao aur bolo"
            if (!listening) { mic?.scaleX = 1f; mic?.scaleY = 1f }
        }

        override fun onLanguage(code: String) {
            if (Prefs.langMode(this@BoloKeyboardService) == LangMode.AUTO) {
                langChip?.text = "Auto · " + if (code == "en") "EN" else "हिंदी"
            }
        }

        override fun onLevel(level: Float) {
            val s = 1f + min(0.18f, level * 3f)
            mic?.animate()?.scaleX(s)?.scaleY(s)?.setDuration(90)?.start()
        }

        override fun onPartial(text: String) {
            val ic = currentInputConnection ?: return
            if (text.isEmpty()) { ic.setComposingText("", 1); return }
            ic.setComposingText("", 1)
            val before = ic.getTextBeforeCursor(1, 0)
            ic.setComposingText(TextUtil.spaced(before, text, false), 1)
            status?.text = text
        }

        override fun onCommit(text: String, joinFirst: Boolean) {
            val ic = currentInputConnection ?: return
            ic.beginBatchEdit()
            ic.setComposingText("", 1)
            val before = ic.getTextBeforeCursor(1, 0)
            ic.commitText(TextUtil.spaced(before, text, joinFirst), 1)
            ic.endBatchEdit()
        }

        override fun onError(message: String) {
            status?.text = message
        }

        override fun onEnd() {
            currentInputConnection?.finishComposingText()
            showLang()
        }
    }

    private fun commitPlain(s: String) {
        val ic = currentInputConnection ?: return
        ic.finishComposingText()
        ic.commitText(s, 1)
    }

    private fun backspace() {
        val ic = currentInputConnection ?: return
        val sel = ic.getSelectedText(0)
        if (!sel.isNullOrEmpty()) ic.commitText("", 1)
        else sendDownUpKeyEvents(KeyEvent.KEYCODE_DEL)
    }

    private fun enter() {
        val ic = currentInputConnection ?: return
        ic.finishComposingText()
        val info = currentInputEditorInfo
        val action = info?.imeOptions?.and(EditorInfo.IME_MASK_ACTION) ?: EditorInfo.IME_ACTION_NONE
        val noEnterAction = (info?.imeOptions ?: 0) and EditorInfo.IME_FLAG_NO_ENTER_ACTION != 0
        if (!noEnterAction && action != EditorInfo.IME_ACTION_NONE && action != EditorInfo.IME_ACTION_UNSPECIFIED) {
            ic.performEditorAction(action)
        } else {
            sendDownUpKeyEvents(KeyEvent.KEYCODE_ENTER)
        }
    }

    /** Repeats [action] while the key is held. */
    private inner class RepeatTouch(val action: () -> Unit) : View.OnTouchListener {
        private val repeat = object : Runnable {
            override fun run() { action(); main.postDelayed(this, 60) }
        }

        @SuppressLint("ClickableViewAccessibility")
        override fun onTouch(v: View, e: MotionEvent): Boolean {
            when (e.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    v.isPressed = true
                    v.haptic()
                    action()
                    main.postDelayed(repeat, 400)
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    v.isPressed = false
                    main.removeCallbacks(repeat)
                }
            }
            return true
        }
    }
}
