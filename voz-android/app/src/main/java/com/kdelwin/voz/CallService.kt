package com.kdelwin.voz

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder

/**
 * Mantiene la llamada viva aunque la app quede en segundo plano o se apague la pantalla.
 * La llamada en curso queda en `CallService.engine` para que la pantalla la muestre.
 */
class CallService : Service() {

    companion object {
        private const val CHANNEL = "llamada"
        private const val EXTRA_NAME = "name"
        private const val EXTRA_ROOM = "room"
        const val ACTION_LEAVE = "com.kdelwin.voz.SALIR"

        @Volatile var engine: CallEngine? = null
            private set
        @Volatile var room: String = ""
            private set

        fun start(ctx: Context, name: String, room: String) {
            val i = Intent(ctx, CallService::class.java).putExtra(EXTRA_NAME, name).putExtra(EXTRA_ROOM, room)
            ctx.startForegroundService(i)
        }

        fun stop(ctx: Context) {
            ctx.startService(Intent(ctx, CallService::class.java).setAction(ACTION_LEAVE))
        }
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_LEAVE) {
            engine?.leave()
            engine = null
            stopForeground(STOP_FOREGROUND_REMOVE)
            stopSelf()
            return START_NOT_STICKY
        }
        val name = intent?.getStringExtra(EXTRA_NAME) ?: "Invitado"
        val r = intent?.getStringExtra(EXTRA_ROOM) ?: return START_NOT_STICKY

        createChannel()
        val n = notification("Sala $r")
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            startForeground(1, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE)
        } else {
            startForeground(1, n)
        }

        if (engine == null) {
            room = r
            engine = CallEngine(applicationContext, name, r).also { it.start() }
        }
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        engine?.leave()
        engine = null
        super.onDestroy()
    }

    private fun createChannel() {
        val nm = getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(NotificationChannel(CHANNEL, "Llamada en curso", NotificationManager.IMPORTANCE_LOW))
    }

    private fun notification(text: String): Notification {
        val open = PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE)
        val leave = PendingIntent.getService(this, 1, Intent(this, CallService::class.java).setAction(ACTION_LEAVE), PendingIntent.FLAG_IMMUTABLE)
        return Notification.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_mic)
            .setContentTitle("Voz · llamada en curso")
            .setContentText(text)
            .setContentIntent(open)
            .addAction(Notification.Action.Builder(null, "Salir", leave).build())
            .setOngoing(true)
            .build()
    }
}
