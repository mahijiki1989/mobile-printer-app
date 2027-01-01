package com.bolotype.app

import android.annotation.SuppressLint
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.graphics.Color
import android.graphics.PixelFormat
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.provider.Settings
import android.util.TypedValue
import android.view.Gravity
import android.view.HapticFeedbackConstants
import android.view.MotionEvent
import android.view.View
import android.view.WindowManager
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.TextView
import android.widget.Toast
import kotlin.math.abs
import kotlin.math.min

/**
 * The floating mic bubble that stays on top of every app. Tap: start / stop dictation. Long press: switch language.
 * The text is typed into the focused field through BoloAccessibilityService (or copied if that is off).
 */
class BubbleService : Service() {
    private lateinit var wm: WindowManager
    private var bubble: FrameLayout? = null
    private var icon: ImageView? = null
    private var badge: TextView? = null
    private var preview: TextView? = null
    private lateinit var bubbleParams: WindowManager.LayoutParams
    private lateinit var previewParams: WindowManager.LayoutParams
    private val main = Handler(Looper.getMainLooper())
    private var listening = false
    private val unsent = StringBuilder()
    private var hidePreview: Runnable? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        running = true
        wm = getSystemService(WINDOW_SERVICE) as WindowManager
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            Prefs.setBubbleWanted(this, false)
            stopSelf()
            return START_NOT_STICKY
        }
        // A restart by the system (null intent) comes from the background, where Android does not give the mic back.
        if (intent == null || !Settings.canDrawOverlays(this) ||
            checkSelfPermission(android.Manifest.permission.RECORD_AUDIO) != android.content.pm.PackageManager.PERMISSION_GRANTED
        ) {
            stopSelf(); return START_NOT_STICKY
        }
        try {
            startInForeground()
        } catch (t: Throwable) {
            toast("Bubble start nahi hua: app kholke dobara chalu karo")
            stopSelf(); return START_NOT_STICKY
        }
        if (bubble == null) {
            addViews()
            AsrEngine.preload(this, Prefs.langMode(this)) { ok, err -> if (!ok) toast("Model error: $err") }
        }
        return START_NOT_STICKY
    }

    private fun startInForeground() {
        val nm = getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(NotificationChannel(CHANNEL, "Floating mic", NotificationManager.IMPORTANCE_LOW))
        val open = PendingIntent.getActivity(
            this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE
        )
        val stop = PendingIntent.getService(
            this, 1, Intent(this, BubbleService::class.java).setAction(ACTION_STOP), PendingIntent.FLAG_IMMUTABLE
        )
        val n = Notification.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_notif)
            .setContentTitle("BoloType bubble ON")
            .setContentText("Bubble dabao aur bolo • offline")
            .setContentIntent(open)
            .addAction(Notification.Action.Builder(null, "Band karo", stop).build())
            .setOngoing(true)
            .build()
        if (Build.VERSION.SDK_INT >= 30) {
            startForeground(NOTIF_ID, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE)
        } else {
            startForeground(NOTIF_ID, n)
        }
    }

    private fun dp(v: Float) = TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_DIP, v, resources.displayMetrics).toInt()

    @SuppressLint("ClickableViewAccessibility")
    private fun addViews() {
        val size = dp(60f)
        val b = FrameLayout(this)
        val circle = ImageView(this).apply {
            setImageResource(R.drawable.ic_mic)
            scaleType = ImageView.ScaleType.CENTER_INSIDE
            setPadding(dp(16f), dp(16f), dp(16f), dp(16f))
            background = idleBg()
            elevation = dp(6f).toFloat()
        }
        b.addView(circle, FrameLayout.LayoutParams(size, size, Gravity.CENTER))
        val tag = TextView(this).apply {
            textSize = 10f
            setTypeface(typeface, Typeface.BOLD)
            setTextColor(Color.WHITE)
            gravity = Gravity.CENTER
            background = GradientDrawable().apply { cornerRadius = dp(8f).toFloat(); setColor(0xFF111827.toInt()) }
            setPadding(dp(5f), dp(1f), dp(5f), dp(1f))
            elevation = dp(8f).toFloat()
        }
        b.addView(tag, FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.WRAP_CONTENT, FrameLayout.LayoutParams.WRAP_CONTENT, Gravity.BOTTOM or Gravity.END
        ))
        icon = circle
        badge = tag
        updateBadge()

        val type = WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY
        val flags = WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or WindowManager.LayoutParams.FLAG_LAYOUT_NO_LIMITS
        bubbleParams = WindowManager.LayoutParams(size + dp(8f), size + dp(8f), type, flags, PixelFormat.TRANSLUCENT).apply {
            gravity = Gravity.TOP or Gravity.START
            val sw = resources.displayMetrics.widthPixels
            x = Prefs.bubbleX(this@BubbleService).let { if (it < 0) sw - width - dp(8f) else it }
            y = Prefs.bubbleY(this@BubbleService)
        }

        b.setOnTouchListener(DragTouch())
        wm.addView(b, bubbleParams)
        bubble = b

        val pv = TextView(this).apply {
            textSize = 16f
            setTextColor(Color.WHITE)
            maxLines = 4
            setPadding(dp(14f), dp(10f), dp(14f), dp(10f))
            background = GradientDrawable().apply { cornerRadius = dp(16f).toFloat(); setColor(0xEE1C1633.toInt()) }
            visibility = View.GONE
        }
        pv.maxWidth = (resources.displayMetrics.widthPixels * 0.92f).toInt()
        previewParams = WindowManager.LayoutParams(
            WindowManager.LayoutParams.WRAP_CONTENT, WindowManager.LayoutParams.WRAP_CONTENT, type,
            flags or WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE, PixelFormat.TRANSLUCENT
        ).apply {
            gravity = Gravity.TOP or Gravity.CENTER_HORIZONTAL
            // Android 12+ lets touches pass through another app's overlay only if it is at most 80% opaque.
            alpha = 0.8f
        }
        wm.addView(pv, previewParams)
        preview = pv
    }

    private fun idleBg() = GradientDrawable(
        GradientDrawable.Orientation.TL_BR, intArrayOf(0xFF7C3AED.toInt(), 0xFFEC4899.toInt())
    ).apply { shape = GradientDrawable.OVAL }

    private fun recBg() = GradientDrawable(
        GradientDrawable.Orientation.TL_BR, intArrayOf(0xFFEF4444.toInt(), 0xFFF97316.toInt())
    ).apply { shape = GradientDrawable.OVAL }

    private fun updateBadge() {
        badge?.text = Prefs.langMode(this).short
    }

    private inner class DragTouch : View.OnTouchListener {
        private var downX = 0f
        private var downY = 0f
        private var startX = 0
        private var startY = 0
        private var moved = false
        private var longPressed = false
        private val longPress = Runnable {
            longPressed = true
            bubble?.performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
            val m = Prefs.langMode(this@BubbleService).next()
            Prefs.setLangMode(this@BubbleService, m)
            updateBadge()
            toast("Language: ${m.label}")
        }

        override fun onTouch(v: View, e: MotionEvent): Boolean {
            when (e.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    downX = e.rawX; downY = e.rawY
                    startX = bubbleParams.x; startY = bubbleParams.y
                    moved = false; longPressed = false
                    main.postDelayed(longPress, 550)
                }
                MotionEvent.ACTION_MOVE -> {
                    val dx = e.rawX - downX
                    val dy = e.rawY - downY
                    if (!moved && (abs(dx) > dp(8f) || abs(dy) > dp(8f))) {
                        moved = true
                        main.removeCallbacks(longPress)
                    }
                    if (moved) {
                        bubbleParams.x = (startX + dx).toInt()
                        bubbleParams.y = (startY + dy).toInt()
                        wm.updateViewLayout(bubble, bubbleParams)
                        placePreview()
                    }
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    main.removeCallbacks(longPress)
                    if (moved) {
                        snapToEdge()
                    } else if (!longPressed && e.actionMasked == MotionEvent.ACTION_UP) {
                        v.performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY)
                        toggle()
                    }
                }
            }
            return true
        }
    }

    private fun snapToEdge() {
        val sw = resources.displayMetrics.widthPixels
        val w = bubbleParams.width
        bubbleParams.x = if (bubbleParams.x + w / 2 < sw / 2) dp(4f) else sw - w - dp(4f)
        bubbleParams.y = bubbleParams.y.coerceIn(dp(24f), resources.displayMetrics.heightPixels - w - dp(24f))
        wm.updateViewLayout(bubble, bubbleParams)
        Prefs.setBubblePos(this, bubbleParams.x, bubbleParams.y)
        placePreview()
    }

    private fun placePreview() {
        val pv = preview ?: return
        val sh = resources.displayMetrics.heightPixels
        val below = bubbleParams.y + bubbleParams.height + dp(6f)
        previewParams.y = if (below + dp(120f) < sh) below else maxOf(dp(24f), bubbleParams.y - dp(130f))
        if (pv.isAttachedToWindow) wm.updateViewLayout(pv, previewParams)
    }

    private fun showPreview(text: String, hint: Boolean = false) {
        val pv = preview ?: return
        hidePreview?.let { main.removeCallbacks(it) }
        pv.text = text
        pv.setTextColor(if (hint) 0xFFA59FC4.toInt() else Color.WHITE)
        placePreview()
        pv.visibility = View.VISIBLE
    }

    private fun hidePreviewSoon(ms: Long) {
        hidePreview?.let { main.removeCallbacks(it) }
        val r = Runnable { preview?.visibility = View.GONE }
        hidePreview = r
        main.postDelayed(r, ms)
    }

    private fun toggle() {
        if (AsrEngine.isRecording(listener)) { AsrEngine.stop(listener); return }
        if (AsrEngine.isBusy(listener)) return // still writing the last words
        if (checkSelfPermission(android.Manifest.permission.RECORD_AUDIO) != android.content.pm.PackageManager.PERMISSION_GRANTED) {
            toast("Mic permission chahiye: app kholo")
            startActivity(Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            return
        }
        unsent.setLength(0)
        AsrEngine.start(this, Prefs.langMode(this), listener)
    }

    private val listener = object : DictationListener {
        private var lang = "hi"
        private var said = StringBuilder()
        /** Whether the text goes into a field (then nothing is shown by the bubble) or only to the preview. */
        private var inField = false

        private fun acc() = BoloAccessibilityService.instance

        override fun onListening(listening: Boolean) {
            this@BubbleService.listening = listening
            icon?.background = if (listening) recBg() else idleBg()
            icon?.setImageResource(if (listening) R.drawable.ic_stop else R.drawable.ic_mic)
            if (listening) {
                said.setLength(0)
                acc()?.begin()
                inField = acc()?.hasField() == true
                if (inField) {
                    preview?.visibility = View.GONE
                } else {
                    showPreview(if (Prefs.langMode(this@BubbleService) == LangMode.ENGLISH) "Listening… bolo" else "सुन रहा हूँ… बोलिए", hint = true)
                }
            } else {
                icon?.animate()?.cancel()
                icon?.scaleX = 1f; icon?.scaleY = 1f
            }
        }

        override fun onProcessing() {
            icon?.background = idleBg()
            icon?.setImageResource(R.drawable.ic_mic)
            icon?.animate()?.scaleX(1f)?.scaleY(1f)?.setDuration(100)?.start()
        }

        override fun onLanguage(code: String) {
            lang = code
            badge?.text = if (Prefs.langMode(this@BubbleService) == LangMode.AUTO) "A·" + (if (code == "en") "EN" else "हि") else Prefs.langMode(this@BubbleService).short
        }

        override fun onLevel(level: Float) {
            val s = 1f + min(0.25f, level * 4f)
            icon?.animate()?.scaleX(s)?.scaleY(s)?.setDuration(90)?.start()
        }

        override fun onPartial(text: String) {
            // Live: the words appear in the field as they are spoken.
            if (inField && acc()?.live(text, final = false, joinFirst = false) == true) return
            inField = false
            val full = listOf(said.toString(), text).filter { it.isNotBlank() }.joinToString(" ")
            if (full.isNotBlank()) showPreview(full)
        }

        override fun onCommit(text: String, joinFirst: Boolean) {
            if (said.isNotEmpty() && !joinFirst) said.append(' ')
            said.append(text)
            val ok = acc()?.live(text, final = true, joinFirst = joinFirst) == true
            if (ok) {
                inField = true
                preview?.visibility = View.GONE
            } else {
                inField = false
                showPreview(said.toString())
                if (unsent.isNotEmpty() && !joinFirst) unsent.append(' ')
                unsent.append(text)
            }
        }

        override fun onError(message: String) {
            toast(message)
        }

        override fun onEnd() {
            updateBadge()
            if (unsent.isNotEmpty()) {
                val cm = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                cm.setPrimaryClip(ClipData.newPlainText("BoloType", unsent.toString()))
                toast(
                    if (BoloAccessibilityService.isOn) "Text box nahi mila — copy ho gaya, paste karo"
                    else "Copy ho gaya (auto-type ke liye Accessibility ON karo)"
                )
                unsent.setLength(0)
                hidePreviewSoon(2500)
            } else if (said.isEmpty() && !inField) {
                showPreview("Kuch sunai nahi diya", hint = true)
                hidePreviewSoon(1200)
            } else {
                hidePreviewSoon(0)
            }
        }
    }

    private fun toast(s: String) = Toast.makeText(this, s, Toast.LENGTH_SHORT).show()

    override fun onDestroy() {
        running = false
        AsrEngine.cancel(listener)
        bubble?.let { runCatching { wm.removeView(it) } }
        preview?.let { runCatching { wm.removeView(it) } }
        bubble = null
        preview = null
        super.onDestroy()
    }

    companion object {
        private const val CHANNEL = "bubble"
        private const val NOTIF_ID = 7
        const val ACTION_STOP = "com.bolotype.app.STOP_BUBBLE"
        @Volatile var running = false
            private set

        fun start(c: Context) {
            Prefs.setBubbleWanted(c, true)
            c.startForegroundService(Intent(c, BubbleService::class.java))
        }

        fun stop(c: Context) {
            Prefs.setBubbleWanted(c, false)
            c.stopService(Intent(c, BubbleService::class.java))
        }
    }
}
