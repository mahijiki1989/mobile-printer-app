package com.bolotype.app

import android.annotation.SuppressLint
import android.content.Intent
import android.content.pm.PackageManager
import android.inputmethodservice.InputMethodService
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.view.HapticFeedbackConstants
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import android.widget.ImageButton
import android.widget.TextView
import kotlin.math.min

/**
 * The voice keyboard: a big mic button, live (underlined) text as you speak, and a few keys.
 * While a dictation runs its text goes to the field it started in; a key pressed meanwhile stops the dictation and is
 * typed after its last words, so nothing is written twice.
 */
class BoloKeyboardService : InputMethodService() {
    private var mic: ImageButton? = null
    private var status: TextView? = null
    private var langChip: TextView? = null
    private var keys: View? = null
    private var recPanel: View? = null
    private var wave: WaveView? = null
    /** Characters this dictation has typed, so that ✕ can take them back. */
    private var dictChars = 0
    private var cancelAsked = false
    private val main = Handler(Looper.getMainLooper())

    /** The field of the running dictation, and the text before the cursor when its partial started. */
    private var dictIc: InputConnection? = null
    private var prefix: CharSequence? = null
    private val afterDictation = ArrayList<(InputConnection) -> Unit>()
    private var restartAfter = false

    private val imm get() = getSystemService(INPUT_METHOD_SERVICE) as InputMethodManager

    @SuppressLint("ClickableViewAccessibility", "InflateParams")
    override fun onCreateInputView(): View {
        val v = layoutInflater.inflate(R.layout.keyboard_view, null)
        mic = v.findViewById(R.id.mic)
        status = v.findViewById(R.id.status)
        langChip = v.findViewById(R.id.lang)
        keys = v.findViewById(R.id.keys)
        recPanel = v.findViewById(R.id.recPanel)
        wave = v.findViewById(R.id.wave)
        showLang()
        v.findViewById<View>(R.id.recStop).setOnClickListener { it.haptic(); AsrEngine.stop(listener) }
        v.findViewById<View>(R.id.recCancel).setOnClickListener {
            it.haptic()
            cancelAsked = true
            afterDictation.clear()
            AsrEngine.cancel(listener)
        }
        v.findViewById<View>(R.id.recSend).setOnClickListener {
            it.haptic()
            afterDictation.add { ic -> send(ic) }
            AsrEngine.stop(listener)
        }

        mic?.setOnClickListener { it.haptic(); toggle() }
        langChip?.setOnClickListener {
            it.haptic()
            val m = Prefs.langMode(this).next()
            Prefs.setLangMode(this, m)
            showLang()
            AsrEngine.preload(this, m)
            if (AsrEngine.isRecording(listener)) { restartAfter = true; AsrEngine.stop(listener) }
        }
        val switchKb = v.findViewById<View>(R.id.switchKb)
        switchKb.setOnClickListener {
            it.haptic()
            val switched = Build.VERSION.SDK_INT >= 28 && switchToNextInputMethod(false)
            if (!switched) imm.showInputMethodPicker()
        }
        switchKb.setOnLongClickListener { imm.showInputMethodPicker(); true }
        for ((id, s) in listOf(R.id.comma to ",", R.id.period to "।", R.id.question to "?", R.id.dot to ".", R.id.excl to "!")) {
            v.findViewById<View>(id).setOnClickListener { it.haptic(); key { ic -> ic.commitText(s, 1) } }
        }
        v.findViewById<View>(R.id.space).setOnClickListener { it.haptic(); key { ic -> ic.commitText(" ", 1) } }
        v.findViewById<View>(R.id.enter).setOnClickListener { it.haptic(); key { enter(it) } }
        v.findViewById<View>(R.id.backspace).setOnTouchListener(RepeatTouch { backspace() })
        // Keep the keys above the navigation bar (3-button or gesture bar).
        val padBottom = v.paddingBottom
        v.setOnApplyWindowInsetsListener { view, insets ->
            val nav = if (Build.VERSION.SDK_INT >= 30) {
                insets.getInsets(android.view.WindowInsets.Type.navigationBars()).bottom
            } else {
                @Suppress("DEPRECATION") insets.systemWindowInsetBottom
            }
            view.setPadding(view.paddingLeft, view.paddingTop, view.paddingRight, padBottom + nav)
            insets
        }
        return v
    }

    private fun View.haptic() = performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY)

    override fun onStartInput(attribute: EditorInfo?, restarting: Boolean) {
        super.onStartInput(attribute, restarting)
        // Another field: the running dictation belongs to the old one, so drop what it has not written yet.
        if (!restarting && AsrEngine.isBusy(listener)) {
            AsrEngine.cancel(listener)
            afterDictation.clear()
        }
    }

    override fun onStartInputView(info: EditorInfo?, restarting: Boolean) {
        super.onStartInputView(info, restarting)
        showLang()
        if (!AsrEngine.ready) AsrEngine.preload(this, Prefs.langMode(this))
    }

    override fun onFinishInputView(finishingInput: Boolean) {
        // Keyboard hidden: stop listening; the last words still go to the same field.
        AsrEngine.stop(listener)
        super.onFinishInputView(finishingInput)
    }

    private fun showLang() {
        langChip?.text = Prefs.langMode(this).label
    }

    private fun toggle() {
        if (AsrEngine.isRecording(listener)) { AsrEngine.stop(listener); return }
        if (AsrEngine.isBusy(listener)) return // still writing the last words
        if (checkSelfPermission(android.Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            status?.text = "Mic permission do: BoloType app kholo"
            startActivity(Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            return
        }
        val ic = currentInputConnection ?: return
        ic.finishComposingText()
        dictIc = ic
        prefix = null
        dictChars = 0
        cancelAsked = false
        AsrEngine.start(this, Prefs.langMode(this), listener)
    }

    /** Runs a key's action now, or after the dictation's last words if one is running. */
    private fun key(action: (InputConnection) -> Unit) {
        if (AsrEngine.isBusy(listener)) {
            afterDictation.add(action)
            AsrEngine.stop(listener)
            return
        }
        val ic = currentInputConnection ?: return
        ic.finishComposingText()
        action(ic)
    }

    private fun showRecording(on: Boolean) {
        recPanel?.visibility = if (on) View.VISIBLE else View.GONE
        keys?.visibility = if (on) View.INVISIBLE else View.VISIBLE
        if (!on) wave?.reset()
    }

    private val listener = object : DictationListener {
        override fun onListening(listening: Boolean) {
            showRecording(listening)
            mic?.setBackgroundResource(if (listening) R.drawable.mic_rec_bg else R.drawable.mic_bg)
            mic?.setImageResource(if (listening) R.drawable.ic_stop else R.drawable.ic_mic)
            if (listening || status?.text?.startsWith("⚠") != true) {
                status?.text = if (listening) "सुन रहा हूँ… बोलिए" else "Mic dabao aur bolo"
                status?.setTextColor(0xFFA59FC4.toInt())
            }
            if (!listening) { mic?.animate()?.cancel(); mic?.scaleX = 1f; mic?.scaleY = 1f }
        }

        override fun onProcessing() {
            mic?.setBackgroundResource(R.drawable.mic_bg)
            mic?.setImageResource(R.drawable.ic_mic)
            mic?.animate()?.scaleX(1f)?.scaleY(1f)?.setDuration(100)?.start()
            status?.text = "लिख रहा हूँ…"
        }

        override fun onLanguage(code: String) {
            if (Prefs.langMode(this@BoloKeyboardService) == LangMode.AUTO) {
                langChip?.text = "Auto · " + if (code == "en") "EN" else "हिंदी"
            }
        }

        override fun onLevel(level: Float) {
            wave?.push(level)
        }

        override fun onPartial(text: String) {
            val ic = dictIc ?: return
            if (text.isEmpty()) {
                if (prefix != null) ic.setComposingText("", 1)
                prefix = null
                return
            }
            val before = prefix ?: (ic.getTextBeforeCursor(1, 0) ?: "").also { prefix = it }
            ic.setComposingText(TextUtil.spaced(before, text, false), 1)
            status?.text = text
        }

        override fun onCommit(text: String, joinFirst: Boolean) {
            val ic = dictIc ?: return
            // commitText replaces the composing (partial) text, if any.
            val before = prefix ?: ic.getTextBeforeCursor(1, 0)
            val t = TextUtil.spaced(before, text, joinFirst)
            ic.commitText(t, 1)
            dictChars += t.length
            prefix = null
        }

        override fun onError(message: String) {
            status?.text = "⚠ $message"
            status?.setTextColor(0xFFFCA5A5.toInt())
            status?.maxLines = 3
        }

        override fun onEnd() {
            val ic = dictIc
            showRecording(false)
            if (cancelAsked && ic != null) {
                // ✕: take back everything this dictation typed.
                ic.beginBatchEdit()
                ic.setComposingText("", 1)
                if (dictChars > 0) ic.deleteSurroundingText(dictChars, 0)
                ic.endBatchEdit()
                dictChars = 0
            }
            cancelAsked = false
            ic?.finishComposingText()
            dictIc = null
            prefix = null
            showLang()
            if (ic != null) afterDictation.forEach { it(ic) }
            afterDictation.clear()
            if (restartAfter) { restartAfter = false; main.post { toggle() } }
        }
    }

    private fun backspace() {
        if (AsrEngine.isBusy(listener)) { key { sendDel(it) }; return }
        val ic = currentInputConnection ?: return
        sendDel(ic)
    }

    private fun sendDel(ic: InputConnection) {
        val sel = ic.getSelectedText(0)
        if (!sel.isNullOrEmpty()) ic.commitText("", 1)
        else {
            ic.sendKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DEL))
            ic.sendKeyEvent(KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_DEL))
        }
    }

    /** ↑: after the last words, run the field's action (send / search / go), else a new line. */
    private fun send(ic: InputConnection) {
        val action = (currentInputEditorInfo?.imeOptions ?: 0) and EditorInfo.IME_MASK_ACTION
        if (action != EditorInfo.IME_ACTION_NONE && action != EditorInfo.IME_ACTION_UNSPECIFIED) {
            ic.performEditorAction(action)
        } else {
            ic.performEditorAction(EditorInfo.IME_ACTION_SEND)
        }
    }

    private fun enter(ic: InputConnection) {
        val info = currentInputEditorInfo
        val opts = info?.imeOptions ?: 0
        val action = opts and EditorInfo.IME_MASK_ACTION
        val noEnterAction = opts and EditorInfo.IME_FLAG_NO_ENTER_ACTION != 0
        val multiLine = (info?.inputType ?: 0) and android.text.InputType.TYPE_TEXT_FLAG_MULTI_LINE != 0
        if (!noEnterAction && !multiLine && action != EditorInfo.IME_ACTION_NONE && action != EditorInfo.IME_ACTION_UNSPECIFIED) {
            ic.performEditorAction(action)
        } else {
            ic.sendKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_ENTER))
            ic.sendKeyEvent(KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_ENTER))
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
