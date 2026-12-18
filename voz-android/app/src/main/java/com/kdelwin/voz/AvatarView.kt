package com.kdelwin.voz

import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.drawable.Drawable
import android.view.View

/** Círculo con iniciales (o un ícono) y aro verde cuando la persona habla. */
class AvatarView(ctx: Context) : View(ctx) {
    private val d = resources.displayMetrics.density
    private val fill = Paint(Paint.ANTI_ALIAS_FLAG)
    private val ring = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 2.5f * d
        color = Color.parseColor("#22C55E")
    }
    private val text = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.WHITE
        textAlign = Paint.Align.CENTER
        textSize = 15f * d
        isFakeBoldText = true
    }

    var initials: String = ""
        set(v) { field = v; invalidate() }
    var icon: Drawable? = null
        set(v) { field = v?.mutate()?.apply { setTint(Color.WHITE) }; invalidate() }
    var color: Int = Color.DKGRAY
        set(v) { field = v; fill.color = v; invalidate() }
    var speaking: Boolean = false
        set(v) { if (field != v) { field = v; invalidate() } }

    override fun onMeasure(w: Int, h: Int) {
        val s = (48 * d).toInt()
        setMeasuredDimension(s, s)
    }

    override fun onDraw(c: Canvas) {
        val cx = width / 2f
        val cy = height / 2f
        if (speaking) c.drawCircle(cx, cy, 22.5f * d, ring)
        c.drawCircle(cx, cy, 19f * d, fill)
        val ic = icon
        if (ic != null) {
            val h = (11 * d).toInt()
            ic.setBounds((cx - h).toInt(), (cy - h).toInt(), (cx + h).toInt(), (cy + h).toInt())
            ic.draw(c)
        } else {
            val y = cy - (text.descent() + text.ascent()) / 2
            c.drawText(initials, cx, y, text)
        }
    }

    companion object {
        fun initialsOf(name: String) =
            name.trim().split(Regex("\\s+")).mapNotNull { it.firstOrNull()?.toString() }.take(2).joinToString("").uppercase()

        /** El mismo color que asigna la versión web a cada nombre. */
        fun colorFor(name: String): Int {
            var h = 0
            for (ch in name) h = (h * 31 + ch.code) % 360
            return Color.HSVToColor(hslToHsv(h.toFloat(), 0.45f, 0.35f))
        }

        private fun hslToHsv(h: Float, s: Float, l: Float): FloatArray {
            val v = l + s * minOf(l, 1 - l)
            val sv = if (v == 0f) 0f else 2 * (1 - l / v)
            return floatArrayOf(h, sv, v)
        }
    }
}
