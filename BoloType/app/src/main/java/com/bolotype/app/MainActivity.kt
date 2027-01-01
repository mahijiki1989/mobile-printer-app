package com.bolotype.app

import android.Manifest
import android.app.Activity
import android.content.ComponentName
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Color
import android.graphics.Typeface
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.view.inputmethod.InputMethodManager
import android.widget.Button
import android.widget.EditText
import android.widget.ImageButton
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import kotlin.math.min

/** Setup screen: permissions, keyboard, floating bubble, language, and a place to try it out. */
class MainActivity : Activity() {
    private lateinit var root: LinearLayout
    private val rows = ArrayList<() -> Unit>()
    private lateinit var modelStatus: TextView
    private lateinit var testBox: EditText
    private lateinit var testMic: ImageButton
    private lateinit var langRow: LinearLayout
    private var testListening = false

    private fun dp(v: Int) = (v * resources.displayMetrics.density).toInt()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val scroll = ScrollView(this).apply { isFillViewport = true }
        root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(18), dp(24), dp(18), dp(32))
        }
        scroll.addView(root)
        setContentView(scroll)
        build()
        if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(arrayOf(Manifest.permission.RECORD_AUDIO), 1)
        }
        loadModels()
    }

    override fun onResume() {
        super.onResume()
        refresh()
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<out String>, grantResults: IntArray) {
        refresh()
    }

    private fun refresh() = rows.forEach { it() }

    private fun loadModels() {
        modelStatus.text = "⏳ Model taiyaar ho raha hai (pehli baar ~10 sec)…"
        AsrEngine.preload(this, Prefs.langMode(this), progress = { modelStatus.text = "⏳ $it" }) { ok, err ->
            modelStatus.text = if (ok) "✅ Offline model ready — Hindi + English (TinyASR)" else "❌ Model error: $err"
            modelStatus.setTextColor(if (ok) getColor(R.color.ok) else getColor(R.color.rec))
        }
    }

    // ---------- UI ----------

    private fun build() {
        root.addView(TextView(this).apply {
            text = "BoloType"
            textSize = 30f
            setTypeface(typeface, Typeface.BOLD)
            setTextColor(getColor(R.color.text))
        })
        root.addView(TextView(this).apply {
            text = "बोलो और टाइप हो जाए • हिंदी + English • बिना इंटरनेट"
            textSize = 15f
            setTextColor(getColor(R.color.muted))
            setPadding(0, dp(2), 0, dp(10))
        })
        modelStatus = TextView(this).apply {
            textSize = 14f
            setTextColor(getColor(R.color.warn))
            setPadding(0, 0, 0, dp(14))
        }
        root.addView(modelStatus)

        // Language
        val langCard = card("🌐  Bhasha (Language)")
        langRow = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        langCard.addView(langRow)
        langCard.addView(note("Auto: Hindi ya English khud pehchaanta hai. Hinglish ke liye हिंदी chuno — English words English mein hi likhe jaate hain."))
        rows.add { drawLang() }

        // Engine
        val engCard = card("⚙️  Engine")
        val engRow = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        engCard.addView(engRow)
        engCard.addView(note("TinyASR: poora offline, phone ke andar. Google: phone ka Google speech (Hindi offline pack ho to bina internet, warna internet chahiye)."))
        rows.add {
            engRow.removeAllViews()
            val g = Prefs.useGoogle(this)
            for ((label, google) in listOf("TinyASR (offline)" to false, "Google" to true)) {
                engRow.addView(Button(this).apply {
                    text = label
                    isAllCaps = false
                    textSize = 14f
                    setTextColor(Color.WHITE)
                    background = getDrawable(if (g == google) R.drawable.btn_bg else R.drawable.key_bg)
                    stateListAnimator = null
                    minWidth = 0
                    setOnClickListener {
                        if (google && !GoogleSpeech.available(this@MainActivity)) toast("Google speech is phone mein nahi mila")
                        Prefs.setUseGoogle(this@MainActivity, google); refresh()
                    }
                }, LinearLayout.LayoutParams(0, dp(44), 1f).apply { marginEnd = dp(6) })
            }
        }

        // Try it
        val test = card("🎤  Yahan try karo")
        val tr = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL; gravity = Gravity.CENTER_VERTICAL }
        testBox = EditText(this).apply {
            hint = "Mic dabao aur bolo…"
            setHintTextColor(getColor(R.color.muted))
            setTextColor(getColor(R.color.text))
            textSize = 17f
            minLines = 3
            gravity = Gravity.TOP or Gravity.START
            background = getDrawable(R.drawable.edit_bg)
            setPadding(dp(12), dp(10), dp(12), dp(10))
        }
        tr.addView(testBox, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f))
        testMic = ImageButton(this).apply {
            setImageResource(R.drawable.ic_mic)
            background = getDrawable(R.drawable.mic_bg)
            setPadding(dp(16), dp(16), dp(16), dp(16))
            scaleType = android.widget.ImageView.ScaleType.FIT_CENTER
            setOnClickListener { testToggle() }
        }
        tr.addView(testMic, LinearLayout.LayoutParams(dp(64), dp(64)).apply { marginStart = dp(10) })
        test.addView(tr)
        val tb = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL; setPadding(0, dp(8), 0, 0) }
        tb.addView(smallBtn("Copy") {
            val cm = getSystemService(android.content.ClipboardManager::class.java)
            cm.setPrimaryClip(android.content.ClipData.newPlainText("BoloType", testBox.text))
            toast("Copy ho gaya")
        })
        tb.addView(smallBtn("Clear") { testBox.setText("") }, LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, dp(40)).apply { marginStart = dp(8) })
        test.addView(tb)

        // Step 1: mic
        val s1 = card("1️⃣  Microphone permission")
        step(s1, { checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED },
            "Allow karo") {
            val perms = mutableListOf(Manifest.permission.RECORD_AUDIO)
            if (Build.VERSION.SDK_INT >= 33) perms.add(Manifest.permission.POST_NOTIFICATIONS)
            requestPermissions(perms.toTypedArray(), 1)
            if (!shouldShowRequestPermissionRationale(Manifest.permission.RECORD_AUDIO)) openAppSettings()
        }

        // Step 2: keyboard
        val s2 = card("2️⃣  Voice Keyboard (Gboard jaisa)")
        s2.addView(note("Kisi bhi app mein keyboard se bolo. Enable karke select karo; wapas normal keyboard ke liye ⌨ button dabao."))
        step(s2, { imeEnabled() }, "Enable karo") { startActivity(Intent(Settings.ACTION_INPUT_METHOD_SETTINGS)) }
        step(s2, { imeSelected() }, "Select karo") {
            (getSystemService(INPUT_METHOD_SERVICE) as InputMethodManager).showInputMethodPicker()
        }

        // Step 3: bubble
        val s3 = card("3️⃣  Floating Bubble (sab apps ke upar)")
        s3.addView(note("Bubble tap = bolna shuru/band. Long-press = language badlo. Drag karke kahin bhi rakho. Text seedha focused text box mein type hota hai."))
        step(s3, { Settings.canDrawOverlays(this) }, "Overlay allow") {
            startActivity(Intent(Settings.ACTION_MANAGE_OVERLAY_PERMISSION, Uri.parse("package:$packageName")))
        }
        step(s3, { accessibilityOn() }, "Auto-type ON") {
            toast("Installed apps → BoloType Bubble Typing → ON")
            startActivity(Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS))
        }
        s3.addView(note("⚠ Agar Accessibility switch grey/disabled dikhe: App info → ⋮ (upar right) → \"Allow restricted settings\" → phir ON karo."))
        val bubbleBtn = Button(this).apply {
            setTextAppearance(android.R.style.TextAppearance_Material_Button)
            background = getDrawable(R.drawable.btn_bg)
            setTextColor(Color.WHITE)
            textSize = 16f
            isAllCaps = false
            setOnClickListener {
                if (BubbleService.running) BubbleService.stop(this@MainActivity)
                else if (!Settings.canDrawOverlays(this@MainActivity)) toast("Pehle Overlay allow karo")
                else if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) toast("Pehle mic allow karo")
                else BubbleService.start(this@MainActivity)
                it.postDelayed({ refresh() }, 300)
            }
        }
        s3.addView(bubbleBtn, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, dp(52)).apply { topMargin = dp(10) })
        rows.add { bubbleBtn.text = if (BubbleService.running) "🛑  Bubble band karo" else "🚀  Bubble chalu karo" }

        // Step 4: Xiaomi / HyperOS
        val s4 = card("4️⃣  Poco / Xiaomi (HyperOS) ke liye zaroori")
        s4.addView(note("App info → Other permissions → \"Display pop-up windows while running in background\" ✔ aur \"Show on lock screen\".\nBattery saver → No restrictions.  Autostart ON karo — taaki bubble band na ho."))
        s4.addView(smallBtn("App info kholo") { openAppSettings() })

        // Problems
        val diag = card("🩺  Problem aaye to")
        val errs = TextView(this).apply {
            textSize = 12f
            setTextColor(getColor(R.color.muted))
            setTextIsSelectable(true)
        }
        diag.addView(errs)
        val dr = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL; setPadding(0, dp(8), 0, 0) }
        dr.addView(smallBtn("Errors copy karo") {
            val cm = getSystemService(android.content.ClipboardManager::class.java)
            cm.setPrimaryClip(android.content.ClipData.newPlainText("BoloType errors", ErrorLog.read(this)))
            toast("Copy ho gaya — chat mein paste karke bhejo")
        })
        dr.addView(smallBtn("Clear") { ErrorLog.clear(this); refresh() }, LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT, dp(40)).apply { marginStart = dp(8) })
        diag.addView(dr)
        rows.add {
            val e = ErrorLog.read(this).lines().takeLast(6).joinToString("\n")
            errs.text = if (e.isBlank()) "Koi error nahi ✅" else e
        }

        root.addView(TextView(this).apply {
            text = "Model: TinyASR by Telegram (Apache-2.0) • 100% offline — aapki awaaz phone se bahar nahi jaati."
            textSize = 12f
            setTextColor(getColor(R.color.muted))
            setPadding(dp(4), dp(8), dp(4), 0)
        })
        refresh()
    }

    private fun card(title: String): LinearLayout {
        val c = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            background = getDrawable(R.drawable.card_bg)
            setPadding(dp(16), dp(14), dp(16), dp(16))
        }
        c.addView(TextView(this).apply {
            text = title
            textSize = 17f
            setTypeface(typeface, Typeface.BOLD)
            setTextColor(getColor(R.color.text))
            setPadding(0, 0, 0, dp(8))
        })
        root.addView(c, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT)
            .apply { bottomMargin = dp(12) })
        return c
    }

    private fun note(s: String) = TextView(this).apply {
        text = s
        textSize = 13f
        setTextColor(getColor(R.color.muted))
        setPadding(0, dp(2), 0, dp(6))
    }

    private fun smallBtn(label: String, onClick: () -> Unit) = Button(this).apply {
        text = label
        background = getDrawable(R.drawable.btn_bg)
        setTextColor(Color.WHITE)
        textSize = 14f
        isAllCaps = false
        minWidth = 0
        minimumWidth = 0
        setPadding(dp(16), 0, dp(16), 0)
        stateListAnimator = null
        setOnClickListener { onClick() }
    }

    private fun step(parent: LinearLayout, done: () -> Boolean, action: String, onClick: () -> Unit) {
        val row = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(0, dp(4), 0, dp(4))
        }
        val state = TextView(this).apply { textSize = 15f; setTextColor(getColor(R.color.text)) }
        row.addView(state, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f))
        val btn = smallBtn(action, onClick)
        row.addView(btn, LinearLayout.LayoutParams(LinearLayout.LayoutParams.WRAP_CONTENT, dp(40)))
        parent.addView(row)
        rows.add {
            val ok = done()
            state.text = if (ok) "✅  $action — ho gaya" else "⭕  $action"
            state.setTextColor(getColor(if (ok) R.color.ok else R.color.text))
            btn.visibility = if (ok) View.GONE else View.VISIBLE
        }
    }

    private fun drawLang() {
        langRow.removeAllViews()
        val cur = Prefs.langMode(this)
        for (m in LangMode.entries) {
            val b = Button(this).apply {
                text = m.label
                isAllCaps = false
                textSize = 14f
                setTextColor(Color.WHITE)
                background = getDrawable(if (m == cur) R.drawable.btn_bg else R.drawable.key_bg)
                stateListAnimator = null
                minWidth = 0
                setPadding(dp(6), 0, dp(6), 0)
                setOnClickListener { Prefs.setLangMode(this@MainActivity, m); drawLang(); loadModels() }
            }
            langRow.addView(b, LinearLayout.LayoutParams(0, dp(44), 1f).apply { marginEnd = dp(6) })
        }
    }

    // ---------- test dictation ----------

    private fun testToggle() {
        if (AsrEngine.isRecording(testListener)) { AsrEngine.stop(testListener); return }
        if (AsrEngine.isBusy(testListener)) return
        if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(arrayOf(Manifest.permission.RECORD_AUDIO), 1); return
        }
        AsrEngine.start(this, Prefs.langMode(this), testListener)
    }

    private val testListener = object : DictationListener {
        private var partialStart = -1
        private var partialEnd = -1

        private fun clearPartial() {
            if (partialStart >= 0) {
                val e = testBox.text
                if (partialEnd <= e.length) e.delete(partialStart, partialEnd)
                testBox.setSelection(partialStart.coerceAtMost(e.length))
            }
            partialStart = -1; partialEnd = -1
        }

        private fun insert(text: String, join: Boolean): Pair<Int, Int> {
            val e = testBox.text
            val at = testBox.selectionStart.let { if (it < 0) e.length else it }
            val s = TextUtil.spaced(e.subSequence(0, at), text, join)
            e.insert(at, s)
            testBox.setSelection(at + s.length)
            return at to at + s.length
        }

        override fun onListening(listening: Boolean) {
            testListening = listening
            testMic.background = getDrawable(if (listening) R.drawable.mic_rec_bg else R.drawable.mic_bg)
            testMic.setImageResource(if (listening) R.drawable.ic_stop else R.drawable.ic_mic)
            if (listening) testBox.hint = "सुन रहा हूँ… बोलिए" else { testBox.hint = "Mic dabao aur bolo…"; testMic.scaleX = 1f; testMic.scaleY = 1f }
        }

        override fun onProcessing() {
            testMic.background = getDrawable(R.drawable.mic_bg)
            testMic.setImageResource(R.drawable.ic_mic)
            testBox.hint = "लिख रहा हूँ…"
        }

        override fun onLevel(level: Float) {
            val s = 1f + min(0.2f, level * 3f)
            testMic.animate().scaleX(s).scaleY(s).setDuration(90).start()
        }

        override fun onPartial(text: String) {
            clearPartial()
            if (text.isEmpty()) return
            val (a, b) = insert(text, false)
            partialStart = a; partialEnd = b
            testBox.text.setSpan(android.text.style.ForegroundColorSpan(getColor(R.color.muted)), a, b,
                android.text.Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
        }

        override fun onCommit(text: String, joinFirst: Boolean) {
            clearPartial()
            insert(text, joinFirst)
        }

        override fun onError(message: String) {
            toast(message)
            refresh()
        }

        override fun onEnd() = clearPartial()
    }

    // ---------- checks ----------

    private fun imeEnabled(): Boolean {
        val imm = getSystemService(INPUT_METHOD_SERVICE) as InputMethodManager
        return imm.enabledInputMethodList.any { it.packageName == packageName }
    }

    private fun imeSelected(): Boolean {
        val cur = Settings.Secure.getString(contentResolver, Settings.Secure.DEFAULT_INPUT_METHOD) ?: return false
        return cur.startsWith("$packageName/")
    }

    private fun accessibilityOn(): Boolean {
        if (BoloAccessibilityService.isOn) return true
        val want = ComponentName(this, BoloAccessibilityService::class.java).flattenToString()
        val list = Settings.Secure.getString(contentResolver, Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES) ?: return false
        val split = TextUtils.SimpleStringSplitter(':').apply { setString(list) }
        return split.any { it.equals(want, ignoreCase = true) }
    }

    private fun openAppSettings() {
        startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:$packageName")))
    }

    private fun toast(s: String) = android.widget.Toast.makeText(this, s, android.widget.Toast.LENGTH_SHORT).show()
}
