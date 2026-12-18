//! Audio de la llamada: micrófono -> cancelación de eco / ruido (sonora, WebRTC APM en Rust)
//! -> Opus (kodecs-opus) -> WebRTC; y lo que llega de cada persona -> mezcla -> parlantes.
//! Todo trabaja a 48 kHz mono en bloques de 10 ms.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kodecs_opus::{Application, Decoder, Encoder, Mapping};
use sonora::config::{EchoCanceller, GainController2, NoiseSuppression};
use sonora::{AudioProcessing, Config, StreamConfig};
use tokio::sync::mpsc::UnboundedSender;

pub const SR: u32 = 48_000;
pub const FRAME: usize = 480; // 10 ms
const OPUS_FRAME: usize = 960; // 20 ms
const PEER_PREBUFFER: usize = 2_880; // 60 ms antes de empezar a reproducir a alguien
const PEER_MAX: usize = 9_600; // más de 200 ms acumulados = se descarta lo viejo
const SPEAKING_RMS: f32 = 0.02;

#[derive(Default)]
struct PeerQueue {
    q: VecDeque<f32>,
    primed: bool,
}

/// Punto de encuentro entre los hilos de audio (micrófono, parlantes, procesamiento) y la red.
pub struct AudioBus {
    capture: Mutex<VecDeque<f32>>,
    render_ref: Mutex<VecDeque<f32>>,
    peers: Mutex<HashMap<String, PeerQueue>>,
    levels: Mutex<HashMap<String, f32>>,
    pub muted: AtomicBool,
    pub running: AtomicBool,
}

impl AudioBus {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            capture: Mutex::new(VecDeque::with_capacity(SR as usize)),
            render_ref: Mutex::new(VecDeque::with_capacity(SR as usize)),
            peers: Mutex::new(HashMap::new()),
            levels: Mutex::new(HashMap::new()),
            muted: AtomicBool::new(false),
            running: AtomicBool::new(true),
        })
    }

    /// Muestras del micrófono (48 kHz mono).
    pub fn push_capture(&self, samples: &[f32]) {
        let mut q = self.capture.lock().unwrap();
        q.extend(samples.iter().copied());
        let max = SR as usize / 2;
        if q.len() > max {
            let extra = q.len() - max;
            q.drain(..extra);
        }
    }

    /// Llena `out` (48 kHz mono) con la mezcla de todos y guarda la referencia para el cancelador de eco.
    pub fn mix_output(&self, out: &mut [f32]) {
        out.iter_mut().for_each(|s| *s = 0.0);
        {
            let mut peers = self.peers.lock().unwrap();
            for p in peers.values_mut() {
                if !p.primed {
                    if p.q.len() >= PEER_PREBUFFER {
                        p.primed = true;
                    } else {
                        continue;
                    }
                }
                for s in out.iter_mut() {
                    match p.q.pop_front() {
                        Some(v) => *s += v,
                        None => {
                            p.primed = false;
                            break;
                        }
                    }
                }
            }
        }
        for s in out.iter_mut() {
            *s = s.clamp(-1.0, 1.0);
        }
        let mut r = self.render_ref.lock().unwrap();
        r.extend(out.iter().copied());
        let max = SR as usize / 2;
        if r.len() > max {
            let extra = r.len() - max;
            r.drain(..extra);
        }
    }

    /// Audio ya decodificado de una persona.
    pub fn push_peer(&self, id: &str, pcm: &[f32]) {
        let mut peers = self.peers.lock().unwrap();
        let p = peers.entry(id.to_string()).or_default();
        p.q.extend(pcm.iter().copied());
        if p.q.len() > PEER_MAX {
            let extra = p.q.len() - PEER_PREBUFFER;
            p.q.drain(..extra);
        }
        drop(peers);
        self.set_level(id, rms(pcm));
    }

    pub fn remove_peer(&self, id: &str) {
        self.peers.lock().unwrap().remove(id);
        self.levels.lock().unwrap().remove(id);
    }

    pub fn clear_peers(&self) {
        self.peers.lock().unwrap().clear();
        self.levels.lock().unwrap().retain(|k, _| k == "me");
    }

    fn set_level(&self, id: &str, lvl: f32) {
        let mut l = self.levels.lock().unwrap();
        let e = l.entry(id.to_string()).or_insert(0.0);
        // sube rápido, baja despacio, para que el aro verde no parpadee
        *e = if lvl > *e { lvl } else { *e * 0.85 + lvl * 0.15 };
    }

    pub fn is_speaking(&self, id: &str) -> bool {
        self.levels.lock().unwrap().get(id).is_some_and(|l| *l > SPEAKING_RMS)
    }

    pub fn level(&self, id: &str) -> f32 {
        self.levels.lock().unwrap().get(id).copied().unwrap_or(0.0)
    }
}

fn rms(s: &[f32]) -> f32 {
    if s.is_empty() {
        return 0.0;
    }
    (s.iter().map(|v| v * v).sum::<f32>() / s.len() as f32).sqrt()
}

/// Hilo que procesa el micrófono cada 10 ms y entrega paquetes Opus de 20 ms.
pub fn spawn_processor(bus: Arc<AudioBus>, opus_tx: UnboundedSender<Vec<u8>>) {
    std::thread::Builder::new()
        .name("voz-dsp".into())
        .spawn(move || {
            let config = Config {
                echo_canceller: Some(EchoCanceller::default()),
                noise_suppression: Some(NoiseSuppression::default()),
                gain_controller2: Some(GainController2::default()),
                ..Default::default()
            };
            let mut apm = AudioProcessing::builder()
                .config(config)
                .capture_config(StreamConfig::new(SR, 1))
                .render_config(StreamConfig::new(SR, 1))
                .build();
            // Retraso típico parlante -> micrófono en Windows; el AEC3 lo ajusta solo a partir de aquí.
            let _ = apm.set_stream_delay_ms(60);

            let mut enc = Encoder::new(SR, 1, Application::Voip).expect("opus encoder");
            let _ = enc.set_bitrate(32_000);

            let mut cap = vec![0f32; FRAME];
            let mut out = vec![0f32; FRAME];
            let mut rend = vec![0f32; FRAME];
            let mut rend_out = vec![0f32; FRAME];
            let mut pending: Vec<f32> = Vec::with_capacity(OPUS_FRAME * 2);
            let mut packet = vec![0u8; 1500];

            while bus.running.load(Ordering::Relaxed) {
                // 1) Esperar 10 ms de micrófono
                {
                    let mut q = bus.capture.lock().unwrap();
                    if q.len() < FRAME {
                        drop(q);
                        std::thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                    for v in cap.iter_mut() {
                        *v = q.pop_front().unwrap_or(0.0);
                    }
                }
                // 2) Darle al cancelador de eco lo que sonó por los parlantes
                {
                    let mut r = bus.render_ref.lock().unwrap();
                    while r.len() >= FRAME {
                        for v in rend.iter_mut() {
                            *v = r.pop_front().unwrap_or(0.0);
                        }
                        let _ = apm.process_render_f32(&[&rend], &mut [&mut rend_out]);
                    }
                }
                // 3) Limpiar el micrófono (eco + ruido + volumen)
                if apm.process_capture_f32(&[&cap], &mut [&mut out]).is_err() {
                    out.copy_from_slice(&cap);
                }
                if bus.muted.load(Ordering::Relaxed) {
                    out.iter_mut().for_each(|v| *v = 0.0);
                }
                bus.set_level("me", rms(&out));

                // 4) Opus cada 20 ms
                pending.extend_from_slice(&out);
                while pending.len() >= OPUS_FRAME {
                    if let Ok(n) = enc.encode_float(&pending[..OPUS_FRAME], &mut packet) {
                        let _ = opus_tx.send(packet[..n].to_vec());
                    }
                    pending.drain(..OPUS_FRAME);
                }
            }
        })
        .expect("hilo de audio");
}

/// Decodificador Opus para el audio de una persona.
pub struct PeerDecoder {
    dec: Decoder,
    pcm: Vec<f32>,
}

impl PeerDecoder {
    pub fn new() -> anyhow::Result<Self> {
        let mapping = Mapping::family0(1).map_err(|e| anyhow::anyhow!("{e:?}"))?;
        Ok(Self {
            dec: Decoder::new(SR, &mapping).map_err(|e| anyhow::anyhow!("{e:?}"))?,
            pcm: vec![0f32; 5_760],
        })
    }

    pub fn decode<'a>(&'a mut self, packet: &[u8]) -> Option<&'a [f32]> {
        let n = self.dec.decode_float(packet, &mut self.pcm).ok()?;
        Some(&self.pcm[..n])
    }
}

/// Convierte de la frecuencia del dispositivo a 48 kHz (o al revés) con interpolación lineal.
pub struct Resampler {
    ratio: f64, // salida / entrada
    pos: f64,
    last: f32,
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> Self {
        Self { ratio: to as f64 / from as f64, pos: 0.0, last: 0.0 }
    }

    pub fn is_passthrough(&self) -> bool {
        (self.ratio - 1.0).abs() < 1e-9
    }

    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if self.is_passthrough() {
            out.extend_from_slice(input);
            return;
        }
        let step = 1.0 / self.ratio;
        // pos va de -1 (muestra anterior guardada) a input.len()
        while self.pos < input.len() as f64 - 1.0 + 1.0 {
            let i = self.pos.floor();
            let t = (self.pos - i) as f32;
            let a = if i < 0.0 { self.last } else { input[i as usize] };
            let bi = i + 1.0;
            let b = if (bi as usize) < input.len() { input[bi as usize] } else { break };
            out.push(a + (b - a) * t);
            self.pos += step;
        }
        self.pos -= input.len() as f64;
        if let Some(l) = input.last() {
            self.last = *l;
        }
    }
}
