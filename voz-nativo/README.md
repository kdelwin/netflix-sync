# Voz nativa (Rust)

App de escritorio para Windows de **Voz**, hecha en Rust. Entra a las mismas salas que la versión web (https://netflix-sync-kdelwin.onrender.com), así que se puede hablar entre la app nativa y el navegador o el celular.

- **Cancelación de eco, supresión de ruido y control de volumen:** [sonora](https://crates.io/crates/sonora), el procesador de audio de WebRTC (AEC3) portado a Rust.
- **Opus:** [kodecs-opus](https://crates.io/crates/kodecs-opus), libopus 1.6.1 portado a Rust.
- **WebRTC:** [webrtc-rs](https://crates.io/crates/webrtc) 0.21.
- **Interfaz:** egui con íconos Phosphor.
- **Audio:** cpal (WASAPI en Windows).

Ninguna de estas piezas necesita compilar C ni C++.

## Descargar el .exe

En GitHub: pestaña **Actions** → **Compilar Voz para Windows** → la última ejecución → artefacto **Voz-Windows**.
Es un solo archivo, `voz.exe`, que no necesita instalación.

## Compilar en la PC (opcional)

```
cd voz-nativo
cargo build --release
```

## Pruebas

- `cargo test --release --no-default-features --test eco`: mide cuánto eco quita el cancelador.
- `cargo run --no-default-features -- --name Prueba --room ABC123 --secs 20`: modo sin ventana, con micrófono simulado (un tono). Muestra cada segundo quién está en la sala y el nivel de audio.
- `VOZ_SERVER=ws://localhost:8080`: usa un servidor local en vez del de Render.

## Qué trae

Entrar a una sala con nombre y código, hablar, silenciarse, ver quién habla (aro verde) y quién está silenciado, invitar copiando el enlace y ver a Jarvis cuando alguien lo invita desde la web. Jarvis todavía no se puede invitar desde la app nativa, y tampoco hay chat.
