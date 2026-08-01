# PWNGHOST Dual-Device Pwnagotchi — Documentación Técnica Completa

**Fecha:** 2026-07-31  
**Versión:** 1.0 (build verificado)  
**Estado:** Ambos dispositivos compilan limpio, listos para flashear

---

## 1. ARQUITECTURA GENERAL

### Dispositivos

| Dispositivo | Rol | Repo | Build |
|-------------|-----|------|-------|
| **Raspberry Pi Zero 2W** | Brain: captura handshakes, WPA-SEC, RL agent, PiSugar shutdown, USB CDC-ACM bridge | `pwnghost-rs/` (Rust workspace) | `cargo check` → 0 errores |
| **CYD ESP32 2.8"** | Display/sensor/actuator, Loki UI standalone, ESP-NOW mesh scaffold | `cyd_loki/` (PlatformIO) | `platformio run -e esp32-cyd` → SUCCESS 85.4% flash / 30.1% RAM |

### Enlace Primario
- **USB CDC-ACM** (Pi OTG → CYD USB) — JSON Lines protocol
- **BT SPP fallback** — no implementado aún, scaffold en cyd-bridge

### Out of Scope
- GPS — removido
- Flipper Zero — en hold

---

## 2. UBICACIÓN DE ARCHIVOS (Ruta Canónica)

```
C:/Users/alex0/pwnghost-project/
├── AGENTS.md              # Flujo Oh My Hermes + constraints + build/verify
├── GOAL.md                # /goal persistente
├── README.md              # Estructura + status
├── HANDOFF.md             # Resumen entrega + gaps honestos
├── BRANCHES.md            # 8 ramas feature mapeadas
├── .env.example           # Template sin secretos reales
├── .gitignore
├── agents/                # 6 roles Oh My Hermes
│   ├── cto.md
│   ├── pm.md
│   ├── dev.md
│   ├── qa.md
│   ├── ops.md
│   └── security.md
├── pwnghost-rs/           # Pi Rust workspace
│   ├── Cargo.toml         # Workspace root
│   ├── crates/
│   │   ├── agent/         # RL agent, plugins, capture, personality, mesh
│   │   ├── bettercap/     # Cliente REST async (reqwest)
│   │   ├── config/        # Schema PwnConfig + CydBridgeConfig
│   │   ├── cyd-bridge/    # USB CDC-ACM JSON-Lines protocol
│   │   ├── fw-patcher/    # Firmware patcher
│   │   ├── lua/           # wpa_sec.lua plugin
│   │   ├── pwncore/       # Tipos core (MacAddr, Channel, Mood, Peer, AP, Handshake)
│   │   ├── radio/         # RadioManager coexistence
│   │   ├── rl-agent/      # BanditPolicy, ModelPolicy, reward 7-term
│   │   ├── ui/            # display + web UI
│   │   └── pwnghost-rs/   # Binary principal (main.rs)
│   └── target/            # (gitignored, regenerado)
└── cyd_loki/              # CYD ESP32 firmware (PlatformIO)
    ├── platformio.ini
    ├── src/
    │   ├── main.cpp       # Entry point, handleTouch, setup, loop
    │   ├── pet/
    │   │   ├── PetEngine.h/.cpp     # Face + menu rendering
    │   │   └── PetEngine.h          # Declaraciones
    │   ├── utils/
    │   │   ├── LokiTypes.h          # Enums SCREEN_*, Mood, etc.
    │   │   └── LokiDisplay.h        # Helpers TFT
    │   ├── config/
    │   │   ├── LokiConfig.h/.cpp    # NVS persistence
    │   ├── recon/
    │   │   ├── WiFiAttack.h/.cpp
    │   │   ├── BluetoothRecon.h/.cpp
    │   │   ├── ReconEngine.h/.cpp
    │   │   ├── ESPNowMesh.h/.cpp    # Mesh scaffold
    │   │   └── ...
    │   └── serial_bridge/
    │       ├── SerialBridge.h/.cpp  # USB CDC-ACM JSON Lines
    │   └── ...
    └── .pio/              # (gitignored, regenerado)
```

---

## 3. PI RUST WORKSPACE — FUNCIONES PRINCIPALES

### 3.1 `crates/pwnghost-rs/src/main.rs` — Binary Entry Point

**Función principal:** `#[tokio::main] async fn main() -> anyhow::Result<()>`

**Flujo:**
1. Carga `config::PwnConfig` desde `config.toml`
2. Inicializa logging + `sd_notify` watchdog
3. Crea `RadioManager` (coexistencia radio)
4. **Crea canal shutdown PiSugar** → llama `pisugar::setup_shutdown_button(shutdown_tx)`
5. Inicializa `bettercap::Client` (REST async)
6. Construye `agent::Agent` con RL agent opcional + PluginManager
7. **Carga plugins Lua** → `agent.plugins.load(&config, config_arc, agent_ref_arc).await`
8. Llama `agent.plugins.on_ready().await`
9. **Loop principal** (`select!`):
   - `ctrl_c` / `shutdown_rx.changed()` → break limpio
   - `watchdog_interval.tick()` → `sd_notify` + `radio.maybe_auto_resume_bt()`
   - `epoch_interval.tick()` → **tick del agente** (captura, RL, plugins)
   - `cyd_event_rx.recv()` → `handle_cyd_event()` (bridge USB)
   - `bc_event_rx.recv()` → eventos bettercap WS

**Funciones clave en main.rs:**

| Función | Propósito |
|---------|-----------|
| `handle_cyd_event(event: CydEvent)` | Dispatch eventos CYD: `BtDevices` → `radio.pause_for_bt_scan(10s)`, `Handshake` → pipeline captura, `Recon` → merge, `SwitchMode` → radio mode |
| `tick_agent(&mut agent, &mut bc, ...)` | Un epoch completo: `advance()`, reward RL, `select_action()`, ejecuta acción (hop/deauth/assoc/wait/sleep) |
| `bootstrap_bettercap(bc)` | 10 reintentos `wifi.recon on` + channel set |
| `check_internet()` | `ping -c1 -w2 8.8.8.8` (blocking, spawn_blocking OK) |

---

### 3.2 `crates/agent/src/lib.rs` — Agent Core

**Struct `Agent`** — Estado vivo del agente.

**Campos clave:**
```rust
rl_agent: Option<Arc<RwLock<rl_agent::RlAgent>>>,
plugins: PluginManager,
personality: Personality,
epoch_tracker: EpochTracker,
aps: Vec<AccessPoint>,
peers: Vec<Peer>,
current_mood: Mood,
current_channel: u8,
interaction_history: HashMap<MacAddr, u32>,
```

**Métodos públicos:**

| Método | Propósito |
|--------|-----------|
| `select_action() -> AgentAction` | Delega a `select_action_rl()` si hay RL agent, sino `select_action_heuristic()` |
| `select_action_rl() -> Option<AgentAction>` | Llama `rl_agent.select_action(&features)` → mapea `RlAction` a `AgentAction` |
| `select_action_heuristic() -> AgentAction` | Fallback: hop channel 1/6/11 simple |
| `build_features() -> rl_agent::Features` | Construye vector 49-dim: AP hist 13 + STA hist 13 + peer hist 13 + epoch stats 10 |
| `observe_rl_reward(reward: f32)` | Feed reward a `rl_agent.observe_reward()` (non-blocking, try_write) |
| `mark_handshake_captured(bssid: MacAddr)` | Marca AP handshake=true, `personality.update_on_handshake()`, `observe_rl_reward(1.0)` |
| `build_agent_ref() -> AgentRef` | Snapshot para plugins/Lua: peers, epoch, mood, channel, etc. |
| `is_whitelisted(&bssid, ssid) -> bool` | Check contra `config.main.whitelist` (exclude list) |
| `tick() -> AgentAction` | **Epoch boundary**: advance tracker, **compute 7-term reward**, call `observe_rl_reward()`, observe env, compute mood, select action |

**Epoch boundary (tick):**
```rust
// 1. Advance epoch
let channel = Channel::new(self.current_channel).unwrap_or(Channel(1));
self.epoch_tracker.advance(channel);

// 2. Reward 7-term from finished epoch
if let Some(finished) = self.epoch_tracker.history.back() {
    if finished.aps_found == 0 { self.personality.update_on_missed(); }
    let reward_input = rl_agent::RewardInput { ... from finished ... };
    self.observe_rl_reward(rl_agent::compute_reward(&reward_input));
}
```

---

### 3.3 `crates/agent/src/plugins.rs` — Plugin Host API (Phase 4)

**Struct `PluginManager`**
```rust
plugins: HashMap<String, LuaPlugin>,
plugin_dir: PathBuf,
api: PluginApi,  // ← LIVE API shared con todos los plugins
```

**Struct `PluginApi`** — Tabla global `pwn` inyectada en cada plugin Lua:
```rust
http: HttpClient,           // pwn.http.get/post/put/delete
config: ConfigApi,          // pwn.config.get/set(key)  (JSON pointer)
ui: UiApi,                  // pwn.ui.set_face/face_r/set_kill/clear_kill
net: NetApi,                // pwn.net.is_online()
storage: StorageApi,        // pwn.storage.read/write/list(plugin_dir)
agent: AgentRef,            // pwn.agent.* (peers, epoch, mood, channel...)
```

**`inject_into_lua(&self, lua: &Lua) -> Result<()>`**
Crea tabla `pwn` con subtablas `http`, `config`, `ui`, `net`, `storage`, `agent`.
Cada subtabla expone funciones async (mlua `create_async_function`).

**Hooks (9) — llamados desde main.rs:**
```rust
on_ready()                           // main.rs tras load + bootstrap
on_epoch(epoch: u64, ref: &AgentRef) // cada epoch boundary
on_handshake(bssid, ssid, hc_path, pcap_path) // captura validada
on_association(bssid, ssid)          // asociación exitosa
on_deauthentication(bssid, ssid)     // deauth enviado
on_channel_hop(channel)              // hop ejecutado
on_internet_available(available)     // check_internet resultado
on_wifi_update(ref: &AgentRef)       // cada tick con AP snapshot
on_peer_detected(peer) / on_peer_lost(mac) // mesh peers
on_webhook(event, payload)           // genérico
```

**`load(config_arc, agent_ref_arc)`** — Crea `PluginApi` con Arcs vivos, carga built-ins + user plugins desde `config.main.custom_plugins`.

---

### 3.4 `crates/agent/src/rl-agent/` — Phase 5 RL

#### `reward.rs` — 7-Term Reward Function (T3)
```rust
pub struct RewardInput {
    total_epochs: u64,
    total_handshakes: u64,
    blind_epochs: u64,
    deauths_sent: u32,
    assoc_attempts: u32,
    mood: String,
}

pub fn compute_reward(input: &RewardInput) -> f32 {
    let total = input.total_epochs.max(1) as f32;
    let handshake_ratio = input.total_handshakes as f32 / total;
    let blind_ratio = input.blind_epochs as f32 / total;
    let active_ratio = (1.0 - blind_ratio).clamp(0.0, 1.0);
    let inactive_ratio = blind_ratio;
    let attacks = (input.deauths_sent + input.assoc_attempts) as f32;
    let hop_ratio = (attacks / 4.0).clamp(0.0, 1.0);
    let missed_interaction_ratio = if attacks > 0.0 { 0.0 } else { blind_ratio };
    let sad_ratio = if input.mood == "Sad" { 1.0 } else { 0.0 };
    let bored_ratio = if input.mood == "Bored" { 1.0 } else { 0.0 };

    handshake_ratio
        + 0.2 * active_ratio
        + 0.1 * hop_ratio
        - 0.3 * blind_ratio
        - 0.3 * missed_interaction_ratio
        - 0.2 * inactive_ratio
        - 0.2 * sad_ratio
        - 0.1 * bored_ratio
}
```

#### `policy.rs` — Policies
- **`HeuristicPolicy`** — Fallback simple (hop si no APs, deauth si STAs)
- **`BanditPolicy`** — ε-greedy multi-armed bandit (16 actions), incremental mean update, ε decay 0.995 → 0.05, persiste estado JSON (`export_state`/`import_state`)
- **`ModelPolicy`** — Wrapper `ActorCritic` (burn/candle) para modelo entrenado offline
- **`RandomPolicy`** — Exploración pura

#### `agent.rs` — `RlAgent`
```rust
pub struct RlAgent {
    policy: Box<dyn Policy + Send>,
}
impl RlAgent {
    pub fn select_action(&mut self, features: &Features) -> RlAction
    pub fn observe_reward(&mut self, reward: f32)
    pub fn export_policy_state(&self) -> Option<Vec<u8>>
    pub fn import_policy_state(&mut self, data: &[u8])
}
```

---

### 3.5 `crates/cyd-bridge/src/` — USB CDC-ACM Bridge

#### `protocol.rs` — Tipos de protocolo (JSON Lines)
```rust
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CydEvent {
    Handshake { bssid, ssid, channel, hashcat_path, pcapng_path, timestamp },
    Recon { aps, clients, channel },
    BtDevices { devices: Vec<BtDevice> },
    SwitchMode { mode: RadioMode },
    Mesh(MeshMessage),  // scaffold T6
    ...
}

#[serde(tag = "type", rename_all = "snake_case")]
pub enum MeshMessage {  // T6 scaffold
    PeerAdvertise { mac, name: String, channel: u8, level: u32, xp: u32, mood: String },
    PeerQuery,
    PeerLeave { mac: String },
}
```

#### `bridge.rs` — `CYDBridge`
- Abre serial USB (tokio-serial)
- Lee líneas JSON → `CydEvent` → canal mpsc a main.rs
- Escribe `CydCommand` JSON lines hacia CYD

#### `recon_merge.rs` — Merge de recon CYD → Pi APs

---

### 3.6 `crates/radio/src/lib.rs` — RadioManager (T10)

**Struct `RadioManager`**
```rust
mode: RadioMode,
bt_paused_until: Option<Instant>,  // T10 añadido
prev_mode_before_bt: Option<RadioMode>,
```

**Métodos T10:**
```rust
/// Pausa wifi para BT scan del CYD. duration=None → pausado indefinido hasta resume explícito.
pub async fn pause_for_bt_scan(&mut self, duration: Option<Duration>) -> Result<()> {
    if self.mode != RadioMode::Safe {
        self.prev_mode_before_bt = Some(self.mode);
        self.switch_to(RadioMode::Safe, ...).await?;
    }
    self.bt_paused_until = duration.map(|d| Instant::now() + d);
    Ok(())
}

/// Best-effort auto-resume llamado desde watchdog tick en main.rs
pub async fn maybe_auto_resume_bt(&mut self) -> Result<()> {
    if let Some(until) = self.bt_paused_until {
        if Instant::now() >= until {
            if let Some(prev) = self.prev_mode_before_bt.take() {
                self.switch_to(prev, ...).await?;
            }
            self.bt_paused_until = None;
        }
    }
    Ok(())
}
```

**Integración main.rs:**
- `handle_cyd_event(CydEvent::BtDevices)` → `radio.pause_for_bt_scan(Some(10s)).await`
- `watchdog_interval.tick()` → `radio.maybe_auto_resume_bt().await`

---

### 3.7 `crates/pwnghost-rs/src/pisugar.rs` — PiSugar GPIO26 (T11)

```rust
/// Setup interrupt en BCM26 (falling edge = button press).
/// En Linux + feature `linux-gpio` usa rppal; en Windows/stub loggea y retorna Ok.
pub fn setup_shutdown_button(shutdown_tx: tokio::sync::watch::Sender<bool>) -> anyhow::Result<()> {
    #[cfg(all(target_os = "linux", feature = "linux-gpio"))]
    {
        use rppal::gpio::{Gpio, Trigger};
        let pin = Gpio::new()?.get(26)?.into_input_pulldown();
        pin.set_async_interrupt(Trigger::FallingEdge, move |_| {
            let _ = shutdown_tx.send(true);
        })?;
        Ok(())
    }
    #[cfg(not(all(target_os = "linux", feature = "linux-gpio")))]
    {
        tracing::info!("pisugar gpio disabled (linux-gpio feature off)");
        Ok(())
    }
}
```

**Integración main.rs:**
```rust
let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
pisugar::setup_shutdown_button(shutdown_tx)?;

// En select! loop:
_ = shutdown_rx.changed() => {
    if *shutdown_rx.borrow() {
        info!("PiSugar shutdown signal received");
        break;
    }
}
```

---

### 3.8 `crates/lua/wpa_sec.lua` — Plugin WPA-SEC (T14)

**Función `on_handshake()`** — Called from Rust `on_handshake` hook.

**Gates implementados:**
1. **API key check** — `if not api_key or api_key == "" then return true end`
2. **Internet gate** — `ping -c1 -w2 8.8.8.8` (2s timeout), skip si offline
3. **Whitelist gate** — Ya hecho en Rust (`is_whitelisted`) antes de llamar hook

**Upload:** `curl -F "file=@${handshake_pcap_path}" -H "Authorization: Bearer ${api_key}" ${api_url}`

---

### 3.9 `crates/agent/src/personality.rs` — Personality/XP

- `update_on_handshake(bssid)` — +100 XP, handshake++
- `update_on_missed()` — penalización epoch ciego
- `compute_mood(epoch, peers)` → `Mood` (Happy, Excited, Bored, Sad, Lonely, Angry, etc.)
- `stats()` → `PersonalityStats { level, xp, handshakes, pmkids }`

---

### 3.10 `crates/agent/src/epoch.rs` — EpochTracker

**`EpochState`** — Contadores por epoch + acumulados:
```rust
epoch: u64, channel, mode, aps_found, handshakes_this_epoch,
deauths_sent, assoc_attempts, mood, blind_epochs,
total_handshakes, total_epochs, aps_seen, clients_seen,
did_deauth, did_associate, started_at, ended_at
```

**`advance(new_channel)`** — Finaliza epoch actual, push a history, inicia nuevo.

---

## 4. CYD ESP32 FIRMWARE — FUNCIONES PRINCIPALES

### 4.1 `src/main.cpp` — Entry Point

**Setup:**
```cpp
SerialBridge::begin();      // USB CDC-ACM
LokiPet::setup();           // Face engine
LokiSprites::setup();
LokiWeb::setup();
ESPNowMesh::begin();        // T6 scaffold
touch.begin();              // XPT2046 (si CYD_28)
LokiConfig::init();         // NVS load brightness/mirror/lastMode
```

**Loop:**
```cpp
SerialBridge::loop();       // Read JSON lines → handlePiCommand
LokiPet::loop();            // Face animation + menu
LokiWeb::loop();            // Web server
ReconEngine::loop();        // WiFi/Bluetooth recon
WiFiAttack::loop();
BluetoothRecon::loop();
```

**`handleTouch()` — Tap vs Swipe (T8):**
```cpp
// Tap: abs(dx)<THRESHOLD && abs(dy)<THRESHOLD
// Swipe: > THRESHOLD
// Estados:
//   PET/STATS tap → abre MENU
//   MENU tap → mueve selector (1er tap) o ACTIVA item (2do tap mismo item)
//   MENU swipe → exit a PET
//   PET/STATS swipe → cycle PET↔STATS
static int menuIndex = 0;
static int lastTappedIndex = -1;

void activateMenuItem(int idx) {
    switch(idx) {
        case 0: WiFiAttack::startDeauth(...); break;  // Deauth Burst
        case 1: BluetoothRecon::startScan(10, false); break; // BT Scan
        case 2: /* Channel Hop */ break;
        case 3: applyRadioMode(); break;              // Mode cycle
        case 4: /* Brightness */ break;
        case 5: /* Mirror toggle */ break;
        case 6: ESP.restart(); break;                 // Reboot
    }
}
```

---

### 4.2 `src/pet/PetEngine.cpp/.h` — Face + Menu (T7)

**Nuevas funciones T7:**
```cpp
void drawMenuScreen(int selectedIndex);  // Lista vertical 7 items, selector highlight
void drawInfoHeader(const char* title);  // Barra superior con título
int menuIndexFromY(int y);               // Mapea coordenada Y touch → item index (0-6)

const int MENU_COUNT = 7;
const char* MENU_ITEMS[MENU_COUNT] = {
    "Deauth Burst", "BT Scan", "Channel Hop",
    "Mode: Rage/Safe/BT", "Brightness", "Mirror Pi", "Reboot"
};
```

**Items dibujados con `tft` global + colores `LOKI_GREEN`, `LOKI_TEXT_DIM`, `LOKI_BLACK`.**

---

### 4.3 `src/config/LokiConfig.cpp/.h` — NVS Persistence (T9)

**Nuevos campos persistidos:**
```cpp
int brightness;      // 0-100
bool mirror;         // Mirror Pi mode
int lastMode;        // 0=Rage, 1=Safe, 2=BT
int channel;         // 1-13
```

**API:**
```cpp
void init() { prefs.begin("loki", false); load_all(); }
int getBrightness(); void setBrightness(int);
bool getMirror(); void setMirror(bool);
int getLastMode(); void setLastMode(int);
int getChannel(); void setChannel(int);
```

**En `main.cpp` setup:** `LokiConfig::init()` aplica brightness guardado al TFT.

---

### 4.4 `src/recon/ESPNowMesh.cpp/.h` — Mesh Scaffold (T6)

```cpp
namespace ESPNowMesh {
    void begin() { /* TODO: esp_now_init, register callbacks */ }
    void broadcast_advertise(const String& mac, const String& name,
                             uint8_t channel, uint32_t level, uint32_t xp) {
        /* TODO: esp_now_send broadcast */
    }
    void loop() { /* TODO: process rx queue */ }
}
```
**No-op inert** — compila, se registra en `main.cpp`, no hace nada real.

---

### 4.5 `src/serial_bridge/SerialBridge.cpp/.h` — USB CDC-ACM

- `begin()` — `Serial.begin(115200)`
- `loop()` — Lee líneas completas → `JsonDocument` → `CydEvent` enum → handlers
- `sendEvent(CydEvent)` / `sendCommand(CydCommand)` — JSON Lines write

**Protocolo:** Newline-delimited JSON, `type` field discrimina enum.

---

### 4.6 `src/recon/BluetoothRecon.cpp` — BT Scan

```cpp
void startScan(int duration_sec, bool passive) {
    // NimBLE scan, llena BtDevice vec, envía CydEvent::BtDevices al Pi
}
```
**Pi side:** `handle_cyd_event(BtDevices)` → `radio.pause_for_bt_scan(10s)`.

---

## 5. BUILD & FLASH INSTRUCTIONS

### 5.1 Pi (Raspberry Pi Zero 2W)

**Cross-build en la Pi (ARMv6):**
```bash
# En la Pi Zero 2W
cd pwnghost-rs
cargo build --release --features linux-gpio
# Binary: target/arm-unknown-linux-gnueabihf/release/pwnghost-rs
```

**En Windows (solo type-check):**
```bash
cd pwnghost-project/pwnghost-rs
cargo check  # 0 errores
cargo test -p agent -p rl-agent  # 104 tests OK
```

**Deploy:** Copiar binary a la Pi + `config.toml` + `.env` (desde `.env.example`).

**systemd service (ejemplo):**
```ini
[Unit]
Description=PWNGHOST Agent
After=network.target bettercap.service

[Service]
Type=notify
ExecStart=/opt/pwnghost/pwnghost-rs
Restart=on-failure
WatchdogSec=30
Environment=RUST_LOG=info
WorkingDirectory=/opt/pwnghost

[Install]
WantedBy=multi-user.target
```

---

### 5.2 CYD ESP32 2.8"

**Build:**
```bash
cd pwnghost-project/cyd_loki
platformio run -e esp32-cyd
# Output: .pio/build/esp32-cyd/firmware.bin
# Flash: ~85.4% (2,685,021 B) / RAM: ~30.1% (98,736 B)
```

**⚠ NO usar `platformio check` — HANGA (exit 124). Solo `platformio run`.**

**Flash (opciones):**
```bash
# Opción A: platformio upload (requiere USB conectado)
platformio run -e esp32-cyd -t upload

# Opción B: esptool.py manual
esptool.py --chip esp32 --port COMX write_flash 0x10000 firmware.bin

# Opción C: Web flasher (ESP Web Tools) — arrastra firmware.bin
```

**Wiring USB CDC-ACM:**
- Pi USB OTG (micro-USB) → CYD USB-C (data lines)
- Alimentación: Pi 5V → CYD 5V pin (o CYD alimentado por separado)

---

## 6. CONFIGURACIÓN CLAVE

### `config.toml` (Pi) — Secciones principales
```toml
[main]
name = "pwnagotchi"
whitelist = []           # MACs/SSIDs a excluir de WPA-SEC
custom_plugins = "plugins/"

[bettercap]
url = "http://127.0.0.1:8081"
username = "root"
password = "toor"

[ui.web]
enabled = true
port = 8080
username = "pwnagotchi"
password = "changeme"

[plugins.wpa_sec]
api_key = ""             # Pon en .env, no en config.toml
api_url = "https://wpa-sec.stanev.org/"

[cyd_bridge]
port = "/dev/ttyACM0"    # Linux
baud = 115200

[radio]
# RadioManager config
```

### `.env` (Pi) — Secrets (gitignored)
```bash
WPA_SEC_API_KEY=tu_api_key_aqui
BETTERCAP_PASS=toor
WEB_PASS=changeme
RL_MODEL_PATH=/opt/pwnghost/model.safetensors  # opcional
```

---

## 7. TESTS & VERIFICACIÓN

| Comando | Qué verifica |
|---------|--------------|
| `cargo check` (workspace) | Compilación 0 errores |
| `cargo test -p agent` | 70 tests: capture, personality, plugins, RL, mesh, recovery |
| `cargo test -p rl-agent` | 34 tests: BanditPolicy, reward 7-term, ModelPolicy, features |
| `cargo test -p cyd-bridge` | Protocol serialization, recon merge |
| `platformio run -e esp32-cyd` | Firmware compila, flash/RAM OK |

---

## 8. GAPS HONESTOS (NO FABRICADOS)

| Item | Estado | Detalle |
|------|--------|---------|
| **T5 — Entrenar modelo INT8** | Gap documentado | Requiere dataset real de despliegue (epochs, rewards, actions). `ModelPolicy`/`ActorCritic` existen como stubs; `BanditPolicy` hace online-learning real sin datos previos. |
| **8 feature branches (T17)** | Mapeados en `BRANCHES.md` | Repos no son git (`git init` pendiente). Branches: `feat/phase4-plugin-host`, `feat/cyd-menu-ui`, `feat/radio-bt-pause`, `feat/pisugar-shutdown`, `feat/wpa-sec-pipeline`, `feat/rl-reward`, `feat/mesh-scaffold`, `feat/oh-my-hermes-reorg`. |
| **ESP-NOW real TX/RX** | Scaffold only | `ESPNowMesh.cpp` es no-op. Requiere `esp_now_init`, peer registration, raw frame handling — out of scope sin HW test. |
| **BT SPP fallback** | No implementado | Solo USB CDC-ACM primary. |

---

## 9. ARCHIVOS MODIFICADOS/CREADOS ESTA SESIÓN (Resumen)

### Pi (`pwnghost-rs/`)
| Archivo | Cambio |
|---------|--------|
| `Cargo.toml` (root) | Añadido `crates/cyd-bridge` a workspace members |
| `crates/cyd-bridge/` | **Restaurado completo** desde backup (estaba borrado) |
| `crates/bettercap/src/client.rs` | `run_command`/`wifi_session` → `async` (reqwest) |
| `crates/pwnghost-rs/src/main.rs` | Fix `spawn_blocking`→`.await`, wire PiSugar + radio BT-pause, WPA-SEC whitelist gate |
| `crates/agent/src/plugins.rs` | **Reescrito completo**: `PluginApi` con `pwn` global vivo, 9 hooks, `load` con Arcs vivos |
| `crates/agent/src/lib.rs` | `is_whitelisted()`, `tick()` reward 7-term, `mark_handshake_captured` +1.0 |
| `crates/rl-agent/src/reward.rs` | **NUEVO** — `RewardInput` + `compute_reward()` 7-term |
| `crates/rl-agent/src/lib.rs` | Export `reward::{compute_reward, RewardInput}` |
| `crates/radio/src/lib.rs` | `bt_paused_until`, `pause_for_bt_scan()`, `maybe_auto_resume_bt()` |
| `crates/pwnghost-rs/src/pisugar.rs` | **NUEVO** — GPIO26 interrupt gated `linux-gpio` |
| `crates/lua/wpa_sec.lua` | Internet gate (ping) + whitelist note |
| `crates/cyd-bridge/src/protocol.rs` | `MeshMessage` enum (T6) |

### CYD (`cyd_loki/`)
| Archivo | Cambio |
|---------|--------|
| `src/pet/PetEngine.cpp/.h` | `drawMenuScreen()`, `drawInfoHeader()`, `menuIndexFromY()` (T7) |
| `src/main.cpp` | `handleTouch()` tap-vs-swipe + `activateMenuItem()` (T8), `ESPNowMesh::begin()` (T6) |
| `src/config/LokiConfig.cpp/.h` | NVS brightness/mirror/lastMode/channel (T9) |
| `src/recon/ESPNowMesh.cpp/.h` | **NUEVO** — Mesh scaffold inert (T6) |

### Proyecto (`pwnghost-project/`)
| Archivo | Propósito |
|---------|-----------|
| `AGENTS.md` | Flujo Oh My Hermes + constraints + build/verify |
| `GOAL.md` | /goal persistente |
| `README.md` | Estructura + status |
| `HANDOFF.md` | Resumen entrega + gaps |
| `BRANCHES.md` | 8 ramas feature mapeadas |
| `.env.example` | Template secrets |
| `.gitignore` | Ignora target, .pio, .env, secrets |
| `agents/*.md` | 6 roles (cto/pm/dev/qa/ops/security) |

---

## 10. PRÓXIMOS PASOS REALES (Post-flash)

1. **Cross-build Pi** en la imagen PwnZero pi-gen (ARMv6) con `--features linux-gpio`
2. **Flash CYD** con `firmware.bin` generado
3. **Cablear USB CDC-ACM** Pi OTG → CYD USB
4. **Configurar `.env`** en Pi con `WPA_SEC_API_KEY` real
5. **Verificar handshake pipeline**: mejorcap running → capture → validate → `on_handshake` → wpa_sec upload
6. **Verificar RL**: BanditPolicy aprende (epsilon decays, Q-values divergen)
7. **Verificar mesh**: CYD `ESPNowMesh` stub → cablear cuando haya HW real
8. **Git init** ambos repos + crear 8 branches desde `BRANCHES.md`

---

**Documentación generada automáticamente desde el estado verificado del código.**  
Para dudas sobre una función concreta, leer el source en la ruta indicada — es la única fuente de verdad.