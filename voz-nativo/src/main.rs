#![cfg_attr(all(windows, feature = "gui", not(debug_assertions)), windows_subsystem = "windows")]
//! Voz nativa: llamadas de voz con cancelación de eco, compatible con la versión web.

mod audio;
mod backend;
mod call;
#[cfg(feature = "gui")]
mod gui;

use std::sync::{Arc, Mutex};

use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

use crate::audio::AudioBus;
use crate::call::{CallParams, CallView, Cmd, SharedView};

/// Una llamada en curso: audio + red.
pub struct Session {
    pub view: SharedView,
    pub bus: Arc<AudioBus>,
    pub cmds: UnboundedSender<Cmd>,
    pub devices: backend::AudioDevices,
}

pub fn start_session(rt: &tokio::runtime::Runtime, name: String, room: String) -> anyhow::Result<Session> {
    let bus = AudioBus::new();
    let devices = backend::start(bus.clone())?;
    let (opus_tx, opus_rx) = unbounded_channel();
    audio::spawn_processor(bus.clone(), opus_tx);
    let view: SharedView = Arc::new(Mutex::new(CallView { status: "Conectando…".into(), ..Default::default() }));
    let (cmd_tx, cmd_rx) = unbounded_channel();
    rt.spawn(call::run(CallParams { name, room }, view.clone(), bus.clone(), cmd_rx, opus_rx));
    Ok(Session { view, bus, cmds: cmd_tx, devices })
}

#[cfg(feature = "gui")]
fn main() -> eframe::Result<()> {
    gui::run()
}

/// Modo de prueba sin ventana: `voz --name Kevin --room ABC123 --secs 20`
/// Imprime una vez por segundo el estado de la llamada y el nivel de audio de cada persona.
#[cfg(not(feature = "gui"))]
fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let arg = |k: &str, d: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1).cloned()).unwrap_or_else(|| d.to_string());
    let name = arg("--name", "Nativo");
    let room = arg("--room", "PRUEBA").to_uppercase();
    let secs: u64 = arg("--secs", "20").parse().unwrap_or(20);
    let mute_at: u64 = arg("--mute-at", "0").parse().unwrap_or(0);

    let rt = tokio::runtime::Runtime::new()?;
    let s = start_session(&rt, name, room)?;
    println!("audio: {} / {}", s.devices.input_name, s.devices.output_name);
    for t in 1..=secs {
        std::thread::sleep(std::time::Duration::from_secs(1));
        if mute_at > 0 && t == mute_at {
            let _ = s.cmds.send(Cmd::Mute(true));
        }
        let v = s.view.lock().unwrap().clone();
        let people: Vec<String> = v
            .people
            .iter()
            .map(|p| format!("{}[{:?}{} nivel={:.3}]", p.name, p.conn, if p.muted { " silenciado" } else { "" }, s.bus.level(&p.id)))
            .collect();
        println!(
            "t={t:>2}s {} | yo nivel={:.3} | {} {}{}",
            v.status,
            s.bus.level("me"),
            people.join(" "),
            v.bot.as_ref().map(|b| format!("| Jarvis (de {}){}", b.host_name, if b.speaking { " hablando" } else { "" })).unwrap_or_default(),
            v.error.as_ref().map(|e| format!(" | ERROR {e}")).unwrap_or_default(),
        );
    }
    let _ = s.cmds.send(Cmd::Leave);
    std::thread::sleep(std::time::Duration::from_millis(500));
    Ok(())
}
