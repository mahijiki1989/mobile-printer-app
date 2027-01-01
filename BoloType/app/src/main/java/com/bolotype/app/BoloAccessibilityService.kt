package com.bolotype.app

import android.accessibilityservice.AccessibilityService
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.os.Build
import android.os.Bundle
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityNodeInfo

/**
 * Types the recognized text into whatever text field is focused, in any app (used by the floating bubble).
 * It reads nothing else: it only looks up the focused input field when there is text to insert.
 */
class BoloAccessibilityService : AccessibilityService() {

    override fun onServiceConnected() {
        instance = this
    }

    override fun onAccessibilityEvent(event: AccessibilityEvent?) {}

    override fun onInterrupt() {}

    override fun onDestroy() {
        if (instance === this) instance = null
        super.onDestroy()
    }

    /** Inserts [text] at the cursor of the focused field. Returns false when there is no editable focused field. */
    fun insert(text: String, joinFirst: Boolean): Boolean {
        val node = findFocus(AccessibilityNodeInfo.FOCUS_INPUT) ?: return false
        node.refresh() // the cached text may predate our last insert
        if (!node.isEditable) return false
        val showingHint = Build.VERSION.SDK_INT >= 26 && node.isShowingHintText
        var old = if (showingHint) "" else (node.text?.toString() ?: "")
        if (Build.VERSION.SDK_INT >= 26 && old.isNotEmpty() && old == node.hintText?.toString()) old = ""
        var start = node.textSelectionStart
        var end = node.textSelectionEnd
        if (start < 0 || start > old.length) start = old.length
        if (end < start || end > old.length) end = start
        val ins = TextUtil.spaced(old.substring(0, start), text, joinFirst)
        val newText = old.substring(0, start) + ins + old.substring(end)
        val args = Bundle().apply {
            putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, newText)
        }
        val web = node.className?.toString()?.contains("WebView") == true ||
            node.packageName?.toString()?.let { it.contains("chrome") || it.contains("browser") } == true
        if (!web && node.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, args)) {
            val cursor = start + ins.length
            val sel = Bundle().apply {
                putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT, cursor)
                putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT, cursor)
            }
            node.performAction(AccessibilityNodeInfo.ACTION_SET_SELECTION, sel)
            return true
        }
        // Web pages and some fields ignore SET_TEXT: paste instead, then give the user's clipboard back.
        val cm = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        val saved = runCatching { cm.primaryClip }.getOrNull()
        cm.setPrimaryClip(ClipData.newPlainText("BoloType", ins))
        val ok = node.performAction(AccessibilityNodeInfo.ACTION_PASTE)
        if (saved != null) handler.postDelayed({ runCatching { cm.setPrimaryClip(saved) } }, 400)
        return ok
    }

    private val handler = android.os.Handler(android.os.Looper.getMainLooper())

    companion object {
        @Volatile var instance: BoloAccessibilityService? = null
            private set

        val isOn: Boolean get() = instance != null
    }
}
