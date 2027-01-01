package com.bolotype.app

object TextUtil {
    private const val NO_SPACE_BEFORE = ".,!?;:)]}%।॥'\""

    /** [text] with a leading space when it follows a word (unless the model said to join, or it is punctuation). */
    fun spaced(before: CharSequence?, text: String, joinFirst: Boolean): String {
        if (text.isEmpty() || joinFirst) return text
        if (text[0].isWhitespace() || NO_SPACE_BEFORE.indexOf(text[0]) >= 0) return text
        val prev = before?.lastOrNull() ?: return text
        if (prev.isWhitespace() || prev == '(' || prev == '[' || prev == '{') return text
        return " $text"
    }
}
