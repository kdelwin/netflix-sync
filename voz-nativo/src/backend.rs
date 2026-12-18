//! Conexión con el micrófono y los parlantes.
//! - Con la función `cpal` (Windows): dispositivos reales.
//! - Sin ella: dispositivos simulados (un tono de prueba), para probar sin tarjeta de sonido.

use std::sync::Arc;

use crate::audio::AudioBus;

/// Mantiene vivos los streams de audio; al soltarlo se apagan.
pub struct AudioDevices {
    #[cfg(feature = "cpal")]
    _streams: Vec<cpal::Stream>,
    #[cfg(not(feature = "cpal"))]
    _stop: Arc<std::sync::atomic::AtomicBool>,
    pub input_name: String,
    pub output_name: String,
}

#[cfg(not(feature = "cpal"))]
impl Drop for AudioDevices {
    fn drop(&mut self) {
        self._stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

#[cfg(feature = "cpal")]
pub fn start(bus: Arc<AudioBus>) -> anyhow::Result<AudioDevices> {
    use crate::audio::{Resampler, SR};
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::{SampleFormat, StreamConfig};

    let host = cpal::default_host();
    let input = host.default_input_device().ok_or_else(|| anyhow::anyhow!("No se encontró micrófono"))?;
    let output = host.default_output_device().ok_or_else(|| anyhow::anyhow!("No se encontraron parlantes"))?;
    let input_name = input.description().map(|d| d.to_string()).unwrap_or_else(|_| "Micrófono".into());
    let output_name = output.description().map(|d| d.to_string()).unwrap_or_else(|_| "Parlantes".into());

    // ---------- Micrófono ----------
    let in_cfg = input.default_input_config()?;
    let in_fmt = in_cfg.sample_format();
    let in_conf: StreamConfig = in_cfg.config();
    let in_ch = in_conf.channels as usize;
    let mut rs_in = Resampler::new(in_conf.sample_rate, SR);
    let bus_in = bus.clone();
    let mut mono: Vec<f32> = Vec::with_capacity(4096);
    let mut res: Vec<f32> = Vec::with_capacity(4096);
    let mut on_input = move |frames: &mut dyn Iterator<Item = f32>| {
        mono.clear();
        let mut acc = 0.0f32;
        for (i, s) in frames.enumerate() {
            acc += s;
            if (i + 1) % in_ch == 0 {
                mono.push(acc / in_ch as f32);
                acc = 0.0;
            }
        }
        res.clear();
        rs_in.process(&mono, &mut res);
        bus_in.push_capture(&res);
    };
    let err = |e| eprintln!("error de audio: {e}");
    let in_stream = match in_fmt {
        SampleFormat::F32 => input.build_input_stream::<f32, _, _>(in_conf.clone(), move |d, _| on_input(&mut d.iter().copied()), err, None)?,
        SampleFormat::I16 => input.build_input_stream::<i16, _, _>(in_conf.clone(), move |d, _| on_input(&mut d.iter().map(|v| *v as f32 / 32768.0)), err, None)?,
        SampleFormat::I32 => input.build_input_stream::<i32, _, _>(in_conf.clone(), move |d, _| on_input(&mut d.iter().map(|v| *v as f32 / 2147483648.0)), err, None)?,
        SampleFormat::U16 => input.build_input_stream::<u16, _, _>(in_conf.clone(), move |d, _| on_input(&mut d.iter().map(|v| (*v as f32 - 32768.0) / 32768.0)), err, None)?,
        f => anyhow::bail!("Formato de micrófono no soportado: {f:?}"),
    };

    // ---------- Parlantes ----------
    let out_cfg = output.default_output_config()?;
    let out_fmt = out_cfg.sample_format();
    let out_conf: StreamConfig = out_cfg.config();
    let out_ch = out_conf.channels as usize;
    let mut rs_out = Resampler::new(SR, out_conf.sample_rate);
    let bus_out = bus.clone();
    let mut mix48: Vec<f32> = Vec::with_capacity(4096);
    let mut mixdev: Vec<f32> = Vec::with_capacity(4096);
    let out_rate = out_conf.sample_rate;
    // Genera `n` cuadros (por canal) a la frecuencia del dispositivo
    let mut render = move |n: usize| -> Vec<f32> {
        // cuántas muestras a 48 kHz se necesitan para n del dispositivo (+ margen que queda guardado)
        while mixdev.len() < n {
            let need48 = ((n - mixdev.len()) as f64 * SR as f64 / out_rate as f64).ceil() as usize + 1;
            mix48.resize(need48.max(1), 0.0);
            bus_out.mix_output(&mut mix48);
            rs_out.process(&mix48, &mut mixdev);
        }
        mixdev.drain(..n).collect()
    };
    let out_stream = match out_fmt {
        SampleFormat::F32 => output.build_output_stream::<f32, _, _>(out_conf.clone(), move |d: &mut [f32], _| {
            let m = render(d.len() / out_ch);
            for (f, v) in d.chunks_mut(out_ch).zip(m) { f.iter_mut().for_each(|s| *s = v); }
        }, err, None)?,
        SampleFormat::I16 => output.build_output_stream::<i16, _, _>(out_conf.clone(), move |d: &mut [i16], _| {
            let m = render(d.len() / out_ch);
            for (f, v) in d.chunks_mut(out_ch).zip(m) { f.iter_mut().for_each(|s| *s = (v * 32767.0) as i16); }
        }, err, None)?,
        SampleFormat::I32 => output.build_output_stream::<i32, _, _>(out_conf.clone(), move |d: &mut [i32], _| {
            let m = render(d.len() / out_ch);
            for (f, v) in d.chunks_mut(out_ch).zip(m) { f.iter_mut().for_each(|s| *s = (v as f64 * 2147483647.0) as i32); }
        }, err, None)?,
        f => anyhow::bail!("Formato de parlantes no soportado: {f:?}"),
    };

    in_stream.play()?;
    out_stream.play()?;
    Ok(AudioDevices { _streams: vec![in_stream, out_stream], input_name, output_name })
}

/// Dispositivos simulados: el "micrófono" emite un tono de 440 Hz a medio volumen por ráfagas
/// (1 s sí, 1 s no) y los "parlantes" consumen la mezcla en tiempo real.
#[cfg(not(feature = "cpal"))]
pub fn start(bus: Arc<AudioBus>) -> anyhow::Result<AudioDevices> {
    use crate::audio::{FRAME, SR};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    let stop = Arc::new(AtomicBool::new(false));
    let (b1, s1) = (bus.clone(), stop.clone());
    std::thread::spawn(move || {
        let t0 = Instant::now();
        let mut n: u64 = 0;
        let mut buf = vec![0f32; FRAME];
        let tone = std::env::var("VOZ_TONO").ok().and_then(|v| v.parse::<f32>().ok()).unwrap_or(440.0);
        while !s1.load(Ordering::Relaxed) {
            for v in buf.iter_mut() {
                let t = n as f32 / SR as f32;
                let on = (t as u64) % 2 == 0;
                *v = if on { (2.0 * std::f32::consts::PI * tone * t).sin() * 0.3 } else { 0.0 };
                n += 1;
            }
            b1.push_capture(&buf);
            let due = t0 + Duration::from_secs_f64(n as f64 / SR as f64);
            if let Some(d) = due.checked_duration_since(Instant::now()) {
                std::thread::sleep(d);
            }
        }
    });
    let (b2, s2) = (bus.clone(), stop.clone());
    std::thread::spawn(move || {
        let t0 = Instant::now();
        let mut n: u64 = 0;
        let mut buf = vec![0f32; FRAME];
        while !s2.load(Ordering::Relaxed) {
            b2.mix_output(&mut buf);
            n += FRAME as u64;
            let due = t0 + Duration::from_secs_f64(n as f64 / SR as f64);
            if let Some(d) = due.checked_duration_since(Instant::now()) {
                std::thread::sleep(d);
            }
        }
    });
    Ok(AudioDevices { _stop: stop, input_name: "Micrófono simulado".into(), output_name: "Parlantes simulados".into() })
}
