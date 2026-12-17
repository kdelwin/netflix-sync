package com.kdelwin.netflixsync

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.ComponentName
import android.content.Intent
import android.content.pm.ServiceInfo
import android.media.session.MediaController
import android.media.session.MediaSessionManager
import android.media.session.PlaybackState
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.SystemClock
import android.widget.Toast
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import org.json.JSONObject
import java.util.concurrent.TimeUnit
import kotlin.math.abs

/**
 * Mantiene la conexión con el servidor de salas y controla la app oficial de Netflix
 * a través de su MediaSession (play, pausa y seekTo).
 */
class SyncService : Service() {

    companion object {
        const val NETFLIX = "com.netflix.mediaclient"
        const val ACTION_STOP = "STOP"
        const val ACTION_SYNC = "SYNC"
        private const val CHANNEL = "sync"
        private const val SEEK_TOLERANCE_MS = 1500L
        private const val SEEK_DETECT_MS = 2500L

        var status = "Desconectado"
            private set
        var onStatus: ((String) -> Unit)? = null
    }

    private val main = Handler(Looper.getMainLooper())
    private val client = OkHttpClient.Builder().pingInterval(20, TimeUnit.SECONDS).build()
    private var ws: WebSocket? = null
    private var running = false

    private lateinit var msm: MediaSessionManager
    private val listenerComponent by lazy { ComponentName(this, MediaListener::class.java) }
    private var controller: MediaController? = null

    private var suppressUntil = 0L
    private var lastState = -1          // solo PLAYING o PAUSED
    private var lastPos = -1L
    private var lastPosAt = 0L

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_STOP -> { stopAll(); return START_NOT_STICKY }
            ACTION_SYNC -> { sendJson(JSONObject().put("type", "request_state")); return START_STICKY }
        }
        startAll()
        return START_STICKY
    }

    // ---------- Ciclo de vida ----------

    private fun startAll() {
        createChannel()
        val n = buildNotification("Conectando…")
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(1, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)
        } else {
            startForeground(1, n)
        }

        if (!running) {
            running = true
            msm = getSystemService(MediaSessionManager::class.java)
            try {
                msm.addOnActiveSessionsChangedListener(sessionsListener, listenerComponent, main)
                refreshController()
            } catch (e: SecurityException) {
                setStatus("Falta el permiso de acceso a notificaciones")
            }
        }
        connect()
    }

    private fun stopAll() {
        running = false
        main.removeCallbacksAndMessages(null)
        ws?.close(1000, null)
        ws = null
        controller?.unregisterCallback(callback)
        controller = null
        try { msm.removeOnActiveSessionsChangedListener(sessionsListener) } catch (_: Exception) {}
        setStatus("Desconectado")
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    override fun onDestroy() {
        running = false
        ws?.close(1000, null)
        controller?.unregisterCallback(callback)
        super.onDestroy()
    }

    // ---------- Sesión de medios de Netflix ----------

    private val sessionsListener = MediaSessionManager.OnActiveSessionsChangedListener { list ->
        attach(list?.firstOrNull { it.packageName == NETFLIX })
    }

    private fun refreshController() {
        try {
            attach(msm.getActiveSessions(listenerComponent).firstOrNull { it.packageName == NETFLIX })
        } catch (e: SecurityException) {
            setStatus("Falta el permiso de acceso a notificaciones")
        }
    }

    private fun attach(c: MediaController?) {
        if (c?.sessionToken == controller?.sessionToken) return
        controller?.unregisterCallback(callback)
        controller = c
        lastState = -1
        lastPos = -1
        if (c != null) {
            c.registerCallback(callback, main)
            remember(c.playbackState)
            toast("Netflix detectado ✔")
        }
        updateNotification()
    }

    private val callback = object : MediaController.Callback() {
        override fun onPlaybackStateChanged(state: PlaybackState?) {
            state ?: return
            val st = state.state
            if (st != PlaybackState.STATE_PLAYING && st != PlaybackState.STATE_PAUSED) return

            val pos = positionOf(state)
            if (SystemClock.elapsedRealtime() >= suppressUntil) {
                if (st != lastState && lastState != -1) {
                    send(if (st == PlaybackState.STATE_PLAYING) "play" else "pause", pos, st)
                } else if (lastPos >= 0 && abs(pos - expectedPos()) > SEEK_DETECT_MS) {
                    send("seek", pos, st)
                }
            }
            remember(state)
        }

        override fun onSessionDestroyed() {
            attach(null)
        }
    }

    private fun positionOf(state: PlaybackState?): Long {
        state ?: return 0
        if (state.state != PlaybackState.STATE_PLAYING) return state.position
        val elapsed = SystemClock.elapsedRealtime() - state.lastPositionUpdateTime
        return state.position + (elapsed * state.playbackSpeed).toLong()
    }

    private fun expectedPos(): Long =
        if (lastState == PlaybackState.STATE_PLAYING) lastPos + (SystemClock.elapsedRealtime() - lastPosAt)
        else lastPos

    private fun remember(state: PlaybackState?) {
        state ?: return
        val st = state.state
        if (st != PlaybackState.STATE_PLAYING && st != PlaybackState.STATE_PAUSED) return
        lastState = st
        lastPos = positionOf(state)
        lastPosAt = SystemClock.elapsedRealtime()
    }

    /** Aplica lo que hizo el amigo. */
    private fun apply(m: JSONObject) {
        val c = controller
        if (c == null) {
            toast("Abra Netflix y ponga el mismo título")
            return
        }
        val type = m.optString("type")
        val time = m.optLong("time")
        val paused = m.optBoolean("paused")

        suppressUntil = SystemClock.elapsedRealtime() + 1500
        val current = positionOf(c.playbackState)
        if (type == "seek" || abs(current - time) > SEEK_TOLERANCE_MS) c.transportControls.seekTo(time)

        val pause = type == "pause" || ((type == "state" || type == "seek") && paused)
        if (pause) c.transportControls.pause() else c.transportControls.play()
    }

    // ---------- WebSocket ----------

    private fun connect() {
        ws?.close(1000, null)
        val p = getSharedPreferences("cfg", MODE_PRIVATE)
        val url = p.getString("server", "").orEmpty().trim()
        val room = p.getString("room", "").orEmpty().trim().uppercase()
        val name = p.getString("name", "").orEmpty().trim().ifEmpty { "Android" }
        if (url.isEmpty() || room.isEmpty()) { setStatus("Falta servidor o sala"); return }

        val req = try { Request.Builder().url(url).build() } catch (e: IllegalArgumentException) {
            setStatus("URL de servidor inválida"); return
        }
        setStatus("Conectando…")

        ws = client.newWebSocket(req, object : WebSocketListener() {
            override fun onOpen(webSocket: WebSocket, response: Response) {
                webSocket.send(JSONObject().put("type", "join").put("room", room).put("name", name).toString())
                webSocket.send(JSONObject().put("type", "request_state").toString())
                main.post { setStatus("Conectado a sala $room") }
            }

            override fun onMessage(webSocket: WebSocket, text: String) {
                main.post { handle(text) }
            }

            override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                main.post { retry(webSocket) }
            }

            override fun onClosed(webSocket: WebSocket, code: Int, reason: String) {
                main.post { retry(webSocket) }
            }
        })
    }

    private fun retry(socket: WebSocket) {
        if (!running || socket !== ws) return
        setStatus("Reconectando…")
        main.postDelayed({ if (running) connect() }, 3000)
    }

    private fun handle(text: String) {
        val m = try { JSONObject(text) } catch (e: Exception) { return }
        when (val type = m.optString("type")) {
            "presence" -> {
                val who = m.optString("name")
                val count = m.optInt("count")
                toast(if (m.optString("event") == "join") "$who entró a la sala ($count)" else "$who salió de la sala ($count)")
            }
            "request_state" -> {
                val c = controller ?: return
                val st = c.playbackState ?: return
                send("state", positionOf(st), st.state)
            }
            "play", "pause", "seek", "state" -> {
                val label = mapOf("play" to "▶ reprodujo", "pause" to "⏸ pausó", "seek" to "⏩ cambió la posición")[type]
                if (label != null) toast("${m.optString("from")} $label")
                apply(m)
            }
        }
    }

    private fun send(type: String, pos: Long, state: Int) {
        sendJson(
            JSONObject()
                .put("type", type)
                .put("time", pos)
                .put("paused", state != PlaybackState.STATE_PLAYING)
                .put("url", "")
        )
    }

    private fun sendJson(o: JSONObject) {
        ws?.send(o.toString())
    }

    // ---------- UI ----------

    private fun setStatus(s: String) {
        status = s
        onStatus?.invoke(s)
        updateNotification()
    }

    private fun toast(s: String) = Toast.makeText(this, s, Toast.LENGTH_SHORT).show()

    private fun createChannel() {
        val nm = getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(NotificationChannel(CHANNEL, "Sincronización", NotificationManager.IMPORTANCE_LOW))
    }

    private fun buildNotification(text: String): Notification {
        val open = PendingIntent.getActivity(
            this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE
        )
        return Notification.Builder(this, CHANNEL)
            .setSmallIcon(android.R.drawable.ic_media_play)
            .setContentTitle("Netflix Sync")
            .setContentText(text)
            .setContentIntent(open)
            .setOngoing(true)
            .build()
    }

    private fun updateNotification() {
        if (!running) return
        val extra = if (controller != null) " · Netflix ✔" else " · Netflix no detectado"
        getSystemService(NotificationManager::class.java).notify(1, buildNotification(status + extra))
    }
}
