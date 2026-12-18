//! El parlante "suena" una voz sintética y el micrófono la recoge con retraso y atenuada (eco).
//! Se mide cuánto eco queda después del cancelador.
use sonora::config::{EchoCanceller, NoiseSuppression};
use sonora::{AudioProcessing, Config, StreamConfig};

fn voz_sintetica(n: usize) -> Vec<f32> {
    // pulsos glotales filtrados + ruido, con envolvente de sílabas: parecido a habla
    let mut seed: u32 = 12345;
    let mut out = vec![0f32; n];
    let (mut y1, mut y2) = (0f32, 0f32);
    for i in 0..n {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let noise = (seed >> 9) as f32 / (1u32 << 23) as f32 - 0.5;
        let t = i as f32 / 48000.0;
        let f0 = 120.0 + 30.0 * (t * 1.7).sin();
        let pulse = if (t * f0).fract() < 0.05 { 1.0 } else { 0.0 };
        let x = pulse * 0.8 + noise * 0.2;
        let y = x + 1.6 * y1 - 0.8 * y2; // resonancia (formante)
        y2 = y1; y1 = y;
        let env = ((t * 4.0 * std::f32::consts::PI).sin()).max(0.0);
        out[i] = y * 0.05 * env;
    }
    out
}

#[test]
fn cancela_el_eco() {
    let sr = 48000usize;
    let secs = 12;
    let far = voz_sintetica(sr * secs);
    let delay = 2400; // 50 ms parlante -> micrófono
    let mut apm = AudioProcessing::builder()
        .config(Config { echo_canceller: Some(EchoCanceller::default()), noise_suppression: Some(NoiseSuppression::default()), ..Default::default() })
        .capture_config(StreamConfig::new(48000, 1))
        .render_config(StreamConfig::new(48000, 1))
        .build();
    let _ = apm.set_stream_delay_ms(60);
    let (mut e_in, mut e_out) = (0f64, 0f64);
    let mut rout = vec![0f32; 480];
    let mut cout = vec![0f32; 480];
    for f in 0..(far.len() / 480) {
        let r = &far[f * 480..(f + 1) * 480];
        apm.process_render_f32(&[r], &mut [&mut rout]).unwrap();
        let cap: Vec<f32> = (0..480).map(|i| { let k = f * 480 + i; if k >= delay { far[k - delay] * 0.6 } else { 0.0 } }).collect();
        apm.process_capture_f32(&[&cap], &mut [&mut cout]).unwrap();
        if f * 480 > sr * 4 { // ignorar los primeros 4 s (el cancelador se ajusta)
            e_in += cap.iter().map(|v| (*v as f64).powi(2)).sum::<f64>();
            e_out += cout.iter().map(|v| (*v as f64).powi(2)).sum::<f64>();
        }
    }
    let erle = 10.0 * (e_in / e_out.max(1e-12)).log10();
    println!("Eco reducido en {erle:.1} dB");
    assert!(erle > 15.0, "el cancelador de eco no redujo lo suficiente: {erle:.1} dB");
}
