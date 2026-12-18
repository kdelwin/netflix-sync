package com.kdelwin.voz

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Color
import android.graphics.drawable.GradientDrawable
import android.os.Build
import android.os.Bundle
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.view.inputmethod.EditorInfo
import android.widget.EditText
import android.widget.ImageButton
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.TextView
import android.widget.Toast

class MainActivity : Activity() {

    private lateinit var name: EditText
    private lateinit var room: EditText
    private lateinit var joinErr: TextView
    private lateinit var people: LinearLayout
    private lateinit var stateLabel: TextView
    private lateinit var stateDot: View
    private lateinit var btnMute: ImageButton
    private lateinit var muteLabel: TextView
    private val prefs by lazy { getSharedPreferences("voz", MODE_PRIVATE) }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContentView(R.layout.activity_main)

        name = findViewById(R.id.name)
        room = findViewById(R.id.room)
        joinErr = findViewById(R.id.joinErr)
        people = findViewById(R.id.people)
        stateLabel = findViewById(R.id.stateLabel)
        stateDot = findViewById(R.id.stateDot)
        btnMute = findViewById(R.id.btnMute)
        muteLabel = findViewById(R.id.muteLabel)

        name.setText(prefs.getString("name", ""))
        room.setText(prefs.getString("room", ""))
        readInvite(intent)

        findViewById<View>(R.id.btnGen).setOnClickListener { room.setText(genCode()) }
        findViewById<View>(R.id.btnJoin).setOnClickListener { join() }
        room.setOnEditorActionListener { _, id, _ -> if (id == EditorInfo.IME_ACTION_DONE) { join(); true } else false }
        findViewById<View>(R.id.btnInvite).setOnClickListener { invite() }
        btnMute.setOnClickListener { CallService.engine?.let { it.setMuted(!it.state.muted) } }
        findViewById<View>(R.id.btnLeave).setOnClickListener { CallService.stop(this) }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        readInvite(intent)
    }

    /** Enlaces de invitación de la web: https://netflix-sync-kdelwin.onrender.com/?sala=ABC123 */
    private fun readInvite(i: Intent?) {
        val code = i?.data?.getQueryParameter("sala")?.trim()?.uppercase()
        if (!code.isNullOrEmpty() && CallService.engine == null) room.setText(code)
    }

    override fun onResume() {
        super.onResume()
        val e = CallService.engine
        if (e != null) {
            e.onState = { render(it) }
            render(e.state)
        } else {
            showJoin()
        }
    }

    override fun onPause() {
        super.onPause()
        CallService.engine?.onState = null
    }

    // ---------- Entrar ----------
    private fun join() {
        val r = room.text.toString().trim().uppercase()
        if (r.isEmpty()) { showError("Escribe o genera un código de sala."); return }
        if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            val perms = mutableListOf(Manifest.permission.RECORD_AUDIO)
            if (Build.VERSION.SDK_INT >= 33) perms.add(Manifest.permission.POST_NOTIFICATIONS)
            if (Build.VERSION.SDK_INT >= 31) perms.add(Manifest.permission.BLUETOOTH_CONNECT)
            requestPermissions(perms.toTypedArray(), 1)
            return
        }
        val n = name.text.toString().trim().ifEmpty { "Invitado" }
        prefs.edit().putString("name", name.text.toString().trim()).putString("room", r).apply()
        joinErr.visibility = View.GONE
        CallService.start(this, n, r)
        attachWhenReady(0)
    }

    /** El servicio crea la llamada en segundo plano; se engancha la pantalla apenas exista. */
    private fun attachWhenReady(tries: Int) {
        val e = CallService.engine
        if (e != null) {
            e.onState = { render(it) }
            render(e.state)
        } else if (tries < 30) {
            people.postDelayed({ attachWhenReady(tries + 1) }, 100)
        } else {
            showError("No se pudo iniciar la llamada.")
        }
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<out String>, grantResults: IntArray) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) join()
        else showError("Voz necesita el micrófono para la llamada.")
    }

    private fun showError(t: String) {
        joinErr.text = t
        joinErr.visibility = View.VISIBLE
    }

    private fun invite() {
        val link = "${CallEngine.WEB}/?sala=${CallService.room}"
        val send = Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, "Entra a mi llamada en Voz: $link")
        startActivity(Intent.createChooser(send, "Invitar a la llamada"))
    }

    // ---------- Pantallas ----------
    private fun showJoin() {
        findViewById<View>(R.id.callScreen).visibility = View.GONE
        findViewById<View>(R.id.joinScreen).visibility = View.VISIBLE
    }

    private fun render(s: CallEngine.State) {
        if (s.ended) {
            showJoin()
            return
        }
        findViewById<View>(R.id.joinScreen).visibility = View.GONE
        findViewById<View>(R.id.callScreen).visibility = View.VISIBLE
        findViewById<TextView>(R.id.roomLabel).text = CallService.room

        stateLabel.text = s.status
        stateDot.setBackgroundResource(if (s.online) R.drawable.bg_dot_green else R.drawable.bg_dot_amber)

        btnMute.setImageResource(if (s.muted) R.drawable.ic_mic_off else R.drawable.ic_mic)
        btnMute.setBackgroundResource(if (s.muted) R.drawable.bg_round_danger else R.drawable.bg_round)
        btnMute.setColorFilter(getColor(if (s.muted) R.color.danger else R.color.text))
        muteLabel.text = if (s.muted) "Activar" else "Silenciar"

        people.removeAllViews()
        val me = prefs.getString("name", "")?.ifEmpty { "Invitado" } ?: "Invitado"
        people.addView(row(me, AvatarView.initialsOf(me), AvatarView.colorFor(me), null,
            if (s.meSpeaking) "Hablando" else "Tú", s.meSpeaking, s.muted))
        for (p in s.people) {
            people.addView(row(p.name, AvatarView.initialsOf(p.name), AvatarView.colorFor(p.name), null,
                if (p.speaking) "Hablando" else p.conn, p.speaking, p.muted))
        }
        s.bot?.let { b ->
            people.addView(row("Jarvis", "", Color.parseColor("#9B1C6E"), R.drawable.ic_bot,
                if (b.speaking) "Hablando" else "Lo invitó ${b.hostName}", b.speaking, false))
        }
        s.error?.let { Toast.makeText(this, it, Toast.LENGTH_SHORT).show() }
    }

    private fun dp(v: Int) = TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_DIP, v.toFloat(), resources.displayMetrics).toInt()

    private fun row(title: String, initials: String, color: Int, iconRes: Int?, tag: String, speaking: Boolean, muted: Boolean): View {
        val card = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(10), dp(8), dp(12), dp(8))
            background = GradientDrawable().apply {
                setColor(getColor(R.color.panel))
                cornerRadius = dp(14).toFloat()
                setStroke(dp(1), getColor(R.color.line))
            }
            layoutParams = LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT).apply {
                bottomMargin = dp(8)
            }
        }
        val avatar = AvatarView(this).apply {
            this.initials = initials
            this.color = color
            this.icon = iconRes?.let { getDrawable(it) }
            this.speaking = speaking
        }
        card.addView(avatar)
        val texts = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(10), 0, 0, 0)
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        }
        texts.addView(TextView(this).apply {
            text = title
            setTextColor(getColor(R.color.text))
            textSize = 15f
            paint.isFakeBoldText = true
            maxLines = 1
        })
        texts.addView(TextView(this).apply {
            text = tag
            setTextColor(getColor(if (speaking) R.color.green else R.color.dim))
            textSize = 12f
        })
        card.addView(texts)
        if (muted) {
            card.addView(ImageView(this).apply {
                setImageResource(R.drawable.ic_mic_off)
                setColorFilter(getColor(R.color.danger))
                layoutParams = LinearLayout.LayoutParams(dp(18), dp(18))
            })
        }
        return card
    }

    private fun genCode(): String {
        val c = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789"
        return (1..6).map { c.random() }.joinToString("")
    }
}
