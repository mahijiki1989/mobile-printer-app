package com.bolotype.app

import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.util.AttributeSet
import android.view.View
import kotlin.math.max
import kotlin.math.min

/** A dotted line that rises into bars with the voice, scrolling like a recording waveform. */
class WaveView @JvmOverloads constructor(c: Context, a: AttributeSet? = null) : View(c, a) {
    private val levels = FloatArray(48)
    private var head = 0
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = 0xFFE9E4FF.toInt()
        strokeCap = Paint.Cap.ROUND
    }

    fun push(level: Float) {
        // Speech RMS is ~0.01-0.2: map it to 0..1 on a soft curve.
        levels[head] = min(1f, kotlin.math.sqrt(max(0f, level) * 12f))
        head = (head + 1) % levels.size
        invalidate()
    }

    fun reset() {
        levels.fill(0f)
        invalidate()
    }

    override fun onDraw(canvas: Canvas) {
        val n = levels.size
        val step = width / n.toFloat()
        val dot = max(3f, step * 0.42f)
        paint.strokeWidth = dot
        val cy = height / 2f
        for (i in 0 until n) {
            val v = levels[(head + i) % n]
            val x = step * (i + 0.5f)
            val h = v * (height * 0.8f) / 2f
            paint.alpha = if (v > 0.02f) 255 else 150
            canvas.drawLine(x, cy - h, x, cy + h + 0.01f, paint)
        }
    }
}
