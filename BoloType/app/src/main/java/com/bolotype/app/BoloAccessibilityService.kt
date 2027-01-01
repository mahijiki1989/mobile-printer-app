package com.bolotype.app

import android.accessibilityservice.AccessibilityService
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityNodeInfo

/**
 * Types the recognized text into whatever text field is focused, in any app (used by the floating bubble).
 * It reads nothing else: it only looks up the focused input field when there is text to write.
 *
 * Text is typed live: the words not final yet go into the field at once and are replaced as they change; final
 * words stay. [anchor] is where the live words start, [liveLen] their length in the field.
 */
class BoloAccessibilityService : AccessibilityService() {
    private val handler = Handler(Looper.getMainLooper())
    private var anchor = -1
    private var liveLen = 0
    private var liveText = ""

    override fun onServiceConnected() {
        instance = this
    }

    override fun onAccessibilityEvent(event: AccessibilityEvent?) {}

    override fun onInterrupt() {}

    override fun onDestroy() {
        if (instance === this) instance = null
        super.onDestroy()
    }

    /** Starts a dictation: the live text will start at the cursor. */
    fun begin() {
        anchor = -1
        liveLen = 0
        liveText = ""
    }

    private fun focused(): AccessibilityNodeInfo? {
        val node = findFocus(AccessibilityNodeInfo.FOCUS_INPUT) ?: return null
        node.refresh() // the cached text may predate our last change
        return if (node.isEditable) node else null
    }

    private fun isWeb(node: AccessibilityNodeInfo) =
        node.className?.toString()?.contains("WebView") == true ||
            node.packageName?.toString()?.let { it.contains("chrome") || it.contains("browser") } == true

    /** The field's real text: "" when it only shows its hint ("Message", "Search"...). */
    private fun realText(node: AccessibilityNodeInfo): String {
        val t = node.text?.toString() ?: return ""
        if (t.isEmpty()) return ""
        if (Build.VERSION.SDK_INT >= 26) {
            if (node.isShowingHintText) return ""
            if (t == node.hintText?.toString()) return ""
        }
        // Some apps (WhatsApp) report their hint as the text without saying so. An empty field with a hint has
        // its cursor at 0 or none; a short one-line text there that reads like a hint is treated as one.
        val s = node.textSelectionStart
        if (s <= 0 && t.length <= 24 && '\n' !in t && (t == node.contentDescription?.toString() || t.trim() in HINTS)) return ""
        return t
    }

    /**
     * Shows [text] at the live position. [final]: the words are final, they stay and the next live words follow them.
     * Returns false when there is no editable focused field.
     */
    fun live(text: String, final: Boolean, joinFirst: Boolean): Boolean {
        if (!final && text == liveText && anchor >= 0) return true
        val node = focused() ?: return false
        val old = realText(node)
        if (anchor < 0 || anchor > old.length) {
            var s = node.textSelectionStart
            var e = node.textSelectionEnd
            if (s < 0 || s > old.length) s = old.length
            if (e < s || e > old.length) e = s
            anchor = s
            liveLen = e - s // dictating over a selection replaces it
        }
        val end = minOf(anchor + liveLen, old.length)
        val ins = if (text.isEmpty()) "" else TextUtil.spaced(old.substring(0, anchor), text, joinFirst)
        if (isWeb(node)) {
            // Web pages ignore SET_TEXT: paste final words only.
            if (final && ins.isNotEmpty()) paste(node, ins)
            if (final) { anchor += ins.length; liveLen = 0; liveText = "" }
            return true
        }
        if (ins.isEmpty() && end == anchor) { liveText = ""; return true }
        val newText = old.substring(0, anchor) + ins + old.substring(end)
        val args = Bundle().apply {
            putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, newText)
        }
        if (!node.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, args)) {
            if (final && ins.isNotEmpty()) paste(node, ins)
            if (final) { anchor += ins.length; liveLen = 0; liveText = "" }
            return final
        }
        val cursor = anchor + ins.length
        val sel = Bundle().apply {
            putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT, cursor)
            putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT, cursor)
        }
        node.performAction(AccessibilityNodeInfo.ACTION_SET_SELECTION, sel)
        if (final) { anchor = cursor; liveLen = 0; liveText = "" } else { liveLen = ins.length; liveText = text }
        return true
    }

    private fun paste(node: AccessibilityNodeInfo, ins: String) {
        val cm = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        val saved = runCatching { cm.primaryClip }.getOrNull()
        cm.setPrimaryClip(ClipData.newPlainText("BoloType", ins))
        node.performAction(AccessibilityNodeInfo.ACTION_PASTE)
        if (saved != null) handler.postDelayed({ runCatching { cm.setPrimaryClip(saved) } }, 400)
    }

    /** Whether an editable field has focus right now. */
    fun hasField(): Boolean = focused() != null

    companion object {
        private val HINTS = setOf(
            "Message", "Type a message", "Text message", "Send message", "Write a message", "Reply", "Search",
            "Comment", "Add a comment…", "Add a comment...", "मैसेज", "संदेश", "संदेश लिखें", "Chat", "RCS message", "SMS"
        )

        @Volatile var instance: BoloAccessibilityService? = null
            private set

        val isOn: Boolean get() = instance != null
    }
}
