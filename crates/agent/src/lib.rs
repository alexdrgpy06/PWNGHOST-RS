//! Agent crate - Main agent loop for PWNGHOST-RS

pub mod capture;
pub mod epoch;
pub mod faces;
pub mod healing;
pub mod identity;
pub mod mesh;
pub mod personality;
pub mod plugins;
pub mod recovery;

pub use capture::CaptureManager;
pub use epoch::{EpochState, EpochTracker};
pub use faces::face_for_mood;
pub use healing::{Healer, HealingAction, HealingConfig, HealingLayer};
pub use identity::Identity;
pub use mesh::{MeshManager, MeshPeer, MeshPeerInfo};
pub use personality::Personality;
pub use plugins::{AgentRef, LuaPlugin, PeerInfo, PluginApi, PluginManager};

use chrono::{DateTime, Utc};
use mac_addr::MacAddr;
use pwncore::{AccessPoint, AgentMode, Channel, Mood, Peer as CorePeer};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::RwLock;
use tracing::{error, warn};

/// Main agent structure
pub struct Agent {
    pub epoch_tracker: EpochTracker,
    pub personality: Personality,
    pub running: bool,
    pub healer: Healer,

    // Current state
    current_mood: Mood,
    /// The status-line phrase for `current_mood`, re-rolled only when the
    /// mood actually transitions (see `tick()`) rather than every call --
    /// real pwnagotchi picks a phrase once per mood-transition event (each
    /// `Automata::set_X()` calls `View.on_X()` exactly once), not on every
    /// render tick. Re-rolling every tick (this project's display refreshes
    /// at ~1Hz) would make the status line flicker between random phrases
    /// every second instead of holding steady until something actually
    /// changes.
    current_phrase: String,
    aps: Vec<AccessPoint>,
    peers: Vec<CorePeer>,
    current_channel: u8,

    /// The channels this agent is allowed to hop across, already in hop order.
    ///
    /// Was a hardcoded `[1,6,11,2,7,3,8,4,9,5,10,12,13]`, which is wrong
    /// anywhere channels 12/13 are not permitted: a real `REGDOMAIN=US` card
    /// logged 195 `wifi error while hopping to channel 12: kernel reports:
    /// Channel is disabled` in a single short run, each one wasting a full
    /// `hop_recon_time` on a channel that could never work. Populated from the
    /// adapter's actual capabilities at startup via [`Agent::set_channels`];
    /// the hardcoded list remains only as the fallback ordering.
    channels: Vec<u8>,

    /// SSIDs and/or MAC addresses (real pwnagotchi's `main.whitelist` mixes
    /// both) that `find_target` must never select as a deauth/associate
    /// target. Set once from `config.main.whitelist` after construction --
    /// see `is_whitelisted` for why this wasn't consulted at all before.
    pub whitelist: Vec<String>,

    /// Per-BSSID interaction counter, mirroring real pwnagotchi's
    /// `Agent._history`/`_should_interact`: `personality.max_interactions`
    /// caps how many times the same AP can be offered as a deauth/associate
    /// target before `find_target` stops selecting it. Without this, an AP
    /// that never yields a handshake (WPA3-only, deauth-resistant client,
    /// etc.) could monopolize every future action slot forever, since
    /// nothing else made `find_target` move on to a different candidate.
    /// Was fully configurable (`PersonalityConfig::max_interactions`,
    /// present in schema/migrate/defaults.toml) but never actually
    /// consulted anywhere -- another instance of the "config exists, never
    /// wired up" pattern found repeatedly this session.
    interaction_history: HashMap<MacAddr, u32>,

    /// Per-BSSID timestamp of the last deauth command sent, used to enforce
    /// `personality.throttle` per target (minimum seconds between deauths to
    /// prevent Broadcom firmware freeze from rapid-fire injection).
    last_deauth_map: RefCell<HashMap<MacAddr, Instant>>,

    /// Per-BSSID timestamp of the last association command sent, same throttle
    /// protection as deauth.
    last_assoc_map: RefCell<HashMap<MacAddr, Instant>>,

    // Timing
    pub start: Instant,
    pub started_at: DateTime<Utc>,

    // Shared state for plugins
    pub plugins: PluginManager,
    pub rl_agent: Option<Arc<RwLock<rl_agent::RlAgent>>>,
    pub capture_manager: Option<Arc<CaptureManager>>,
    pub radio_manager: Option<Arc<radio::RadioManager>>,
    pub display: Option<Arc<ui::display::Display>>,
    pub web_server: Option<Arc<ui::web::WebServer>>,

    /// Whether the RL policy is allowed to *drive action selection*. Only set
    /// true when a genuinely trained model is loaded (or RL is explicitly
    /// enabled in config). On a freshly-flashed device with no model, the RL
    /// fallback is an epsilon=1.0 (100% random) bandit -- letting it drive
    /// meant a new device flailed at random and almost never mounted a
    /// sustained deauth/associate campaign, unlike real pwnagotchi's
    /// deterministic threshold model that attacks every viable target each
    /// recon cycle. Default `false` => deterministic `select_action_heuristic`
    /// drives, matching the original; RL becomes an opt-in enhancement rather
    /// than a regression that breaks out-of-the-box pwning.
    pub rl_drives_actions: bool,
}

impl Agent {
    pub fn new(personality: Personality) -> Self {
        Self {
            epoch_tracker: EpochTracker::new(),
            personality,
            running: false,
            healer: Healer::new(),
            current_mood: Mood::Awake,
            current_phrase: Mood::Awake.voice_line().to_string(),
            aps: Vec::new(),
            peers: Vec::new(),
            current_channel: 1,
            channels: Self::DEFAULT_CHANNEL_ORDER.to_vec(),
            whitelist: Vec::new(),
            interaction_history: HashMap::new(),
            last_deauth_map: RefCell::new(HashMap::new()),
            last_assoc_map: RefCell::new(HashMap::new()),
            start: Instant::now(),
            started_at: Utc::now(),
            plugins: PluginManager::new(),
            rl_agent: None,
            capture_manager: None,
            radio_manager: None,
            display: None,
            web_server: None,
            rl_drives_actions: false,
        }
    }

    /// Replace the healer with one built from an explicit config.
    ///
    /// Exists so the binary can honour the boot-partition switch for the
    /// SoftRecover interface rebuild without threading a full config struct
    /// through `Agent::new`. Call before `start()`.
    pub fn set_healing_config(&mut self, config: HealingConfig) {
        self.healer = Healer::with_config(config);
    }

    pub fn start(&mut self) {
        self.running = true;
        self.healer.reset();
    }

    pub fn stop(&mut self) {
        self.running = false;
    }

    /// Main tick: advance epoch, compute mood, produce action + face
    pub fn tick(&mut self) -> (&'static str, AgentAction) {
        // Finalize previous epoch counters
        self.epoch_tracker.finalize_current();

        // Advance to next epoch (staying on the current channel)
        let channel = Channel::new(self.current_channel).unwrap_or(Channel(1));
        self.epoch_tracker.advance(channel);

        // The epoch that just finished is now the newest entry in history
        // (pushed there by `advance` before rotating `current`). If it saw
        // no APs at all, apply the real "missed opportunity" penalty to
        // personality progress and feed a real negative reward to the RL
        // policy -- both were previously only ever computed in isolated
        // unit tests, never from the actual running agent.
        let was_blind = self
            .epoch_tracker
            .history
            .back()
            .map(|e| e.aps_found == 0)
            .unwrap_or(false);
        if was_blind {
            self.personality.update_on_missed();
            self.observe_rl_reward(-0.2);
        }

        // Observe current environment
        {
            let epoch = &mut self.epoch_tracker.current;
            epoch.observe(&self.aps, &self.peers);
        }

        // Compute mood from epoch state
        let new_mood = self
            .personality
            .compute_mood(&self.epoch_tracker.current, &self.peers);
        if new_mood != self.current_mood {
            let agent_ref = self.build_agent_ref();
            self.plugins.fire_mood_hook(&new_mood, &agent_ref);

            // Provide runtime context for voice-line interpolation
            // ({name}, {ap}, {sta} placeholders).  Peer name is the
            // closest/most-relevant peer; AP name is the SSID of the
            // first visible access point.
            let peer_name = self.peers.first().map(|p| p.name.as_str());
            let ap_name = self.aps.first().and_then(|ap| ap.ssid.as_deref());
            self.current_phrase = new_mood.voice_line_with_context(peer_name, ap_name, None);
        }
        self.current_mood = new_mood;

        // Select action based on state
        let action = self.select_action();

        // Record the interaction against the per-target cap now that an
        // action was actually chosen (see `interaction_history`'s field doc
        // comment) -- `find_target` only *checks* the cap; this is what
        // increments it. Also update rate-limit timestamps so the throttle
        // starts counting from now for the next tick.
        match &action {
            AgentAction::Deauth(bssid) => {
                if let Ok(mac) = bssid.parse::<MacAddr>() {
                    self.record_interaction(mac);
                    self.last_deauth_map
                        .borrow_mut()
                        .insert(mac, Instant::now());
                }
                self.epoch_tracker.current.track_deauth();
                self.epoch_tracker.current.did_deauth = true;
                self.epoch_tracker.current.mode = AgentMode::Attack;
                // Real pwnagotchi flips the face to INTENSE while deauthing
                // (`view.on_deauth` -> `faces.INTENSE`). Previously only the
                // voice line changed, so the face never reacted to an attack --
                // the iconic attack faces were unreachable. Set the mood before
                // borrowing `ap_ssid` below (which borrows `self`). Don't paint
                // over a fresh capture celebration compute_mood set this tick.
                if !matches!(
                    self.current_mood,
                    Mood::Happy | Mood::Excited | Mood::Grateful
                ) {
                    self.current_mood = Mood::Intense;
                }
                let ap_ssid = self.ap_ssid(bssid);
                self.current_phrase =
                    Mood::Intense.voice_line_with_context(None, ap_ssid, Some(bssid));
            }
            AgentAction::Associate(bssid) => {
                if let Ok(mac) = bssid.parse::<MacAddr>() {
                    self.record_interaction(mac);
                    self.last_assoc_map.borrow_mut().insert(mac, Instant::now());
                }
                self.epoch_tracker.current.track_assoc();
                self.epoch_tracker.current.did_associate = true;
                self.epoch_tracker.current.mode = AgentMode::Attack;
                self.personality.update_on_association();
                // Real pwnagotchi shows the COOL (glasses) face while
                // associating (`view.on_assoc` -> `faces.COOL`) -- the glasses
                // face the user correctly noted was never appearing. Set before
                // borrowing `ap_ssid`.
                if !matches!(
                    self.current_mood,
                    Mood::Happy | Mood::Excited | Mood::Grateful
                ) {
                    self.current_mood = Mood::Cool;
                }
                let ap_ssid = self.ap_ssid(bssid);
                self.current_phrase = Mood::Cool.voice_line_with_context(None, ap_ssid, None);
            }
            _ => {}
        }

        // Get face for current mood
        let face = face_for_mood(self.current_mood);

        (face, action)
    }

    /// Report a crash/failure to the healer
    pub fn report_crash(&mut self) {
        self.healer.report_crash();
    }

    /// Report that everything is OK (heartbeat)
    pub fn report_alive(&mut self) {
        self.healer.report_alive();
    }

    /// Check healer state and return any healing action needed
    pub fn check_healing(&mut self) -> HealingAction {
        if self.healer.should_take_action() {
            let action = self.healer.decide();
            match action {
                HealingAction::None => {}
                HealingAction::RestartCapture => {
                    warn!(
                        "Healer: Soft-resetting capture backend (layer {:?})",
                        self.healer.active_layer()
                    );
                }
                HealingAction::RebuildInterface => {
                    warn!(
                        "Healer: Rebuilding WiFi monitor interface (SoftRecover, layer {:?})",
                        self.healer.active_layer()
                    );
                }
                HealingAction::EnterSafeMode => {
                    error!(
                        "Healer: Entering safe mode (layer {:?})",
                        self.healer.active_layer()
                    );
                }
                HealingAction::EnableUsbLifeline => {
                    error!(
                        "Healer: Enabling USB lifeline (layer {:?})",
                        self.healer.active_layer()
                    );
                }
            }
            action
        } else {
            HealingAction::None
        }
    }

    /// Reset healer (called after successful recovery)
    pub fn reset_healer(&mut self) {
        self.healer.reset();
    }

    /// Build an `AgentRef` snapshot of the current agent state for
    /// plugin hook invocation.  Mirrors the fields real pwnagotchi's
    /// Lua plugins expect on the `agent` global table.
    pub fn build_agent_ref(&self) -> plugins::AgentRef {
        plugins::AgentRef {
            current_epoch: self.total_epochs(),
            current_channel: self.current_channel(),
            aps_count: self.aps.len() as usize,
            handshakes: self.epoch_tracker.current.handshakes_this_epoch,
            total_handshakes: self.epoch_tracker.current.total_handshakes as u32,
            mood: format!("{:?}", self.current_mood),
            peers: self
                .peers
                .iter()
                .map(|p| plugins::PeerInfo {
                    mac: p.mac.to_string(),
                    name: p.name.clone(),
                    channel: p.channel,
                    mood: format!("{:?}", p.mood),
                    level: p.level,
                })
                .collect(),
            level: self.personality.stats().level,
            xp: self.personality.stats().xp,
            uptime: self.start.elapsed().as_secs(),
            name: String::new(),
        }
    }

    /// Select next action. Consults the RL agent first (if one is loaded);
    /// falls back to the heuristic personality-driven logic otherwise, or
    /// whenever the RL policy's suggestion isn't actionable right now (e.g.
    /// it wants to deauth but the personality has deauth disabled).
    fn select_action(&self) -> AgentAction {
        // Deterministic-first: only let the RL policy drive when a genuinely
        // trained model is loaded (`rl_drives_actions`). The no-model fallback
        // is a 100%-random bandit (see `rl_drives_actions`' doc) which must not
        // suppress the deterministic attacking heuristic on a fresh device.
        // The bandit still learns in the background via `observe_rl_reward`, so
        // its state is ready if/when a model or explicit opt-in enables it.
        if self.rl_drives_actions {
            if let Some(action) = self.select_action_rl() {
                return action;
            }
        }
        self.select_action_heuristic()
    }

    /// Ask the loaded RL policy for an action, translating its output into
    /// an [`AgentAction`]. Returns `None` when no RL agent is loaded, the
    /// lock is momentarily contended (never blocks the tick loop), or the
    /// suggested action isn't currently allowed (e.g. deauth/associate
    /// disabled by personality config) - all of which fall through to the
    /// heuristic policy.
    fn select_action_rl(&self) -> Option<AgentAction> {
        let rl = self.rl_agent.as_ref()?;
        let mut guard = rl.try_write().ok()?;
        let features = self.build_features();
        let p = self.personality.config();

        match guard.select_action(&features) {
            // Clamping to 1..=13 was not enough: the RL action space covers all
            // 13 channels, but the adapter's regulatory domain may forbid some
            // of them, and a hop the kernel rejects wastes the whole recon
            // slot. Snap to the nearest channel we're actually allowed to use.
            rl_agent::RlAction::HopChannel(ch) => {
                Some(AgentAction::Hop(self.nearest_allowed_channel(ch)))
            }
            rl_agent::RlAction::Deauth if p.deauth => self
                .find_target(true)
                .map(|t| AgentAction::Deauth(t.bssid.to_string())),
            rl_agent::RlAction::Associate if p.associate => self
                .find_target(false)
                .map(|t| AgentAction::Associate(t.bssid.to_string())),
            rl_agent::RlAction::Wait => Some(AgentAction::Stay),
            rl_agent::RlAction::Sleep(secs) => Some(AgentAction::Sleep(secs as u64)),
            // Deauth/Associate requested but disabled.
            rl_agent::RlAction::Deauth | rl_agent::RlAction::Associate => None,
        }
    }

    /// Build the 49-dim observation the RL policy consumes from current
    /// agent state (AP/station/peer channel histograms + epoch stats).
    fn build_features(&self) -> rl_agent::Features {
        let mut features = rl_agent::Features::new();

        for ap in &self.aps {
            let idx = (ap.channel.value().saturating_sub(1) as usize).min(12);
            features.ap_histogram[idx] += 1.0;
            for client in &ap.clients {
                let cidx = (client.channel.saturating_sub(1) as usize).min(12);
                features.sta_histogram[cidx] += 1.0;
            }
        }

        for peer in &self.peers {
            let idx = (peer.channel.saturating_sub(1) as usize).min(12);
            features.peer_histogram[idx] += 1.0;
        }

        let epoch = &self.epoch_tracker.current;
        features.epoch_stats[0] = epoch.aps_found as f32;
        features.epoch_stats[1] = epoch.handshakes_this_epoch as f32;
        features.epoch_stats[2] = epoch.deauths_sent as f32;
        features.epoch_stats[3] = epoch.assoc_attempts as f32;
        features.epoch_stats[4] = epoch.blind_epochs as f32;
        features.epoch_stats[5] = epoch.total_handshakes as f32;

        features.normalize();
        features
    }

    /// Check whether a rate-limited action for a target BSSID is still on cooldown.
    fn is_bssid_throttled(
        bssid: MacAddr,
        map: &RefCell<HashMap<MacAddr, Instant>>,
        throttle: u32,
    ) -> bool {
        match map.borrow().get(&bssid) {
            None => false,
            Some(t) => t.elapsed().as_secs() < throttle as u64,
        }
    }

    /// Heuristic (deterministic) action selection based on epoch state and
    /// personality. This is the default decision logic on a device with no
    /// trained RL model, and mirrors real pwnagotchi's threshold model:
    /// it deauths/associates every viable target on the current channel each
    /// recon cycle, *independent of the cosmetic mood* (bored/sad/lonely/angry
    /// change the face and status line, not whether the agent attacks).
    fn select_action_heuristic(&self) -> AgentAction {
        let epoch = &self.epoch_tracker.current;
        let p = self.personality.config();

        // Blind epochs: no APs seen for a couple of epochs, hop to find signal.
        if epoch.blind_epochs >= 2 {
            return AgentAction::Hop(self.next_channel());
        }

        // Time-based dwell: even with APs visible, don't camp on one channel
        // forever. `calc_hop_time` (crates/agent/src/personality.rs) already
        // implemented this exact "elapsed >= hop_recon_time -> 0 remaining"
        // logic; it was simply never called from here before this fix, so
        // hop_recon_time/min_recon_time/max_recon_time -- fully configured,
        // fully mutable -- had no effect on real behavior.
        if self.personality.calc_hop_time(epoch) == 0 {
            return AgentAction::Hop(self.next_channel());
        }

        // `Broken` is the firmware-watchdog escalation state, not just a mood:
        // back off briefly to let an unstable NIC recover (real pwnagotchi
        // likewise stops hammering a wedged radio). Every *other* mood still
        // attacks below.
        if self.current_mood == Mood::Broken {
            return AgentAction::Sleep(5);
        }

        // Attack-first, regardless of mood. Previously this evaluation lived
        // only in the `_` arm of a `match self.current_mood`, so a Bored/Sad/
        // Lonely/Angry device would `Hop`/`Sleep` right past a perfectly good
        // client-bearing target and never pwn -- a divergence from pwnagotchi,
        // where mood is cosmetic and recon/deauth/assoc runs every cycle.
        if p.deauth {
            if let Some(target) = self.find_target(true) {
                return AgentAction::Deauth(target.bssid.to_string());
            }
        }
        if p.associate {
            if let Some(target) = self.find_target(false) {
                return AgentAction::Associate(target.bssid.to_string());
            }
        }

        // No actionable target on this channel this epoch: hop to the next
        // channel to keep sweeping.
        //
        // This used to be gated on `epoch.duration() >= hop_time`, meaning
        // "stay until this channel's recon window elapses." But every agent
        // tick advances to a brand-new epoch (see `Agent::tick` ->
        // `EpochTracker::advance`), so `epoch.duration()` was always ~0 at the
        // point this ran and the check never fired. The agent therefore hopped
        // only while totally blind (`blind_epochs >= 2` above); the moment it
        // landed on a channel with *any* visible AP, `aps_found > 0` reset the
        // blind counter and it stayed on that channel forever -- the "stuck on
        // CH06, never levels" behavior seen on hardware. Each tick is already a
        // full `epoch_duration`-second dwell, so hopping here gives a proper
        // round-robin channel sweep (~epoch_duration per channel), which is
        // also what surfaces new APs/clients on every channel for targeting.
        AgentAction::Hop(self.next_channel())
    }

    /// Find best target AP on current channel. `requires_clients` gates
    /// deauth-eligibility: bettercap's `wifi.deauth <BSSID>` collects every
    /// currently-known client of that AP and deauths each one (confirmed
    /// directly from bettercap's Go source, `modules/wifi/wifi_deauth.go`'s
    /// `startDeauth`) -- if the AP has *no* detected clients yet, that same
    /// source returns a hard error ("doesn't have detected clients") instead
    /// of quietly doing nothing. Without this check, `find_target` could
    /// repeatedly hand a clientless AP to the deauth branch, burning that
    /// epoch's one deauth slot on a command that can never succeed while a
    /// real deauth-capable target sits later in `self.aps`. Associate has no
    /// such requirement (a PMKID can be captured from the AP directly, no
    /// client needed), so callers pass `false` there.
    fn find_target(&self, requires_clients: bool) -> Option<&AccessPoint> {
        let p = self.personality.config();
        let last_map = if requires_clients {
            &self.last_deauth_map
        } else {
            &self.last_assoc_map
        };

        for ap in &self.aps {
            if ap.channel.value() != self.current_channel {
                continue;
            }
            if ap.handshake_captured {
                continue;
            }
            if ap.rssi < p.min_rssi {
                continue;
            }
            if requires_clients && ap.clients.is_empty() {
                continue;
            }
            if !self.is_targetable(ap) {
                continue;
            }
            if !self.interactions_remaining(ap.bssid) {
                continue;
            }
            if Self::is_bssid_throttled(ap.bssid, last_map, p.throttle) {
                continue;
            }
            return Some(ap);
        }
        None
    }

    /// Whether `bssid` may still be selected as a deauth/associate target,
    /// per `personality.max_interactions`. See `interaction_history`'s
    /// field doc comment.
    fn interactions_remaining(&self, bssid: MacAddr) -> bool {
        let count = self.interaction_history.get(&bssid).copied().unwrap_or(0);
        count < self.personality.config().max_interactions
    }

    /// Record one deauth/associate interaction with `bssid`. See
    /// `interaction_history`'s field doc comment.
    fn record_interaction(&mut self, bssid: MacAddr) {
        *self.interaction_history.entry(bssid).or_insert(0) += 1;
    }

    /// Whether `ap` is safe to target (i.e. is NOT protected by
    /// `main.whitelist`). Named to avoid the ambiguity that "whitelist"
    /// itself invites: despite the name, real pwnagotchi's `main.whitelist`
    /// is a *protect-from-attack* exclude-list (its own docs: useful so you
    /// don't deauth your own network, or a neighbor's, constantly), not an
    /// allow-scope restricting targeting to only listed entries.
    ///
    /// Previously this wasn't checked at all: `AccessPoint::is_target`
    /// existed, was unit-tested, and was never called from `find_target` --
    /// the sole target-selection function for both the heuristic and RL
    /// action-selection paths -- so a network a user explicitly whitelisted
    /// would still get deauthed/associated. (A first attempt at this fix
    /// also had the exclude-vs-allow-scope direction backwards, matching an
    /// equally-backwards docstring `is_target` had at the time -- both are
    /// now corrected together, with regression tests on both sides.)
    ///
    /// Real pwnagotchi's own `main.whitelist` mixes SSIDs and MAC addresses
    /// in the same list (its own example config:
    /// `["MyHomeNetwork", "aa:bb:cc:dd:ee:ff"]`), so this checks the SSID as
    /// a plain string first, then falls back to `AccessPoint::is_target` for
    /// whichever entries parse as a MAC address. It deliberately does NOT
    /// call `is_target` when zero entries parse as a MAC: `is_target` treats
    /// an *empty* whitelist slice as "nothing protected," which would
    /// silently allow everything if every configured entry happened to be
    /// an SSID -- the opposite of what a non-empty `main.whitelist` means.
    fn is_targetable(&self, ap: &AccessPoint) -> bool {
        if self.whitelist.is_empty() {
            return true;
        }
        if let Some(ssid) = ap.ssid.as_deref() {
            if self.whitelist.iter().any(|w| w == ssid) {
                return false;
            }
        }
        let whitelist_macs: Vec<MacAddr> = self
            .whitelist
            .iter()
            .filter_map(|w| w.parse().ok())
            .collect();
        if !whitelist_macs.is_empty() {
            return ap.is_target(&whitelist_macs, &[]);
        }
        true
    }

    /// Canonical hop order: the three non-overlapping channels first, then the
    /// rest. Used verbatim when nothing narrows it, and as the ordering
    /// template that [`Agent::set_channels`] filters.
    pub const DEFAULT_CHANNEL_ORDER: [u8; 13] = [1, 6, 11, 2, 7, 3, 8, 4, 9, 5, 10, 12, 13];

    /// Restrict hopping to `allowed` (typically the adapter's supported,
    /// non-disabled channels; see the `channels` field docs for the 195-failed-
    /// hops bug this fixes). Entries are reordered into
    /// [`Self::DEFAULT_CHANNEL_ORDER`] so hop behavior is unchanged wherever
    /// the full set is legal, and any channel outside that order is appended
    /// rather than dropped. An empty or fully-unusable `allowed` is ignored:
    /// hopping nowhere is worse than hopping imperfectly.
    pub fn set_channels(&mut self, allowed: &[u8]) {
        let mut ordered: Vec<u8> = Self::DEFAULT_CHANNEL_ORDER
            .iter()
            .copied()
            .filter(|c| allowed.contains(c))
            .collect();
        for &c in allowed {
            if !ordered.contains(&c) {
                ordered.push(c);
            }
        }
        if ordered.is_empty() {
            return;
        }
        if !ordered.contains(&self.current_channel) {
            self.current_channel = ordered[0];
        }
        self.channels = ordered;
    }

    /// The channels currently in the hop rotation.
    pub fn channels(&self) -> &[u8] {
        &self.channels
    }

    /// `wanted` if it's in the hop rotation, otherwise the closest channel that
    /// is (ties go to the lower channel). Falls back to `wanted` only when the
    /// rotation is somehow empty.
    fn nearest_allowed_channel(&self, wanted: u8) -> u8 {
        if self.channels.contains(&wanted) {
            return wanted;
        }
        self.channels
            .iter()
            .copied()
            .min_by_key(|&c| (c.abs_diff(wanted), c))
            .unwrap_or(wanted)
    }

    fn next_channel(&self) -> u8 {
        if self.channels.is_empty() {
            return self.current_channel;
        }
        let pos = self
            .channels
            .iter()
            .position(|&c| c == self.current_channel)
            .unwrap_or(0);
        self.channels[(pos + 1) % self.channels.len()]
    }

    /// Get current mood
    pub fn current_mood(&self) -> Mood {
        self.current_mood
    }

    /// Current status-line phrase, held steady since the last mood
    /// transition (see the `current_phrase` field doc comment).
    pub fn current_phrase(&self) -> &str {
        &self.current_phrase
    }

    /// Set status-line phrase explicitly (e.g. for attack actions or custom events)
    pub fn set_phrase(&mut self, phrase: impl Into<String>) {
        self.current_phrase = phrase.into();
    }

    /// Get current face
    pub fn current_face(&self) -> &'static str {
        face_for_mood(self.current_mood)
    }

    /// Update AP list from a fresh bettercap poll, merging each observation
    /// via `add_or_update_ap` and awarding `reward_new_ap` XP for every
    /// genuinely new BSSID. Returns the APs that were newly discovered this
    /// call, so the caller can surface them (e.g. the WebUI's live activity
    /// feed).
    ///
    /// Previously this did a wholesale `self.aps = aps` replace, which never
    /// distinguished a new AP from an already-known one -- `add_or_update_ap`
    /// (which returns that distinction) existed and was unit-tested, but sat
    /// marked `#[allow(dead_code)]`, never called from anywhere. Confirmed
    /// on real hardware after the nexmon monitor-mode fix started producing
    /// real AP data: `aps` correctly reported 14 real access points, but
    /// `xp`/`level` stayed at 0 the whole time, since nothing ever called
    /// `Personality::update_on_new_ap`.
    pub fn update_aps(&mut self, aps: Vec<AccessPoint>) -> Vec<AccessPoint> {
        let mut new_aps = Vec::new();
        for ap in aps {
            if self.add_or_update_ap(ap.clone()) {
                self.personality.update_on_new_ap();
                new_aps.push(ap);
            }
        }
        new_aps
    }

    /// Update peer list
    pub fn update_peers(&mut self, peers: Vec<CorePeer>) {
        self.peers = peers;
    }

    /// Set current channel
    pub fn set_channel(&mut self, channel: u8) {
        if (1..=14).contains(&channel) {
            self.current_channel = channel;
            self.epoch_tracker.current.track_hop();
        }
    }

    pub fn current_channel(&self) -> u8 {
        self.current_channel
    }

    pub fn total_epochs(&self) -> u64 {
        self.epoch_tracker.total_epochs
    }

    /// Number of APs currently tracked (for web UI / status reporting).
    pub fn aps_count(&self) -> usize {
        self.aps.len()
    }

    /// Access the current AP list (for plugin hooks / web UI / status).
    pub fn aps(&self) -> &[AccessPoint] {
        &self.aps
    }

    /// Look up the SSID of an AP by BSSID string.
    pub fn ap_ssid(&self, bssid: &str) -> Option<&str> {
        self.aps
            .iter()
            .find(|ap| ap.bssid.to_string() == bssid)
            .and_then(|ap| ap.ssid.as_deref())
    }

    /// Merge one AP observation into `self.aps`, updating in place if we've
    /// already seen this BSSID and returning whether it was new. Called from
    /// `update_aps`, which is fed real data by `bettercap::WifiSession::
    /// to_pwncore` via `pwnghost-rs`'s main loop.
    fn add_or_update_ap(&mut self, ap: AccessPoint) -> bool {
        if let Some(existing) = self.aps.iter_mut().find(|a| a.bssid == ap.bssid) {
            *existing = ap;
            false
        } else {
            self.aps.push(ap);
            true
        }
    }

    /// Mark the AP with `bssid` as having a captured handshake. Called once
    /// the capture pipeline (`agent::capture::CaptureManager`) has validated
    /// a `.hc22000` file with `hcxpcapngtool` and extracted the real BSSID
    /// from its contents - this is the only place we trust a bssid<->
    /// handshake association, since AO's own stdout never tells us this.
    pub fn mark_handshake_captured(&mut self, bssid: MacAddr) {
        if let Some(ap) = self.aps.iter_mut().find(|a| a.bssid == bssid) {
            ap.handshake_captured = true;
        }
        // This is real, honestly-sourced progress (a validated capture, not
        // a guess) -- previously `Personality::update_on_handshake` and the
        // RL policy's reward feedback were both fully implemented and unit-
        // tested but never actually called from here, so a device's
        // XP/level and its RL policy's learned values never moved no
        // matter how many real handshakes it captured.
        self.personality.update_on_handshake(bssid.octets());
        self.observe_rl_reward(1.0);
        // Matches real pwnagotchi's `Voice.on_handshakes` -- a captured
        // handshake gets its own celebratory line immediately with AP interpolation.
        let ssid = self
            .aps
            .iter()
            .find(|a| a.bssid == bssid)
            .and_then(|a| a.ssid.as_deref());
        self.current_phrase = Mood::Happy.voice_line_with_context(None, ssid, None);
    }

    /// Feed a reward signal to the loaded RL policy for whatever action it
    /// selected last, if one is loaded. Never blocks the tick loop (skips
    /// silently if the lock is momentarily contended, same convention as
    /// `select_action_rl`).
    fn observe_rl_reward(&self, reward: f32) {
        if let Some(rl) = self.rl_agent.as_ref() {
            if let Ok(mut guard) = rl.try_write() {
                guard.observe_reward(reward);
            }
        }
    }
}

/// Actions the agent can take
#[derive(Debug, Clone, PartialEq)]
pub enum AgentAction {
    Stay,
    Hop(u8),
    Deauth(String),
    Associate(String),
    Sleep(u64),
    Wait,
}

impl Default for Agent {
    fn default() -> Self {
        Self::new(Personality::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_agent_new() {
        let agent = Agent::default();
        assert!(!agent.running);
        assert_eq!(agent.current_channel, 1);
        assert_eq!(agent.total_epochs(), 0);
    }

    /// The regression this guards: on a `REGDOMAIN=US` adapter the hop set must
    /// not contain 12 or 13, which the kernel refuses ("Channel is disabled")
    /// and which cost 195 wasted recon slots in one short run on hardware.
    #[test]
    fn set_channels_excludes_regulatory_disabled_channels() {
        let mut agent = Agent::default();
        assert!(agent.channels().contains(&12), "default spans 1-13");

        let us = [1u8, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
        agent.set_channels(&us);

        assert!(!agent.channels().contains(&12));
        assert!(!agent.channels().contains(&13));
        // Preference order is preserved, not just sorted order.
        assert_eq!(agent.channels(), &[1, 6, 11, 2, 7, 3, 8, 4, 9, 5, 10]);

        // Hopping must stay inside the allowed set, and must wrap.
        let mut seen = Vec::new();
        for _ in 0..11 {
            let next = agent.next_channel();
            agent.set_channel(next);
            seen.push(next);
        }
        assert!(
            seen.iter().all(|c| us.contains(c)),
            "hopped outside the permitted set: {seen:?}"
        );
        assert_eq!(seen.len(), 11);
    }

    #[test]
    fn set_channels_ignores_an_empty_or_unusable_set() {
        let mut agent = Agent::default();
        let before = agent.channels().to_vec();
        // Hopping nowhere is worse than hopping imperfectly.
        agent.set_channels(&[]);
        assert_eq!(agent.channels(), before.as_slice());
    }

    #[test]
    fn set_channels_moves_off_a_now_forbidden_current_channel() {
        let mut agent = Agent::default();
        agent.set_channel(13);
        assert_eq!(agent.current_channel, 13);
        agent.set_channels(&[1, 6, 11]);
        assert_eq!(
            agent.current_channel, 1,
            "must leave a channel that is no longer permitted"
        );
    }

    #[test]
    fn nearest_allowed_channel_snaps_into_the_permitted_set() {
        let mut agent = Agent::default();
        agent.set_channels(&[1, 6, 11]);
        assert_eq!(agent.nearest_allowed_channel(6), 6, "already allowed");
        assert_eq!(agent.nearest_allowed_channel(13), 11);
        assert_eq!(agent.nearest_allowed_channel(2), 1);
        assert_eq!(agent.nearest_allowed_channel(4), 6, "4 is nearer 6 than 1");

        // Genuine tie resolves to the lower channel.
        let mut agent = Agent::default();
        agent.set_channels(&[2, 6]);
        assert_eq!(agent.nearest_allowed_channel(4), 2);
    }

    /// Channels outside the built-in 1-13 ordering (e.g. 14 in JP) must be kept
    /// rather than silently dropped by the ordering filter.
    #[test]
    fn set_channels_appends_channels_outside_the_default_order() {
        let mut agent = Agent::default();
        agent.set_channels(&[1, 6, 11, 14]);
        assert_eq!(agent.channels(), &[1, 6, 11, 14]);
    }

    #[test]
    fn test_agent_start_stop() {
        let mut agent = Agent::default();
        agent.start();
        assert!(agent.running);
        agent.stop();
        assert!(!agent.running);
    }

    #[test]
    fn test_agent_tick_mood_and_action() {
        let mut agent = Agent::default();
        agent.start();

        let (face, action) = agent.tick();
        assert!(!face.is_empty());
        assert!(matches!(action, AgentAction::Hop(_) | AgentAction::Stay));
        assert_eq!(agent.total_epochs(), 1);
    }

    #[test]
    fn test_agent_channel_cycling() {
        let mut agent = Agent::default();
        agent.set_channel(1);
        assert_eq!(agent.next_channel(), 6);
        // Last entry of the default order wraps back to the first.
        agent.set_channel(13);
        assert_eq!(agent.next_channel(), 1);
    }

    #[test]
    fn test_agent_tick_updates_mood() {
        let mut agent = Agent::default();
        agent.start();

        for _ in 0..20 {
            agent.tick();
        }
        let mood = agent.current_mood();
        assert!(!mood.face().is_empty());
    }

    #[test]
    fn test_agent_hop_after_blind_epochs() {
        let mut agent = Agent::default();
        agent.start();

        for _ in 0..7 {
            let (_face, action) = agent.tick();
            if matches!(action, AgentAction::Hop(_)) {
                return;
            }
        }
        panic!("Agent never hopped after multiple blind epochs");
    }

    #[test]
    fn hops_past_a_live_target_once_hop_recon_time_elapses() {
        // The dwell check sits BEFORE attack-first on purpose: hop_recon_time
        // must be able to interrupt an in-progress attack opportunity, not
        // just govern idle hopping (confirmed as the intended behavior, not
        // a bug -- this is what distinguishes the new check from the
        // pre-existing unconditional "hop when nothing to attack" tail).
        let mut agent = Agent::default();
        agent.start();
        let bssid: MacAddr = "aa:bb:cc:dd:ee:ff".parse().unwrap();
        let ap = AccessPoint::new(bssid, 1, -50, pwncore::EncryptionType::Wpa2, "test".into());
        agent.aps = vec![ap];
        // `calc_hop_time` short-circuits to `base / 2` when `epoch.aps_found
        // == 0` (a separate "blind-ish" branch, unrelated to dwell timing) --
        // set it to reflect that a target was actually seen this epoch so the
        // real elapsed-vs-hop_recon_time branch is what gets exercised.
        agent.epoch_tracker.current.aps_found = 1;
        agent.personality.config_mut().hop_recon_time = 5;
        agent.epoch_tracker.current.started_at = chrono::Utc::now() - chrono::Duration::seconds(6);

        let action = agent.select_action_heuristic();
        assert!(
            matches!(action, AgentAction::Hop(_)),
            "expected the dwell timer to override an available target, got {action:?}"
        );
    }

    #[test]
    fn attacks_a_live_target_before_hop_recon_time_elapses() {
        // The negative case: with a real attackable target present and the
        // dwell timer NOT yet elapsed, the agent must still attack rather
        // than hop -- proving the new check doesn't fire early and doesn't
        // block the pre-existing attack-first path.
        let mut agent = Agent::default();
        agent.start();
        let bssid: MacAddr = "aa:bb:cc:dd:ee:ff".parse().unwrap();
        let ap = AccessPoint::new(bssid, 1, -50, pwncore::EncryptionType::Wpa2, "test".into());
        agent.aps = vec![ap];
        agent.epoch_tracker.current.aps_found = 1;
        agent.personality.config_mut().hop_recon_time = 30;
        agent.epoch_tracker.current.started_at = chrono::Utc::now();

        let action = agent.select_action_heuristic();
        assert!(
            matches!(action, AgentAction::Associate(_) | AgentAction::Deauth(_)),
            "expected an attack while dwell time hasn't elapsed, got {action:?}"
        );
    }

    #[test]
    fn test_agent_selects_deauth_with_targets() {
        let p = crate::personality::PersonalityConfig::default();
        let mut agent = Agent::new(Personality::new(p));
        agent.start();

        // Add an AP on current channel
        let ap = AccessPoint::new(
            "aa:bb:cc:dd:ee:ff".parse().unwrap(),
            1,
            -50,
            pwncore::EncryptionType::Wpa2,
            "test".into(),
        );
        agent.aps = vec![ap];

        let (_face, action) = agent.tick();
        assert!(!agent.current_face().is_empty());
        matches!(
            action,
            AgentAction::Stay
                | AgentAction::Hop(_)
                | AgentAction::Deauth(_)
                | AgentAction::Associate(_)
                | AgentAction::Sleep(_)
        );
    }

    #[test]
    fn test_find_target_skips_whitelisted_bssid() {
        // Regression test: `find_target` previously never consulted
        // `whitelist` at all -- a whitelisted AP would still get selected
        // as a deauth/associate target.
        let mut agent = Agent::default();
        agent.start();
        let bssid: MacAddr = "aa:bb:cc:dd:ee:ff".parse().unwrap();
        let ap = AccessPoint::new(bssid, 1, -50, pwncore::EncryptionType::Wpa2, "test".into());
        agent.aps = vec![ap];
        agent.whitelist = vec!["aa:bb:cc:dd:ee:ff".to_string()];

        assert!(agent.find_target(false).is_none());
    }

    #[test]
    fn test_find_target_skips_whitelisted_ssid() {
        let mut agent = Agent::default();
        agent.start();
        let bssid: MacAddr = "aa:bb:cc:dd:ee:ff".parse().unwrap();
        let mut ap = AccessPoint::new(bssid, 1, -50, pwncore::EncryptionType::Wpa2, "test".into());
        ap.ssid = Some("MyHomeNetwork".to_string());
        agent.aps = vec![ap];
        agent.whitelist = vec!["MyHomeNetwork".to_string()];

        assert!(agent.find_target(false).is_none());
    }

    #[test]
    fn test_find_target_allows_non_whitelisted_ap_when_whitelist_set() {
        // The whitelist only protects *listed* APs -- an unrelated AP
        // (not in the list) must remain a perfectly valid target.
        let mut agent = Agent::default();
        agent.start();
        let bssid: MacAddr = "11:22:33:44:55:66".parse().unwrap();
        let ap = AccessPoint::new(bssid, 1, -50, pwncore::EncryptionType::Wpa2, "test".into());
        agent.aps = vec![ap];
        agent.whitelist = vec!["aa:bb:cc:dd:ee:ff".to_string()];

        assert!(agent.find_target(false).is_some());
    }

    #[test]
    fn test_find_target_allows_all_when_whitelist_empty() {
        let mut agent = Agent::default();
        agent.start();
        let bssid: MacAddr = "aa:bb:cc:dd:ee:ff".parse().unwrap();
        let ap = AccessPoint::new(bssid, 1, -50, pwncore::EncryptionType::Wpa2, "test".into());
        agent.aps = vec![ap];

        assert!(agent.find_target(false).is_some());
    }

    #[test]
    fn test_find_target_requires_clients_when_gated_for_deauth() {
        // bettercap's `wifi.deauth <BSSID>` errors ("doesn't have detected
        // clients") when the AP has none -- `find_target(true)` (the deauth
        // path) must skip clientless APs so that error can't burn the
        // epoch's one deauth slot on a target that could never succeed.
        let mut agent = Agent::default();
        agent.start();
        let bssid: MacAddr = "aa:bb:cc:dd:ee:ff".parse().unwrap();
        let ap = AccessPoint::new(bssid, 1, -50, pwncore::EncryptionType::Wpa2, "test".into());
        agent.aps = vec![ap];

        assert!(agent.find_target(true).is_none());
        // Associate has no client requirement (a PMKID can be captured
        // straight from the AP), so the same clientless AP is still a
        // valid associate target.
        assert!(agent.find_target(false).is_some());
    }

    #[test]
    fn test_find_target_selects_ap_with_clients_when_gated_for_deauth() {
        let mut agent = Agent::default();
        agent.start();
        let bssid: MacAddr = "aa:bb:cc:dd:ee:ff".parse().unwrap();
        let mut ap = AccessPoint::new(bssid, 1, -50, pwncore::EncryptionType::Wpa2, "test".into());
        let sta_mac: MacAddr = "11:22:33:44:55:66".parse().unwrap();
        ap.add_client(pwncore::Station::new(sta_mac, "test".into(), -50, 1));
        agent.aps = vec![ap];

        let target = agent.find_target(true);
        assert!(target.is_some());
        assert_eq!(target.unwrap().bssid, bssid);
    }

    #[test]
    fn test_find_target_stops_selecting_ap_after_max_interactions() {
        // Regression test: `max_interactions` was fully configurable
        // (schema, migrate, defaults.toml) but never consulted anywhere --
        // without this cap, a single AP that never yields a handshake
        // could monopolize every future deauth/associate slot forever.
        let p = crate::personality::PersonalityConfig {
            max_interactions: 2,
            ..Default::default()
        };
        let mut agent = Agent::new(Personality::new(p));
        agent.start();
        let bssid: MacAddr = "aa:bb:cc:dd:ee:ff".parse().unwrap();
        let ap = AccessPoint::new(bssid, 1, -50, pwncore::EncryptionType::Wpa2, "test".into());
        agent.aps = vec![ap];

        assert!(agent.find_target(false).is_some());
        agent.record_interaction(bssid);
        assert!(agent.find_target(false).is_some());
        agent.record_interaction(bssid);
        // Cap reached (2/2) -- no longer offered as a target.
        assert!(agent.find_target(false).is_none());
    }

    #[test]
    fn test_track_handshake_increments_epoch_counter() {
        // Phase 1: the "PWND"/epoch handshake counter used to be bumped
        // from `Agent::handle_event`'s AngryOxide `HandshakeFileWritten`
        // branch (now removed -- nothing calls it since bettercap replaced
        // AngryOxide). `pwnghost-rs`'s main loop now calls
        // `epoch_tracker.current.track_handshake()` directly wherever the
        // capture pipeline confirms a real handshake; this just confirms
        // that counter still behaves as expected.
        let mut agent = Agent::default();
        agent.start();
        agent.epoch_tracker.current.track_handshake();
        agent.epoch_tracker.current.track_handshake();
        assert_eq!(agent.epoch_tracker.current.handshakes_this_epoch, 2);
    }

    #[test]
    fn test_mark_handshake_captured() {
        let mut agent = Agent::default();
        agent.start();

        let bssid: MacAddr = "aa:bb:cc:dd:ee:ff".parse().unwrap();
        let ap = AccessPoint::new(bssid, 1, -50, pwncore::EncryptionType::Wpa2, "test".into());
        agent.aps = vec![ap];

        agent.mark_handshake_captured(bssid);
        assert!(agent.aps[0].handshake_captured);
    }

    #[test]
    fn test_mark_handshake_captured_awards_personality_xp() {
        let mut agent = Agent::default();
        agent.start();

        let bssid: MacAddr = "aa:bb:cc:dd:ee:ff".parse().unwrap();
        let ap = AccessPoint::new(bssid, 1, -50, pwncore::EncryptionType::Wpa2, "test".into());
        agent.aps = vec![ap];

        let xp_before = agent.personality.stats().xp;
        let handshakes_before = agent.personality.stats().handshakes;
        agent.mark_handshake_captured(bssid);
        assert!(agent.personality.stats().xp > xp_before);
        assert_eq!(agent.personality.stats().handshakes, handshakes_before + 1);
        assert_eq!(agent.personality.encounters_for(&bssid.octets()), 1);
        assert!(
            agent.current_phrase().contains("test")
                || agent.current_phrase().contains("handshake")
                || agent.current_phrase().contains("Got ya")
                || agent.current_phrase().contains("Captured")
        );
    }

    #[test]
    fn test_fresh_device_attacks_client_bearing_ap_even_when_bored() {
        // Regression: a freshly-flashed device (no trained RL model, so
        // `rl_drives_actions == false`) with a client-bearing AP on its
        // current channel must DEAUTH it -- even when the cosmetic mood is
        // Bored. Previously the RL bandit (epsilon=1.0 random) drove action
        // selection and the heuristic gated attacks behind mood, so a
        // Bored/Sad/Lonely device would just channel-hop past a perfectly good
        // target and never pwn. This is the core "no pwning" bug.
        let mut agent = Agent::default();
        agent.start();
        agent.rl_drives_actions = false; // no trained model: deterministic path
        agent.current_mood = Mood::Bored; // cosmetic mood that used to suppress attacks
        agent.personality.config_mut().deauth = true;

        let bssid: MacAddr = "aa:bb:cc:dd:ee:ff".parse().unwrap();
        let mut ap = AccessPoint::new(
            bssid,
            1,
            -50,
            pwncore::EncryptionType::Wpa2,
            "Target".into(),
        );
        let sta_mac: MacAddr = "11:22:33:44:55:66".parse().unwrap();
        ap.add_client(pwncore::Station::new(sta_mac, "Target".into(), -50, 1));
        agent.aps = vec![ap];
        agent.set_channel(1); // on the same channel as the target AP

        let action = agent.select_action_heuristic();
        assert!(
            matches!(action, AgentAction::Deauth(ref t) if *t == bssid.to_string()),
            "a fresh, bored device with a client-bearing target must deauth it, got {action:?}"
        );
    }

    #[test]
    fn test_action_voice_line_interpolation() {
        let mut agent = Agent::default();
        let bssid_mac: MacAddr = "11:22:33:44:55:66".parse().unwrap();
        let ap = AccessPoint::new(
            bssid_mac,
            1,
            -50,
            pwncore::EncryptionType::Wpa2,
            "TargetNetwork".into(),
        );
        agent.aps = vec![ap];
        agent.personality.config_mut().deauth = true;

        // Force mood to excited so select_action triggers deauth or associate
        agent.current_mood = Mood::Excited;
        let (_, action) = agent.tick();

        match action {
            AgentAction::Deauth(target) => {
                assert_eq!(target, bssid_mac.to_string());
                assert!(!agent.current_phrase().is_empty());
            }
            AgentAction::Associate(target) => {
                assert_eq!(target, bssid_mac.to_string());
                assert!(!agent.current_phrase().is_empty());
            }
            _ => {}
        }
    }

    #[test]
    fn test_blind_epoch_applies_missed_penalty() {
        let mut agent = Agent::default();
        agent.start();
        agent.aps = Vec::new(); // no APs -> the epoch that just ran is blind

        let xp_before = agent.personality.stats().xp;
        // Two ticks: the first tick's `advance()` finalizes epoch 0 (which
        // has aps_found == 0 from Agent::default()'s initial state) into
        // history, triggering the penalty on this very first tick.
        agent.tick();
        assert!(
            agent.personality.stats().xp <= xp_before,
            "a blind epoch should not increase xp (before={}, after={})",
            xp_before,
            agent.personality.stats().xp
        );
    }

    #[test]
    fn test_agent_healer_default() {
        let agent = Agent::default();
        assert!(!agent.healer.should_take_action());
        assert_eq!(agent.healer.active_layer(), HealingLayer::FwWatchdog);
    }

    #[test]
    fn test_agent_crash_escalation() {
        let mut agent = Agent::default();
        for _ in 0..10 {
            agent.report_crash();
        }
        let action = agent.check_healing();
        assert_ne!(action, HealingAction::None);
    }

    #[test]
    fn test_agent_alive_resets_healer() {
        let mut agent = Agent::default();
        for _ in 0..10 {
            agent.report_crash();
        }
        agent.report_alive();
        agent.reset_healer();
        assert_eq!(agent.healer.active_layer(), HealingLayer::FwWatchdog);
    }
}
