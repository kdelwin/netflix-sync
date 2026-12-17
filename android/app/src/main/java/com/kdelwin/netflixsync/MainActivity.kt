package com.kdelwin.netflixsync

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.widget.Button
import android.widget.EditText
import android.widget.TextView
import android.widget.Toast

class MainActivity : Activity() {

    private lateinit var server: EditText
    private lateinit var name: EditText
    private lateinit var room: EditText
    private lateinit var status: TextView
    private lateinit var access: Button

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContentView(R.layout.activity_main)

        server = findViewById(R.id.server)
        name = findViewById(R.id.name)
        room = findViewById(R.id.room)
        status = findViewById(R.id.status)
        access = findViewById(R.id.btnAccess)

        val p = getSharedPreferences("cfg", MODE_PRIVATE)
        server.setText(p.getString("server", "wss://netflix-sync-kdelwin.onrender.com"))
        name.setText(p.getString("name", ""))
        room.setText(p.getString("room", ""))

        access.setOnClickListener {
            startActivity(Intent(Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS))
        }

        findViewById<Button>(R.id.btnGen).setOnClickListener {
            val chars = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789"
            room.setText((1..6).map { chars.random() }.joinToString(""))
        }

        findViewById<Button>(R.id.btnConnect).setOnClickListener { connect() }

        findViewById<Button>(R.id.btnSync).setOnClickListener {
            startService(Intent(this, SyncService::class.java).setAction(SyncService.ACTION_SYNC))
        }

        findViewById<Button>(R.id.btnStop).setOnClickListener {
            startService(Intent(this, SyncService::class.java).setAction(SyncService.ACTION_STOP))
        }

        findViewById<Button>(R.id.btnNetflix).setOnClickListener {
            val i = packageManager.getLaunchIntentForPackage(SyncService.NETFLIX)
            if (i != null) startActivity(i) else toast("No se encontró la app de Netflix")
        }
    }

    private fun connect() {
        val url = server.text.toString().trim()
        if (!url.startsWith("ws://") && !url.startsWith("wss://")) { toast("El servidor debe empezar con wss://"); return }
        if (room.text.isBlank()) { toast("Escriba o genere un código de sala"); return }
        if (!hasAccess()) { toast("Primero active el acceso a notificaciones"); return }

        getSharedPreferences("cfg", MODE_PRIVATE).edit()
            .putString("server", url)
            .putString("name", name.text.toString().trim())
            .putString("room", room.text.toString().trim().uppercase())
            .apply()

        if (Build.VERSION.SDK_INT >= 33 &&
            checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 1)
        }
        startForegroundService(Intent(this, SyncService::class.java))
    }

    private fun hasAccess(): Boolean =
        Settings.Secure.getString(contentResolver, "enabled_notification_listeners")
            ?.contains(packageName) == true

    override fun onResume() {
        super.onResume()
        access.text = if (hasAccess()) "1. Acceso a notificaciones ✔" else "1. Activar acceso a notificaciones"
        status.text = "Estado: ${SyncService.status}"
        SyncService.onStatus = { s -> runOnUiThread { status.text = "Estado: $s" } }
    }

    override fun onPause() {
        super.onPause()
        SyncService.onStatus = null
    }

    private fun toast(s: String) = Toast.makeText(this, s, Toast.LENGTH_SHORT).show()
}
