mod artwork;
mod state;
mod steam;

use crate::artwork::{ArtworkMode, resolve_artwork, running_overlay_data_url};
use crate::state::RunningGameTracker;
use crate::steam::{SteamCatalog, SteamGame, load_catalog};

use anyhow::Result;
use openaction::{
    Action, ActionUuid, Instance, OpenActionResult, async_trait, get_global_settings, get_instance,
    global_events, register_action, run,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use simplelog::{
    ColorChoice, CombinedLogger, Config, LevelFilter, SharedLogger, TermLogger, TerminalMode,
    WriteLogger,
};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::path::PathBuf;
use std::sync::OnceLock;
use tokio::sync::RwLock;
use tokio::time::{Duration, sleep};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct PluginGlobalSettings {
    steam_root_override: String,
    steam_user_id_override: String,
    sgdb_api_key: String,
}

#[derive(Debug, Clone, Default)]
struct SteamGameActionSettings {
    app_id: String,
    name: String,
    library_path: String,
    install_dir: String,
    title_mode: String,
    custom_title: String,
    artwork_mode: String,
}

#[derive(Debug, Deserialize)]
struct PluginPayload {
    action: Option<String>,
    app_id: Option<String>,
    name: Option<String>,
    library_path: Option<String>,
    install_dir: Option<String>,
    title_mode: Option<String>,
    custom_title: Option<String>,
    artwork_mode: Option<String>,
}

#[derive(Clone)]
struct TrackedInstance {
    instance_id: String,
    settings: SteamGameActionSettings,
}

fn global_settings_store() -> &'static RwLock<PluginGlobalSettings> {
    static STORE: OnceLock<RwLock<PluginGlobalSettings>> = OnceLock::new();
    STORE.get_or_init(|| RwLock::new(PluginGlobalSettings::default()))
}

fn catalog_store() -> &'static RwLock<Option<SteamCatalog>> {
    static STORE: OnceLock<RwLock<Option<SteamCatalog>>> = OnceLock::new();
    STORE.get_or_init(|| RwLock::new(None))
}

fn tracked_instances() -> &'static RwLock<HashMap<String, TrackedInstance>> {
    static STORE: OnceLock<RwLock<HashMap<String, TrackedInstance>>> = OnceLock::new();
    STORE.get_or_init(|| RwLock::new(HashMap::new()))
}

fn running_tracker() -> &'static RwLock<RunningGameTracker> {
    static STORE: OnceLock<RwLock<RunningGameTracker>> = OnceLock::new();
    STORE.get_or_init(|| RwLock::new(RunningGameTracker::default()))
}

struct GlobalEventHandler;
#[async_trait]
impl global_events::GlobalEventHandler for GlobalEventHandler {
    async fn plugin_ready(&self) -> OpenActionResult<()> {
        get_global_settings().await
    }

    async fn did_receive_global_settings(
        &self,
        event: global_events::DidReceiveGlobalSettingsEvent,
    ) -> OpenActionResult<()> {
        let settings: PluginGlobalSettings =
            serde_json::from_value(event.payload.settings).unwrap_or_default();
        *global_settings_store().write().await = settings;
        let _ = refresh_catalog(true).await;
        refresh_all_instances().await;
        Ok(())
    }
}

pub struct SteamGameAction;
#[async_trait]
impl Action for SteamGameAction {
    const UUID: ActionUuid = "dev.gustavof.oasteam.game";
    type Settings = HashMap<String, String>;

    async fn will_appear(
        &self,
        instance: &Instance,
        settings: &Self::Settings,
    ) -> OpenActionResult<()> {
        remember_instance(instance, settings).await;
        update_button(instance, &SteamGameActionSettings::from_map(settings)).await
    }

    async fn will_disappear(
        &self,
        instance: &Instance,
        _settings: &Self::Settings,
    ) -> OpenActionResult<()> {
        tracked_instances()
            .write()
            .await
            .remove(&instance.instance_id);
        Ok(())
    }

    async fn did_receive_settings(
        &self,
        instance: &Instance,
        settings: &Self::Settings,
    ) -> OpenActionResult<()> {
        remember_instance(instance, settings).await;
        update_button(instance, &SteamGameActionSettings::from_map(settings)).await
    }

    async fn property_inspector_did_appear(
        &self,
        instance: &Instance,
        _settings: &Self::Settings,
    ) -> OpenActionResult<()> {
        send_catalog(instance, false).await
    }

    async fn key_up(&self, instance: &Instance, settings: &Self::Settings) -> OpenActionResult<()> {
        let settings = SteamGameActionSettings::from_map(settings);
        if settings.app_id.trim().is_empty() {
            instance.show_alert().await?;
            return Ok(());
        }

        if let Err(error) = launch_game(&settings.app_id).await {
            log::error!("Failed to launch game {}: {}", settings.app_id, error);
            instance.show_alert().await?;
            return Ok(());
        }

        update_button(instance, &settings).await
    }

    async fn send_to_plugin(
        &self,
        instance: &Instance,
        settings: &Self::Settings,
        payload: &Value,
    ) -> OpenActionResult<()> {
        let payload: PluginPayload = match serde_json::from_value(payload.clone()) {
            Ok(payload) => payload,
            Err(error) => {
                log::error!("Failed to parse PI payload: {}", error);
                return Ok(());
            }
        };

        match payload.action.as_deref() {
            Some("list_games") => return send_catalog(instance, false).await,
            Some("refresh_library") => return send_catalog(instance, true).await,
            Some("resolve_preview") => {
                let mut effective_settings = SteamGameActionSettings::from_map(settings);
                effective_settings.apply_payload(&payload);
                let app_id = if let Some(app_id) = payload.app_id.as_deref() {
                    app_id.to_string()
                } else {
                    effective_settings.app_id.clone()
                };
                return send_preview(instance, &app_id, &effective_settings).await;
            }
            _ => {}
        }

        let mut merged = SteamGameActionSettings::from_map(settings);
        merged.apply_payload(&payload);

        instance.set_settings(&merged.to_map()).await?;
        remember_instance(instance, &merged.to_map()).await;
        update_button(instance, &merged).await
    }
}

impl SteamGameActionSettings {
    fn from_map(settings: &HashMap<String, String>) -> Self {
        Self {
            app_id: settings.get("app_id").cloned().unwrap_or_default(),
            name: settings.get("name").cloned().unwrap_or_default(),
            library_path: settings.get("library_path").cloned().unwrap_or_default(),
            install_dir: settings.get("install_dir").cloned().unwrap_or_default(),
            title_mode: settings
                .get("title_mode")
                .cloned()
                .unwrap_or_else(|| "game_name".to_string()),
            custom_title: settings.get("custom_title").cloned().unwrap_or_default(),
            artwork_mode: settings
                .get("artwork_mode")
                .cloned()
                .unwrap_or_else(|| "auto".to_string()),
        }
    }

    fn to_map(&self) -> HashMap<String, String> {
        let mut map = HashMap::new();
        map.insert("app_id".to_string(), self.app_id.clone());
        map.insert("name".to_string(), self.name.clone());
        map.insert("library_path".to_string(), self.library_path.clone());
        map.insert("install_dir".to_string(), self.install_dir.clone());
        map.insert("title_mode".to_string(), self.title_mode.clone());
        map.insert("custom_title".to_string(), self.custom_title.clone());
        map.insert("artwork_mode".to_string(), self.artwork_mode.clone());
        map
    }

    fn apply_payload(&mut self, payload: &PluginPayload) {
        if let Some(value) = &payload.app_id {
            self.app_id = value.clone();
        }
        if let Some(value) = &payload.name {
            self.name = value.clone();
        }
        if let Some(value) = &payload.library_path {
            self.library_path = value.clone();
        }
        if let Some(value) = &payload.install_dir {
            self.install_dir = value.clone();
        }
        if let Some(value) = &payload.title_mode {
            self.title_mode = value.clone();
        }
        if let Some(value) = &payload.custom_title {
            self.custom_title = value.clone();
        }
        if let Some(value) = &payload.artwork_mode {
            self.artwork_mode = value.clone();
        }
    }
}

#[tokio::main]
async fn main() -> OpenActionResult<()> {
    if let Err(error) = init_logger() {
        eprintln!("Logger initialization failed: {}", error);
    }

    global_events::set_global_event_handler(&GlobalEventHandler);
    register_action(SteamGameAction).await;
    let _ = refresh_catalog(true).await;
    tokio::spawn(async { monitor_loop().await });

    run(std::env::args().collect()).await
}

fn init_logger() -> Result<()> {
    let mut loggers: Vec<Box<dyn SharedLogger>> = vec![TermLogger::new(
        LevelFilter::Info,
        Config::default(),
        TerminalMode::Stdout,
        ColorChoice::Never,
    )];

    match plugin_log_path() {
        Ok(log_path) => {
            if let Some(parent) = log_path.parent() {
                fs::create_dir_all(parent)?;
            }
            let file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&log_path)?;
            loggers.push(WriteLogger::new(LevelFilter::Info, Config::default(), file));
        }
        Err(error) => eprintln!("Plugin log path resolution failed: {}", error),
    }

    CombinedLogger::init(loggers)?;
    Ok(())
}

fn plugin_log_path() -> Result<PathBuf> {
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
        .ok_or_else(|| anyhow::anyhow!("Neither XDG_DATA_HOME nor HOME is set"))?;
    Ok(data_home
        .join("opendeck")
        .join("logs")
        .join("plugins")
        .join("dev.gustavof.oasteam.sdPlugin.log"))
}

async fn remember_instance(instance: &Instance, settings: &HashMap<String, String>) {
    tracked_instances().write().await.insert(
        instance.instance_id.clone(),
        TrackedInstance {
            instance_id: instance.instance_id.clone(),
            settings: SteamGameActionSettings::from_map(settings),
        },
    );
}

async fn send_catalog(instance: &Instance, force_refresh: bool) -> OpenActionResult<()> {
    let catalog = refresh_catalog(force_refresh).await;
    let payload = match catalog {
        Ok(catalog) => json!({
            "action": "games_result",
            "games": catalog.games,
            "active_account_id": catalog.paths.active_account_id,
            "steam_root": catalog.paths.root.to_string_lossy(),
        }),
        Err(error) => json!({
            "action": "games_result",
            "games": [],
            "error": error.to_string(),
        }),
    };

    instance
        .send_to_property_inspector(&payload.to_string())
        .await
}

async fn send_preview(
    instance: &Instance,
    app_id: &str,
    settings: &SteamGameActionSettings,
) -> OpenActionResult<()> {
    let payload = match preview_for_app_id(app_id, settings).await {
        Ok(Some(preview)) => json!({
            "action": "preview_result",
            "app_id": app_id,
            "image": preview,
        }),
        Ok(None) => json!({
            "action": "preview_result",
            "app_id": app_id,
            "image": steam::official_preview_url(app_id),
        }),
        Err(error) => json!({
            "action": "preview_result",
            "app_id": app_id,
            "error": error.to_string(),
        }),
    };

    instance
        .send_to_property_inspector(&payload.to_string())
        .await
}

async fn refresh_catalog(force_refresh: bool) -> Result<SteamCatalog> {
    if !force_refresh {
        if let Some(cached) = catalog_store().read().await.clone() {
            return Ok(cached);
        }
    }

    let global = global_settings_store().read().await.clone();
    let catalog = load_catalog(
        Some(global.steam_root_override.as_str()),
        Some(global.steam_user_id_override.as_str()),
    )?;
    *catalog_store().write().await = Some(catalog.clone());
    Ok(catalog)
}

async fn update_button(
    instance: &Instance,
    settings: &SteamGameActionSettings,
) -> OpenActionResult<()> {
    if settings.app_id.trim().is_empty() {
        instance.set_state(0).await?;
        instance
            .set_image(Some("actions/steam-game".to_string()), None)
            .await?;
        instance
            .set_title(Some("Select\nGame".to_string()), None)
            .await?;
        return Ok(());
    }

    let catalog = match refresh_catalog(false).await {
        Ok(catalog) => catalog,
        Err(error) => {
            log::warn!("Could not refresh catalog while updating button: {}", error);
            instance
                .set_image(Some("actions/steam-game".to_string()), None)
                .await?;
            instance
                .set_title(Some(title_for_settings(settings, false)), None)
                .await?;
            return Ok(());
        }
    };

    let running = {
        let tracker = running_tracker().read().await;
        tracker.is_running(&settings.app_id)
    };
    instance.set_state(if running { 1 } else { 0 }).await?;

    let game = catalog
        .by_app_id
        .get(&settings.app_id)
        .cloned()
        .unwrap_or_else(|| SteamGame {
            app_id: settings.app_id.clone(),
            name: settings.name.clone(),
            library_path: settings.library_path.clone(),
            install_dir: settings.install_dir.clone(),
            install_path: String::new(),
            last_played: 0,
            size_on_disk: 0,
            preview_url: steam::official_preview_url(&settings.app_id),
        });

    let global = global_settings_store().read().await.clone();
    let artwork_mode = ArtworkMode::parse(Some(&settings.artwork_mode));
    log::info!(
        "Updating button {} for app {} with artwork mode {:?}",
        instance.instance_id,
        settings.app_id,
        artwork_mode
    );
    let resolved = match resolve_artwork(
        &game,
        &catalog.paths,
        artwork_mode,
        Some(global.sgdb_api_key.as_str()),
    )
    .await
    {
        Ok(resolved) => Some(resolved),
        Err(error) => {
            log::warn!(
                "Artwork resolution failed for app {} on instance {}: {}",
                settings.app_id,
                instance.instance_id,
                error
            );
            None
        }
    };

    let preview_image = resolved
        .as_ref()
        .and_then(|art| art.preview_image.clone())
        .unwrap_or_else(|| game.preview_url.clone());
    let artwork = if running {
        running_overlay_data_url(&preview_image)
    } else {
        resolved
            .and_then(|art| art.action_image)
            .unwrap_or_else(|| "actions/steam-game".to_string())
    };
    if artwork.starts_with("data:image/") {
        log::info!(
            "Using resolved artwork for app {} on instance {}",
            settings.app_id,
            instance.instance_id
        );
    } else {
        log::info!(
            "Falling back to bundled artwork for app {} on instance {}",
            settings.app_id,
            instance.instance_id
        );
    }

    instance.set_image(Some(artwork), None).await?;
    instance
        .set_title(Some(title_for_settings(settings, running)), None)
        .await?;
    Ok(())
}

fn title_for_settings(settings: &SteamGameActionSettings, running: bool) -> String {
    let mode = settings.title_mode.trim();
    let base = match mode {
        "hidden" => String::new(),
        "custom" => settings.custom_title.trim().to_string(),
        _ => settings.name.trim().to_string(),
    };

    if mode == "hidden" {
        String::new()
    } else if base.is_empty() {
        if running {
            "RUN".to_string()
        } else {
            String::new()
        }
    } else {
        base
    }
}

async fn launch_game(app_id: &str) -> Result<()> {
    let uri = format!("steam://rungameid/{app_id}");
    let xdg_open = tokio::process::Command::new("xdg-open")
        .arg(&uri)
        .status()
        .await;
    match xdg_open {
        Ok(status) if status.success() => return Ok(()),
        Ok(status) => log::warn!(
            "xdg-open returned non-zero status for {}: {}",
            app_id,
            status
        ),
        Err(error) => log::warn!("xdg-open failed for {}: {}", app_id, error),
    }

    let steam = tokio::process::Command::new("steam")
        .arg(&uri)
        .status()
        .await?;
    if steam.success() {
        Ok(())
    } else {
        Err(anyhow::anyhow!("Steam launch command failed"))
    }
}

async fn monitor_loop() {
    loop {
        if let Err(error) = refresh_running_games().await {
            log::warn!("Running game refresh failed: {}", error);
        }
        refresh_all_instances().await;
        sleep(Duration::from_secs(2)).await;
    }
}

async fn refresh_running_games() -> Result<()> {
    let catalog = refresh_catalog(false).await?;
    let log_path = catalog.paths.root.join("logs/gameprocess_log.txt");
    running_tracker().write().await.refresh(&log_path)
}

async fn refresh_all_instances() {
    let tracked = tracked_instances().read().await.clone();
    for (_instance_id, tracked_instance) in tracked {
        let Some(instance) = get_instance(tracked_instance.instance_id.clone()).await else {
            continue;
        };
        if let Err(error) = update_button(&instance, &tracked_instance.settings).await {
            log::warn!(
                "Failed to refresh button {}: {}",
                tracked_instance.instance_id,
                error
            );
        }
    }
}

async fn preview_for_app_id(
    app_id: &str,
    settings: &SteamGameActionSettings,
) -> Result<Option<String>> {
    if app_id.trim().is_empty() {
        return Ok(None);
    }

    let catalog = refresh_catalog(false).await?;
    let game = catalog
        .by_app_id
        .get(app_id)
        .cloned()
        .unwrap_or_else(|| SteamGame {
            app_id: app_id.to_string(),
            name: settings.name.clone(),
            library_path: settings.library_path.clone(),
            install_dir: settings.install_dir.clone(),
            install_path: String::new(),
            last_played: 0,
            size_on_disk: 0,
            preview_url: steam::official_preview_url(app_id),
        });
    let global = global_settings_store().read().await.clone();
    let resolved = resolve_artwork(
        &game,
        &catalog.paths,
        ArtworkMode::parse(Some(&settings.artwork_mode)),
        Some(global.sgdb_api_key.as_str()),
    )
    .await?;

    Ok(resolved.preview_image.or(Some(game.preview_url)))
}
