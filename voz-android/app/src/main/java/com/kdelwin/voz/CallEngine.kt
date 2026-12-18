package com.kdelwin.voz

import android.content.Context
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.os.Handler
import android.os.Looper
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import org.json.JSONArray
import org.json.JSONObject
import org.webrtc.AudioSource
import org.webrtc.AudioTrack
import org.webrtc.DataChannel
import org.webrtc.IceCandidate
import org.webrtc.MediaConstraints
import org.webrtc.MediaStream
import org.webrtc.PeerConnection
import org.webrtc.PeerConnectionFactory
import org.webrtc.SdpObserver
import org.webrtc.SessionDescription
import org.webrtc.audio.JavaAudioDeviceModule
import java.util.concurrent.Executors
import java.util.concurrent.ScheduledFuture
import java.util.concurrent.TimeUnit

/**
 * Llamada de voz: señalización con el servidor de salas + WebRTC con cada persona.
 * Habla el mismo protocolo que la versión web (https://netflix-sync-kdelwin.onrender.com).
 * Toda la lógica corre en un solo hilo (`exec`); la interfaz recibe copias del estado.
 */
class CallEngine(
    private val ctx: Context,
    private val myName: String,
    private val room: String,
) {
    companion object {
        const val SERVER = "wss://netflix-sync-kdelwin.onrender.com"
        const val WEB = "https://netflix-sync-kdelwin.onrender.com"
        private const val SPEAKING = 0.03
    }

    // ---------- Estado para la interfaz ----------
    data class Person(val id: String, val name: String, val conn: String, val muted: Boolean, val speaking: Boolean)
    data class Bot(val hostName: String, val speaking: Boolean)
    data class State(
        val status: String = "Conectando…",
        val online: Boolean = false,
        val people: List<Person> = emptyList(),
        val meSpeaking: Boolean = false,
        val muted: Boolean = false,
        val bot: Bot? = null,
        val error: String? = null,
        val ended: Boolean = false,
    )

    var onState: ((State) -> Unit)? = null
    @Volatile var state = State()
        private set

    private val main = Handler(Looper.getMainLooper())
    private val exec = Executors.newSingleThreadScheduledExecutor()
    private val http = OkHttpClient.Builder().pingInterval(20, TimeUnit.SECONDS).build()
    private val audio = ctx.getSystemService(Context.AUDIO_SERVICE) as AudioManager

    private lateinit var factory: PeerConnectionFactory
    private lateinit var adm: JavaAudioDeviceModule
    private lateinit var source: AudioSource
    private lateinit var track: AudioTrack

    private class Peer(val id: String, var name: String, val pc: PeerConnection) {
        var hasRemote = false
        val queued = mutableListOf<IceCandidate>()
        var conn = "Conectando…"
        var muted = false
        var level = 0.0
    }

    private val peers = LinkedHashMap<String, Peer>()
    private var ws: WebSocket? = null
    private var meId = ""
    private var muted = false
    private var meLevel = 0.0
    private var bot: Bot? = null
    private var leaving = false
    private var statsTask: ScheduledFuture<*>? = null
    private var oldAudioMode = AudioManager.MODE_NORMAL

    private val iceServers = listOf(
        PeerConnection.IceServer.builder(listOf("stun:stun.l.google.com:19302", "stun:stun1.l.google.com:19302")).createIceServer(),
        PeerConnection.IceServer.builder("stun:stun.cloudflare.com:3478").createIceServer(),
    )

    /** Ejecuta en el hilo de la llamada; si ya se colgó, ignora. */
    private fun onExec(r: () -> Unit) {
        if (exec.isShutdown) return
        try { exec.execute(r) } catch (_: Exception) {}
    }

    // ---------- Inicio / fin ----------
    fun start() = onExec {
        PeerConnectionFactory.initialize(PeerConnectionFactory.InitializationOptions.builder(ctx.applicationContext).createInitializationOptions())
        adm = JavaAudioDeviceModule.builder(ctx.applicationContext)
            .setUseHardwareAcousticEchoCanceler(true)
            .setUseHardwareNoiseSuppressor(true)
            .createAudioDeviceModule()
        factory = PeerConnectionFactory.builder().setAudioDeviceModule(adm).createPeerConnectionFactory()
        val c = MediaConstraints().apply {
            mandatory.add(MediaConstraints.KeyValuePair("googEchoCancellation", "true"))
            mandatory.add(MediaConstraints.KeyValuePair("googNoiseSuppression", "true"))
            mandatory.add(MediaConstraints.KeyValuePair("googAutoGainControl", "true"))
            mandatory.add(MediaConstraints.KeyValuePair("googHighpassFilter", "true"))
        }
        source = factory.createAudioSource(c)
        track = factory.createAudioTrack("microfono", source)
        setupAudioRoute()
        connect()
        statsTask = exec.scheduleWithFixedDelay({ pollStats() }, 500, 300, TimeUnit.MILLISECONDS)
    }

    fun setMuted(m: Boolean) = onExec {
        muted = m
        track.setEnabled(!m)
        send(JSONObject().put("type", "status").put("muted", m))
        publish()
    }

    fun leave() = onExec {
        leaving = true
        statsTask?.cancel(false)
        ws?.close(1000, null)
        ws = null
        closePeers()
        try { track.dispose() } catch (_: Exception) {}
        try { source.dispose() } catch (_: Exception) {}
        try { factory.dispose() } catch (_: Exception) {}
        try { adm.release() } catch (_: Exception) {}
        restoreAudioRoute()
        state = state.copy(ended = true)
        val s = state
        main.post { onState?.invoke(s) }
        exec.shutdown()
    }

    private fun setupAudioRoute() {
        oldAudioMode = audio.mode
        audio.mode = AudioManager.MODE_IN_COMMUNICATION
        val outs = audio.getDevices(AudioManager.GET_DEVICES_OUTPUTS)
        val headset = outs.any {
            it.type == AudioDeviceInfo.TYPE_WIRED_HEADSET || it.type == AudioDeviceInfo.TYPE_WIRED_HEADPHONES ||
                it.type == AudioDeviceInfo.TYPE_BLUETOOTH_SCO || it.type == AudioDeviceInfo.TYPE_BLUETOOTH_A2DP ||
                it.type == AudioDeviceInfo.TYPE_USB_HEADSET
        }
        @Suppress("DEPRECATION")
        audio.isSpeakerphoneOn = !headset
    }

    private fun restoreAudioRoute() {
        @Suppress("DEPRECATION")
        audio.isSpeakerphoneOn = false
        audio.mode = oldAudioMode
    }

    // ---------- Servidor de salas ----------
    private fun connect() {
        if (leaving) return
        setStatus("Conectando…", online = false)
        val req = Request.Builder().url(SERVER).build()
        ws = http.newWebSocket(req, object : WebSocketListener() {
            override fun onOpen(webSocket: WebSocket, response: Response) {
                onExec {
                    send(JSONObject().put("type", "join").put("app", "voz").put("room", room).put("name", myName))
                    if (muted) send(JSONObject().put("type", "status").put("muted", true))
                }
            }

            override fun onMessage(webSocket: WebSocket, text: String) {
                onExec { if (webSocket === ws) handle(text) }
            }

            override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                onExec { if (webSocket === ws) dropped() }
            }

            override fun onClosed(webSocket: WebSocket, code: Int, reason: String) {
                onExec { if (webSocket === ws) dropped() }
            }
        })
    }

    private fun dropped() {
        ws = null
        closePeers()
        bot = null
        if (leaving) return
        setStatus("Reconectando…", online = false)
        try { exec.schedule({ connect() }, 2500, TimeUnit.MILLISECONDS) } catch (_: Exception) {}
    }

    private fun send(o: JSONObject) {
        ws?.send(o.toString())
    }

    private fun handle(text: String) {
        val m = try { JSONObject(text) } catch (_: Exception) { return }
        when (m.optString("type")) {
            "peers" -> {
                meId = m.optString("you")
                val b = m.optJSONObject("bot")
                bot = b?.let { Bot(it.optString("name"), false) }
                val arr = m.optJSONArray("peers") ?: JSONArray()
                for (i in 0 until arr.length()) {
                    val p = arr.getJSONObject(i)
                    makePeer(p.optString("id"), p.optString("name", "Invitado"), initiator = true)
                }
                updateCount()
            }
            "presence" -> {
                val id = m.optString("id")
                if (id == meId) return
                if (m.optString("event") == "join") {
                    if (!peers.containsKey(id)) makePeer(id, m.optString("name", "Invitado"), initiator = false)
                } else {
                    peers.remove(id)?.let { closePeer(it) }
                }
                updateCount()
            }
            "signal" -> {
                val from = m.optString("from")
                val peer = peers[from] ?: makePeer(from, m.optString("name", "Invitado"), initiator = false) ?: return
                val data = m.optJSONObject("data") ?: return
                val sdp = data.optJSONObject("sdp")
                val cand = data.optJSONObject("candidate")
                if (sdp != null) onRemoteSdp(peer, sdp) else if (cand != null) onRemoteCandidate(peer, cand)
            }
            "status" -> {
                peers[m.optString("id")]?.muted = m.optBoolean("muted")
                publish()
            }
            "bot" -> {
                when (m.optString("state")) {
                    "on" -> bot = Bot(m.optString("name"), false)
                    "off" -> bot = null
                    "speaking" -> bot = bot?.copy(speaking = true)
                    "quiet" -> bot = bot?.copy(speaking = false)
                }
                publish()
            }
        }
    }

    // ---------- WebRTC ----------
    private fun makePeer(id: String, name: String, initiator: Boolean): Peer? {
        val config = PeerConnection.RTCConfiguration(iceServers).apply {
            sdpSemantics = PeerConnection.SdpSemantics.UNIFIED_PLAN
            continualGatheringPolicy = PeerConnection.ContinualGatheringPolicy.GATHER_CONTINUALLY
        }
        var peerRef: Peer? = null
        val pc = factory.createPeerConnection(config, object : PeerConnection.Observer {
            override fun onIceCandidate(c: IceCandidate) {
                onExec {
                    val cj = JSONObject().put("candidate", c.sdp).put("sdpMid", c.sdpMid).put("sdpMLineIndex", c.sdpMLineIndex)
                    send(JSONObject().put("type", "signal").put("to", id).put("data", JSONObject().put("candidate", cj)))
                }
            }

            override fun onConnectionChange(newState: PeerConnection.PeerConnectionState) {
                onExec {
                    peerRef?.conn = when (newState) {
                        PeerConnection.PeerConnectionState.CONNECTED -> "En la llamada"
                        PeerConnection.PeerConnectionState.DISCONNECTED -> "Conexión inestable"
                        PeerConnection.PeerConnectionState.FAILED -> "Sin conexión"
                        else -> "Conectando…"
                    }
                    publish()
                }
            }

            override fun onSignalingChange(s: PeerConnection.SignalingState) {}
            override fun onIceConnectionChange(s: PeerConnection.IceConnectionState) {}
            override fun onIceConnectionReceivingChange(b: Boolean) {}
            override fun onIceGatheringChange(s: PeerConnection.IceGatheringState) {}
            override fun onIceCandidatesRemoved(c: Array<out IceCandidate>) {}
            override fun onAddStream(s: MediaStream) {}
            override fun onRemoveStream(s: MediaStream) {}
            override fun onDataChannel(d: DataChannel) {}
            override fun onRenegotiationNeeded() {}
        }) ?: run {
            state = state.copy(error = "No se pudo crear la conexión")
            publish()
            return null
        }
        pc.addTrack(track, listOf("voz"))
        val peer = Peer(id, name, pc)
        peerRef = peer
        peers[id] = peer
        publish()

        if (initiator) {
            pc.createOffer(sdpObs(onCreate = { desc ->
                pc.setLocalDescription(sdpObs(onSet = { onExec { sendSdp(id, desc) } }), desc)
            }), MediaConstraints())
        }
        return peer
    }

    private fun sendSdp(to: String, desc: SessionDescription) {
        val sdp = JSONObject().put("type", desc.type.canonicalForm()).put("sdp", desc.description)
        send(JSONObject().put("type", "signal").put("to", to).put("data", JSONObject().put("sdp", sdp)))
    }

    private fun onRemoteSdp(peer: Peer, j: JSONObject) {
        val type = SessionDescription.Type.fromCanonicalForm(j.optString("type"))
        val desc = SessionDescription(type, j.optString("sdp"))
        peer.pc.setRemoteDescription(sdpObs(onSet = {
            onExec {
                peer.hasRemote = true
                peer.queued.forEach { peer.pc.addIceCandidate(it) }
                peer.queued.clear()
                if (type == SessionDescription.Type.OFFER) {
                    peer.pc.createAnswer(sdpObs(onCreate = { ans ->
                        peer.pc.setLocalDescription(sdpObs(onSet = { onExec { sendSdp(peer.id, ans) } }), ans)
                    }), MediaConstraints())
                }
            }
        }), desc)
    }

    private fun onRemoteCandidate(peer: Peer, j: JSONObject) {
        val c = IceCandidate(j.optString("sdpMid"), j.optInt("sdpMLineIndex"), j.optString("candidate"))
        if (c.sdp.isNullOrEmpty()) return
        if (peer.hasRemote) peer.pc.addIceCandidate(c) else peer.queued.add(c)
    }

    private fun closePeer(p: Peer) {
        try { p.pc.close() } catch (_: Exception) {}
        try { p.pc.dispose() } catch (_: Exception) {}
    }

    private fun closePeers() {
        peers.values.forEach { closePeer(it) }
        peers.clear()
    }

    // Nivel de audio de cada persona y del micrófono, para el aro verde
    private fun pollStats() {
        if (peers.isEmpty()) {
            if (meLevel != 0.0) { meLevel = 0.0; publish() }
            return
        }
        var first = true
        for (p in peers.values.toList()) {
            val takeLocal = first
            first = false
            p.pc.getStats { report ->
                var remote = 0.0
                var local = -1.0
                for (s in report.statsMap.values) {
                    if (s.type == "inbound-rtp" && s.members["kind"] == "audio") {
                        remote = (s.members["audioLevel"] as? Number)?.toDouble() ?: 0.0
                    } else if (takeLocal && s.type == "media-source" && s.members["kind"] == "audio") {
                        local = (s.members["audioLevel"] as? Number)?.toDouble() ?: 0.0
                    }
                }
                onExec {
                    p.level = remote
                    if (local >= 0) meLevel = local
                    publish()
                }
            }
        }
    }

    // ---------- Publicar estado ----------
    private fun updateCount() {
        val n = peers.size + 1
        setStatus(if (n == 1) "Solo tú · comparte el código" else "$n en la llamada", online = true)
    }

    private fun setStatus(s: String, online: Boolean) {
        state = state.copy(status = s, online = online)
        publish()
    }

    private fun publish() {
        val b = bot
        val people = peers.values.map {
            val botFromHere = b != null && b.speaking && b.hostName == it.name
            Person(it.id, it.name, it.conn, it.muted, it.level > SPEAKING && !botFromHere)
        }
        state = state.copy(people = people, meSpeaking = !muted && meLevel > SPEAKING, muted = muted, bot = b)
        val s = state
        main.post { onState?.invoke(s) }
    }

    private fun sdpObs(onCreate: (SessionDescription) -> Unit = {}, onSet: () -> Unit = {}) = object : SdpObserver {
        override fun onCreateSuccess(d: SessionDescription) = onCreate(d)
        override fun onSetSuccess() = onSet()
        override fun onCreateFailure(e: String?) {}
        override fun onSetFailure(e: String?) {}
    }
}
