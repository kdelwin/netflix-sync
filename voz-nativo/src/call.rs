//! Señalización con el servidor de salas y conexiones WebRTC con cada persona.
//! Habla el mismo protocolo que la versión web (https://netflix-sync-kdelwin.onrender.com).

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use rtc::media::Sample;
use rtc::media_stream::MediaStreamTrack;
use rtc::rtp_transceiver::rtp_sender::{
    RTCRtpCodec, RTCRtpCodecParameters, RTCRtpCodingParameters, RTCRtpEncodingParameters, RtpCodecKind,
};
use serde_json::{Value, json};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio_tungstenite::tungstenite::Message;
use webrtc::media_stream::track_local::TrackLocal;
use webrtc::media_stream::track_local::static_sample::TrackLocalStaticSample;
use webrtc::media_stream::track_remote::{TrackRemote, TrackRemoteEvent};
use webrtc::peer_connection::{
    MediaEngine, PeerConnection, PeerConnectionBuilder, PeerConnectionEventHandler, RTCConfigurationBuilder,
    RTCIceCandidateInit, RTCIceServer, RTCPeerConnectionIceEvent, RTCPeerConnectionState, RTCSdpType,
    RTCSessionDescription, Registry, register_default_interceptors,
};

use crate::audio::{AudioBus, PeerDecoder};

pub const SERVER: &str = "wss://netflix-sync-kdelwin.onrender.com";
const OPUS_PT: u8 = 111; // el mismo número que usa Chrome

// ---------------- Estado que ve la interfaz ----------------

#[derive(Clone, Debug, PartialEq)]
pub enum Conn {
    Connecting,
    Connected,
    Unstable,
    Failed,
}

#[derive(Clone, Debug)]
pub struct PersonView {
    pub id: String,
    pub name: String,
    pub conn: Conn,
    pub muted: bool,
}

#[derive(Clone, Debug, Default)]
pub struct BotView {
    pub host_name: String,
    pub speaking: bool,
}

#[derive(Clone, Debug, Default)]
pub struct CallView {
    pub status: String,
    pub online: bool,
    pub people: Vec<PersonView>,
    pub bot: Option<BotView>,
    pub error: Option<String>,
    pub ended: bool,
}

pub type SharedView = Arc<Mutex<CallView>>;

pub enum Cmd {
    Mute(bool),
    Leave,
}

// ---------------- Conexión con cada persona ----------------

type Pc = Arc<dyn PeerConnection>;

struct Peer {
    pc: Pc,
    has_remote: bool,
    queued: Vec<RTCIceCandidateInit>,
}

#[derive(Clone)]
struct Handler {
    id: String,
    out: UnboundedSender<String>,
    view: SharedView,
    bus: Arc<AudioBus>,
}

fn set_conn(view: &SharedView, id: &str, conn: Conn) {
    if let Some(p) = view.lock().unwrap().people.iter_mut().find(|p| p.id == id) {
        p.conn = conn;
    }
}

#[async_trait::async_trait]
impl PeerConnectionEventHandler for Handler {
    async fn on_ice_candidate(&self, event: RTCPeerConnectionIceEvent) {
        if let Ok(init) = event.candidate.to_json() {
            let msg = json!({ "type": "signal", "to": self.id, "data": { "candidate": init } });
            let _ = self.out.send(msg.to_string());
        }
    }

    async fn on_connection_state_change(&self, state: RTCPeerConnectionState) {
        let c = match state {
            RTCPeerConnectionState::Connected => Conn::Connected,
            RTCPeerConnectionState::Disconnected => Conn::Unstable,
            RTCPeerConnectionState::Failed => Conn::Failed,
            _ => Conn::Connecting,
        };
        set_conn(&self.view, &self.id, c);
    }

    async fn on_track(&self, track: Arc<dyn TrackRemote>) {
        if track.kind().await != RtpCodecKind::Audio {
            return;
        }
        let (id, bus) = (self.id.clone(), self.bus.clone());
        tokio::spawn(async move {
            let Ok(mut dec) = PeerDecoder::new() else { return };
            while let Some(evt) = track.poll().await {
                match evt {
                    TrackRemoteEvent::OnRtpPacket(pkt) => {
                        if pkt.payload.is_empty() {
                            continue;
                        }
                        if let Some(pcm) = dec.decode(&pkt.payload) {
                            bus.push_peer(&id, pcm);
                        }
                    }
                    TrackRemoteEvent::OnEnded => break,
                    _ => {}
                }
            }
        });
    }
}

fn opus_codec() -> RTCRtpCodec {
    RTCRtpCodec {
        mime_type: "audio/opus".to_owned(),
        clock_rate: 48_000,
        channels: 2,
        sdp_fmtp_line: "minptime=10;useinbandfec=1".to_owned(),
        rtcp_feedback: vec![],
    }
}

async fn new_peer(handler: Handler, track: Arc<dyn TrackLocal>) -> anyhow::Result<Pc> {
    let mut me = MediaEngine::default();
    me.register_codec(
        RTCRtpCodecParameters { rtp_codec: opus_codec(), payload_type: OPUS_PT, ..Default::default() },
        RtpCodecKind::Audio,
    )?;
    let registry = register_default_interceptors(Registry::new(), &mut me)?;
    let config = RTCConfigurationBuilder::new()
        .with_ice_servers(vec![RTCIceServer {
            urls: vec![
                "stun:stun.l.google.com:19302".to_owned(),
                "stun:stun1.l.google.com:19302".to_owned(),
                "stun:stun.cloudflare.com:3478".to_owned(),
            ],
            ..Default::default()
        }])
        .build();
    let pc = PeerConnectionBuilder::new()
        .with_configuration(config)
        .with_media_engine(me)
        .with_interceptor_registry(registry)
        .with_handler(Arc::new(handler))
        .with_udp_addrs(vec!["0.0.0.0:0"])
        .build()
        .await?;
    let pc: Pc = Arc::new(pc);
    pc.add_track(track).await?;
    Ok(pc)
}

// ---------------- Bucle de la llamada ----------------

pub struct CallParams {
    pub name: String,
    pub room: String,
}

/// Corre la llamada hasta que el usuario sale. Se reconecta solo si se cae el servidor.
pub async fn run(params: CallParams, view: SharedView, bus: Arc<AudioBus>, mut cmds: UnboundedReceiver<Cmd>, opus_rx: UnboundedReceiver<Vec<u8>>) {
    // Pista local única: el mismo audio va a todas las conexiones
    let ssrc: u32 = rand::random();
    let local = TrackLocalStaticSample::new(
        Instant::now(),
        MediaStreamTrack::new(
            "voz".to_owned(),
            "microfono".to_owned(),
            "microfono".to_owned(),
            RtpCodecKind::Audio,
            vec![RTCRtpEncodingParameters {
                rtp_coding_parameters: RTCRtpCodingParameters { ssrc: Some(ssrc), ..Default::default() },
                codec: opus_codec(),
                ..Default::default()
            }],
        ),
    );
    let local = match local {
        Ok(t) => Arc::new(t),
        Err(e) => {
            view.lock().unwrap().error = Some(format!("No se pudo crear el audio: {e}"));
            return;
        }
    };

    // Opus -> red
    {
        let local = local.clone();
        let mut opus_rx = opus_rx;
        tokio::spawn(async move {
            while let Some(pkt) = opus_rx.recv().await {
                let sample = Sample {
                    data: Bytes::from(pkt),
                    timestamp: Instant::now(),
                    duration: Duration::from_millis(20),
                    packet_timestamp: 0,
                    prev_dropped_packets: 0,
                    prev_padding_packets: 0,
                };
                let _ = local.write_sample(ssrc, OPUS_PT, &sample, &[]).await;
            }
        });
    }
    let track: Arc<dyn TrackLocal> = local.clone();

    loop {
        let leave = session(&params, &view, &bus, &mut cmds, &track).await;
        bus.clear_peers();
        {
            let mut v = view.lock().unwrap();
            v.people.clear();
            v.bot = None;
            v.online = false;
        }
        if leave {
            break;
        }
        view.lock().unwrap().status = "Reconectando…".into();
        tokio::time::sleep(Duration::from_millis(2500)).await;
    }
    bus.running.store(false, Ordering::Relaxed);
    view.lock().unwrap().ended = true;
}

/// Una conexión con el servidor. Devuelve `true` si el usuario salió.
async fn session(params: &CallParams, view: &SharedView, bus: &Arc<AudioBus>, cmds: &mut UnboundedReceiver<Cmd>, track: &Arc<dyn TrackLocal>) -> bool {
    view.lock().unwrap().status = "Conectando…".into();
    let server = std::env::var("VOZ_SERVER").unwrap_or_else(|_| SERVER.to_string());
    let ws = match tokio_tungstenite::connect_async(server.as_str()).await {
        Ok((ws, _)) => ws,
        Err(e) => {
            view.lock().unwrap().status = format!("Sin conexión con el servidor ({e})");
            return false;
        }
    };
    let (mut ws_tx, mut ws_rx) = ws.split();
    let (out_tx, mut out_rx) = unbounded_channel::<String>();
    let writer = tokio::spawn(async move {
        while let Some(m) = out_rx.recv().await {
            if ws_tx.send(Message::Text(m.into())).await.is_err() {
                break;
            }
        }
        let _ = ws_tx.close().await;
    });

    let _ = out_tx.send(json!({ "type": "join", "app": "voz", "room": params.room, "name": params.name }).to_string());
    if bus.muted.load(Ordering::Relaxed) {
        let _ = out_tx.send(json!({ "type": "status", "muted": true }).to_string());
    }

    let mut me_id = String::new();
    let mut peers: HashMap<String, Peer> = HashMap::new();
    let mut ping = tokio::time::interval(Duration::from_secs(25));

    let handler_for = |id: &str| Handler { id: id.to_string(), out: out_tx.clone(), view: view.clone(), bus: bus.clone() };

    let left = loop {
        tokio::select! {
            msg = ws_rx.next() => {
                let Some(Ok(msg)) = msg else { break false };
                let Message::Text(text) = msg else { continue };
                let Ok(m) = serde_json::from_str::<Value>(&text) else { continue };
                let ty = m["type"].as_str().unwrap_or("");
                match ty {
                    "peers" => {
                        me_id = m["you"].as_str().unwrap_or("").to_string();
                        {
                            let mut v = view.lock().unwrap();
                            v.online = true;
                            v.bot = m["bot"].as_object().map(|b| BotView { host_name: b.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string(), speaking: false });
                        }
                        for p in m["peers"].as_array().cloned().unwrap_or_default() {
                            let id = p["id"].as_str().unwrap_or("").to_string();
                            let name = p["name"].as_str().unwrap_or("Invitado").to_string();
                            add_person(view, &id, &name);
                            match new_peer(handler_for(&id), track.clone()).await {
                                Ok(pc) => {
                                    if let Ok(offer) = pc.create_offer(None).await {
                                        if pc.set_local_description(offer).await.is_ok() {
                                            if let Some(desc) = pc.local_description().await {
                                                let _ = out_tx.send(json!({ "type": "signal", "to": id, "data": { "sdp": desc } }).to_string());
                                            }
                                        }
                                    }
                                    peers.insert(id, Peer { pc, has_remote: false, queued: vec![] });
                                }
                                Err(e) => set_error(view, &format!("WebRTC: {e}")),
                            }
                        }
                        update_status(view);
                    }
                    "presence" => {
                        let id = m["id"].as_str().unwrap_or("").to_string();
                        if id == me_id { continue; }
                        let name = m["name"].as_str().unwrap_or("Invitado").to_string();
                        if m["event"] == "join" {
                            add_person(view, &id, &name);
                        } else {
                            if let Some(p) = peers.remove(&id) { let _ = p.pc.close().await; }
                            bus.remove_peer(&id);
                            view.lock().unwrap().people.retain(|p| p.id != id);
                        }
                        update_status(view);
                    }
                    "signal" => {
                        let from = m["from"].as_str().unwrap_or("").to_string();
                        let name = m["name"].as_str().unwrap_or("Invitado").to_string();
                        if !peers.contains_key(&from) {
                            add_person(view, &from, &name);
                            match new_peer(handler_for(&from), track.clone()).await {
                                Ok(pc) => { peers.insert(from.clone(), Peer { pc, has_remote: false, queued: vec![] }); }
                                Err(e) => { set_error(view, &format!("WebRTC: {e}")); continue; }
                            }
                        }
                        let peer = peers.get_mut(&from).unwrap();
                        let data = &m["data"];
                        if let Some(sdp) = data.get("sdp") {
                            let Ok(desc) = serde_json::from_value::<RTCSessionDescription>(sdp.clone()) else { continue };
                            let is_offer = desc.sdp_type == RTCSdpType::Offer;
                            if peer.pc.set_remote_description(desc).await.is_err() { continue; }
                            peer.has_remote = true;
                            for c in peer.queued.drain(..) { let _ = peer.pc.add_ice_candidate(c).await; }
                            if is_offer {
                                if let Ok(answer) = peer.pc.create_answer(None).await {
                                    if peer.pc.set_local_description(answer).await.is_ok() {
                                        if let Some(desc) = peer.pc.local_description().await {
                                            let _ = out_tx.send(json!({ "type": "signal", "to": from, "data": { "sdp": desc } }).to_string());
                                        }
                                    }
                                }
                            }
                        } else if let Some(c) = data.get("candidate") {
                            if c.is_null() { continue; }
                            let Ok(init) = serde_json::from_value::<RTCIceCandidateInit>(c.clone()) else { continue };
                            if peer.has_remote { let _ = peer.pc.add_ice_candidate(init).await; } else { peer.queued.push(init); }
                        }
                    }
                    "status" => {
                        let id = m["id"].as_str().unwrap_or("");
                        if let Some(p) = view.lock().unwrap().people.iter_mut().find(|p| p.id == id) {
                            p.muted = m["muted"].as_bool().unwrap_or(false);
                        }
                    }
                    "bot" => {
                        let mut v = view.lock().unwrap();
                        match m["state"].as_str().unwrap_or("") {
                            "on" => v.bot = Some(BotView { host_name: m["name"].as_str().unwrap_or("").to_string(), speaking: false }),
                            "off" => v.bot = None,
                            "speaking" => if let Some(b) = v.bot.as_mut() { b.speaking = true },
                            "quiet" => if let Some(b) = v.bot.as_mut() { b.speaking = false },
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
            cmd = cmds.recv() => {
                match cmd {
                    Some(Cmd::Mute(mu)) => {
                        bus.muted.store(mu, Ordering::Relaxed);
                        let _ = out_tx.send(json!({ "type": "status", "muted": mu }).to_string());
                    }
                    Some(Cmd::Leave) | None => break true,
                }
            }
            _ = ping.tick() => {
                // mantiene viva la conexión a través del proxy de Render
                let _ = out_tx.send(json!({ "type": "ping" }).to_string());
            }
        }
    };

    for (_, p) in peers.drain() {
        let _ = p.pc.close().await;
    }
    drop(out_tx);
    let _ = writer.await;
    left
}

fn add_person(view: &SharedView, id: &str, name: &str) {
    let mut v = view.lock().unwrap();
    if !v.people.iter().any(|p| p.id == id) {
        v.people.push(PersonView { id: id.to_string(), name: name.to_string(), conn: Conn::Connecting, muted: false });
    }
}

fn update_status(view: &SharedView) {
    let mut v = view.lock().unwrap();
    let n = v.people.len() + 1;
    v.status = if n == 1 { "Solo tú · comparte el código".into() } else { format!("{n} en la llamada") };
}

fn set_error(view: &SharedView, e: &str) {
    view.lock().unwrap().error = Some(e.to_string());
}
