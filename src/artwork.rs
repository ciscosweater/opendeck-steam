use crate::steam::{SteamGame, SteamPaths};
use anyhow::{Context, Result};
use base64::{Engine as _, engine::general_purpose};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

const BUTTON_ART_SIZE: u32 = 144;
const GENERATED_CACHE_VERSION: &str = "v2";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtworkMode {
    Auto,
    SteamOnly,
    SgdbPreferred,
    SgdbOnly,
}

impl ArtworkMode {
    pub fn parse(value: Option<&str>) -> Self {
        match value.map(str::trim) {
            Some("steam_only") => Self::SteamOnly,
            Some("sgdb_preferred") => Self::SgdbPreferred,
            Some("sgdb_only") => Self::SgdbOnly,
            _ => Self::Auto,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ResolvedArtwork {
    pub action_image: Option<String>,
    pub preview_image: Option<String>,
}

pub async fn resolve_artwork(
    game: &SteamGame,
    paths: &SteamPaths,
    mode: ArtworkMode,
    sgdb_api_key: Option<&str>,
) -> Result<ResolvedArtwork> {
    let generated_dir = ensure_generated_dir()?;
    log::info!(
        "Resolving artwork for app {} with mode {:?}",
        game.app_id,
        mode
    );

    let resolved = match mode {
        ArtworkMode::SgdbOnly => {
            fetch_and_cache_sgdb_art(game, &generated_dir, sgdb_api_key).await?
        }
        ArtworkMode::SgdbPreferred => {
            if let Some(resolved) =
                fetch_and_cache_sgdb_art(game, &generated_dir, sgdb_api_key).await?
            {
                Some(resolved)
            } else if let Some(resolved) = cache_local_grid_asset(game, paths, &generated_dir)? {
                Some(resolved)
            } else {
                fetch_and_cache_steam_art(game, &generated_dir).await?
            }
        }
        ArtworkMode::SteamOnly => {
            if let Some(resolved) = cache_local_grid_asset(game, paths, &generated_dir)? {
                Some(resolved)
            } else {
                fetch_and_cache_steam_art(game, &generated_dir).await?
            }
        }
        ArtworkMode::Auto => {
            if let Some(resolved) =
                fetch_and_cache_sgdb_art(game, &generated_dir, sgdb_api_key).await?
            {
                Some(resolved)
            } else if let Some(resolved) = cache_local_grid_asset(game, paths, &generated_dir)? {
                Some(resolved)
            } else {
                fetch_and_cache_steam_art(game, &generated_dir).await?
            }
        }
    };

    Ok(resolved.unwrap_or(ResolvedArtwork {
        action_image: None,
        preview_image: None,
    }))
}

fn http_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(1))
            .timeout(Duration::from_secs(3))
            .build()
            .expect("failed to build shared artwork HTTP client")
    })
}

fn ensure_generated_dir() -> Result<PathBuf> {
    let exe_path = std::env::current_exe().context("current_exe failed")?;
    let dir = exe_path
        .parent()
        .context("plugin executable has no parent directory")?
        .join("actions/generated");
    fs::create_dir_all(&dir).with_context(|| format!("Failed to create {}", dir.display()))?;
    Ok(dir)
}

fn cache_local_grid_asset(
    game: &SteamGame,
    paths: &SteamPaths,
    generated_dir: &Path,
) -> Result<Option<ResolvedArtwork>> {
    let Some(grid_dir) = &paths.grid_dir else {
        return Ok(None);
    };

    for icon in [
        grid_dir.join(format!("{}_icon.png", game.app_id)),
        grid_dir.join(format!("{}_icon.jpg", game.app_id)),
    ] {
        if icon.exists() {
            log::info!(
                "Using local Steam icon artwork for app {} from {}",
                game.app_id,
                icon.display()
            );
            let image_data =
                cache_asset_data_url(&icon, generated_dir, "steam_local_icon", &game.app_id)?;
            return Ok(Some(resolved_square_art(image_data)));
        }
    }

    let hero = ["png", "jpg"]
        .into_iter()
        .map(|ext| grid_dir.join(format!("{}_hero.{}", game.app_id, ext)))
        .find(|path| path.exists());
    let logo = ["png", "jpg"]
        .into_iter()
        .map(|ext| grid_dir.join(format!("{}_logo.{}", game.app_id, ext)))
        .find(|path| path.exists());

    if let Some(hero) = hero {
        log::info!(
            "Composing hero/logo Steam grid artwork for app {} from {}",
            game.app_id,
            hero.display()
        );
        let composed = compose_hero_logo_asset(game, generated_dir, &hero, logo.as_deref())?;
        let image_data = file_to_data_url(&composed)?;
        return Ok(Some(resolved_square_art(image_data)));
    }

    for capsule in [
        grid_dir.join(format!("{}.png", game.app_id)),
        grid_dir.join(format!("{}.jpg", game.app_id)),
    ] {
        if capsule.exists() {
            log::info!(
                "Using local Steam capsule artwork for app {} from {}",
                game.app_id,
                capsule.display()
            );
            let image_data =
                cache_asset_data_url(&capsule, generated_dir, "steam_local_capsule", &game.app_id)?;
            return Ok(Some(resolved_cropped_art(image_data)));
        }
    }

    Ok(None)
}

async fn fetch_and_cache_steam_art(
    game: &SteamGame,
    generated_dir: &Path,
) -> Result<Option<ResolvedArtwork>> {
    let client = http_client();
    let candidates = [
        (
            "library",
            format!(
                "https://cdn.cloudflare.steamstatic.com/steam/apps/{}/library_600x900_2x.jpg",
                game.app_id
            ),
            "jpg",
        ),
        (
            "header",
            format!(
                "https://cdn.cloudflare.steamstatic.com/steam/apps/{}/header.jpg",
                game.app_id
            ),
            "jpg",
        ),
    ];

    for (label, url, extension) in candidates {
        let target = generated_dir.join(format!(
            "steam_remote_{}_{}_{}.{}",
            label, GENERATED_CACHE_VERSION, game.app_id, extension
        ));
        if target.exists() {
            log::info!(
                "Using cached Steam CDN artwork for app {} from {}",
                game.app_id,
                target.display()
            );
            let image_data = file_to_data_url(&target)?;
            return Ok(Some(resolved_cropped_art(image_data)));
        }

        if download_to_file(client, &url, &target).await? {
            log::info!(
                "Downloaded Steam CDN artwork for app {} from {}",
                game.app_id,
                url
            );
            let image_data = file_to_data_url(&target)?;
            return Ok(Some(resolved_cropped_art(image_data)));
        }
    }

    Ok(None)
}

async fn fetch_and_cache_sgdb_art(
    game: &SteamGame,
    generated_dir: &Path,
    sgdb_api_key: Option<&str>,
) -> Result<Option<ResolvedArtwork>> {
    let api_key = match sgdb_api_key
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(api_key) => api_key,
        None => return Ok(None),
    };

    if let Some(icon_art) = cached_sgdb_square_art(game, generated_dir)? {
        return Ok(Some(icon_art));
    }
    if let Some(grid_art) = cached_sgdb_grid_art(game, generated_dir)? {
        return Ok(Some(grid_art));
    }

    let client = http_client();
    let game_lookup = client
        .get(format!(
            "https://www.steamgriddb.com/api/v2/games/steam/{}",
            game.app_id
        ))
        .bearer_auth(api_key)
        .send()
        .await?;

    if !game_lookup.status().is_success() {
        return Ok(None);
    }

    let body: Value = game_lookup.json().await?;
    let sgdb_id = body
        .get("data")
        .and_then(|value| value.get("id"))
        .and_then(Value::as_u64);
    let Some(sgdb_id) = sgdb_id else {
        return Ok(None);
    };

    if let Some(icon_art) =
        fetch_and_cache_sgdb_square_art(game, generated_dir, client, api_key, sgdb_id).await?
    {
        return Ok(Some(icon_art));
    }

    fetch_and_cache_sgdb_grid_art(game, generated_dir, client, api_key, sgdb_id).await
}

async fn download_to_file(client: &reqwest::Client, url: &str, target: &Path) -> Result<bool> {
    let response = match client.get(url).send().await {
        Ok(response) => response,
        Err(error) => {
            log::warn!("Failed to download artwork {}: {}", url, error);
            return Ok(false);
        }
    };

    if !response.status().is_success() {
        return Ok(false);
    }

    let bytes = response.bytes().await?;
    fs::write(target, &bytes)
        .with_context(|| format!("Failed to write downloaded artwork to {}", target.display()))?;
    Ok(true)
}

fn file_to_data_url(path: &Path) -> Result<String> {
    let bytes = fs::read(path)
        .with_context(|| format!("Failed to read artwork from {}", path.display()))?;
    let mime = match path.extension().and_then(|value| value.to_str()) {
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("svg") => "image/svg+xml",
        _ => "image/png",
    };
    Ok(format!(
        "data:{};base64,{}",
        mime,
        general_purpose::STANDARD.encode(bytes)
    ))
}

fn cache_asset_data_url(
    source: &Path,
    generated_dir: &Path,
    label: &str,
    app_id: &str,
) -> Result<String> {
    let extension = source
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("png");
    let target = generated_dir.join(format!(
        "{}_{}_{}.{}",
        label, GENERATED_CACHE_VERSION, app_id, extension
    ));
    if !target.exists() {
        fs::copy(source, &target).with_context(|| {
            format!(
                "Failed to cache artwork from {} to {}",
                source.display(),
                target.display()
            )
        })?;
    }
    file_to_data_url(&target)
}

fn resolved_square_art(image_data: String) -> ResolvedArtwork {
    ResolvedArtwork {
        action_image: Some(image_data.clone()),
        preview_image: Some(image_data),
    }
}

fn resolved_cropped_art(preview_image: String) -> ResolvedArtwork {
    ResolvedArtwork {
        action_image: Some(square_button_data_url(&preview_image)),
        preview_image: Some(preview_image),
    }
}

fn square_button_data_url(image_data: &str) -> String {
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {size} {size}">
<image href="{image_data}" x="0" y="0" width="{size}" height="{size}" preserveAspectRatio="xMidYMid slice"/>
</svg>"#,
        size = BUTTON_ART_SIZE
    );
    svg_to_data_url(&svg)
}

fn svg_to_data_url(svg: &str) -> String {
    format!(
        "data:image/svg+xml;base64,{}",
        general_purpose::STANDARD.encode(svg.as_bytes())
    )
}

async fn fetch_and_cache_sgdb_square_art(
    game: &SteamGame,
    generated_dir: &Path,
    client: &reqwest::Client,
    api_key: &str,
    sgdb_id: u64,
) -> Result<Option<ResolvedArtwork>> {
    let target = sgdb_icon_cache_path(generated_dir, &game.app_id);

    let icon_lookup = client
        .get(format!(
            "https://www.steamgriddb.com/api/v2/icons/game/{sgdb_id}?types=static"
        ))
        .bearer_auth(api_key)
        .send()
        .await?;
    if !icon_lookup.status().is_success() {
        return Ok(None);
    }

    let icon_body: Value = icon_lookup.json().await?;
    let Some(image_url) = first_artwork_url(&icon_body) else {
        return Ok(None);
    };

    if download_to_file(client, image_url, &target).await? {
        log::info!(
            "Downloaded SteamGridDB icon artwork for app {} from {}",
            game.app_id,
            image_url
        );
        let image_data = file_to_data_url(&target)?;
        return Ok(Some(resolved_square_art(image_data)));
    }

    Ok(None)
}

async fn fetch_and_cache_sgdb_grid_art(
    game: &SteamGame,
    generated_dir: &Path,
    client: &reqwest::Client,
    api_key: &str,
    sgdb_id: u64,
) -> Result<Option<ResolvedArtwork>> {
    let target = sgdb_grid_cache_path(generated_dir, &game.app_id);

    let grid_lookup = client
        .get(format!(
            "https://www.steamgriddb.com/api/v2/grids/game/{sgdb_id}?dimensions=600x900&types=static"
        ))
        .bearer_auth(api_key)
        .send()
        .await?;
    if !grid_lookup.status().is_success() {
        return Ok(None);
    }

    let grid_body: Value = grid_lookup.json().await?;
    let Some(image_url) = first_artwork_url(&grid_body) else {
        return Ok(None);
    };

    if download_to_file(client, image_url, &target).await? {
        log::info!(
            "Downloaded SteamGridDB grid artwork for app {} from {}",
            game.app_id,
            image_url
        );
        let image_data = file_to_data_url(&target)?;
        return Ok(Some(resolved_cropped_art(image_data)));
    }

    Ok(None)
}

fn cached_sgdb_square_art(
    game: &SteamGame,
    generated_dir: &Path,
) -> Result<Option<ResolvedArtwork>> {
    let target = sgdb_icon_cache_path(generated_dir, &game.app_id);
    if !target.exists() {
        return Ok(None);
    }

    log::info!(
        "Using cached SteamGridDB icon artwork for app {} from {}",
        game.app_id,
        target.display()
    );
    let image_data = file_to_data_url(&target)?;
    Ok(Some(resolved_square_art(image_data)))
}

fn cached_sgdb_grid_art(game: &SteamGame, generated_dir: &Path) -> Result<Option<ResolvedArtwork>> {
    let target = sgdb_grid_cache_path(generated_dir, &game.app_id);
    if !target.exists() {
        return Ok(None);
    }

    log::info!(
        "Using cached SteamGridDB grid artwork for app {} from {}",
        game.app_id,
        target.display()
    );
    let image_data = file_to_data_url(&target)?;
    Ok(Some(resolved_cropped_art(image_data)))
}

fn sgdb_icon_cache_path(generated_dir: &Path, app_id: &str) -> PathBuf {
    generated_dir.join(format!(
        "sgdb_icon_{}_{}.png",
        GENERATED_CACHE_VERSION, app_id
    ))
}

fn sgdb_grid_cache_path(generated_dir: &Path, app_id: &str) -> PathBuf {
    generated_dir.join(format!(
        "sgdb_grid_{}_{}.png",
        GENERATED_CACHE_VERSION, app_id
    ))
}

fn first_artwork_url(body: &Value) -> Option<&str> {
    body.get("data")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .and_then(|item| item.get("url"))
        .and_then(Value::as_str)
}

fn compose_hero_logo_asset(
    game: &SteamGame,
    generated_dir: &Path,
    hero_path: &Path,
    logo_path: Option<&Path>,
) -> Result<PathBuf> {
    let target = generated_dir.join(format!(
        "steam_composed_{}_{}.svg",
        GENERATED_CACHE_VERSION, game.app_id
    ));
    if target.exists() {
        return Ok(target);
    }

    let hero_data = file_to_data_url(hero_path)?;
    let logo_image = match logo_path {
        Some(path) => {
            let logo_data = file_to_data_url(path)?;
            format!(
                r#"<image href="{logo_data}" x="18" y="82" width="108" height="34" preserveAspectRatio="xMidYMid meet"/>"#
            )
        }
        None => String::new(),
    };

    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {size} {size}">
<defs>
  <linearGradient id="shade" x1="0%" y1="0%" x2="0%" y2="100%">
    <stop offset="0%" stop-color="rgba(0,0,0,0)" />
    <stop offset="100%" stop-color="rgba(0,0,0,0.7)" />
  </linearGradient>
</defs>
<image href="{hero_data}" x="0" y="0" width="{size}" height="{size}" preserveAspectRatio="xMidYMid slice"/>
<rect x="0" y="0" width="{size}" height="{size}" rx="18" fill="url(#shade)"/>
<rect x="4" y="4" width="136" height="136" rx="20" fill="none" stroke="#e5f0ff" stroke-width="4"/>
{logo_image}
</svg>"##,
        size = BUTTON_ART_SIZE
    );

    fs::write(&target, svg)
        .with_context(|| format!("Failed to write composed artwork to {}", target.display()))?;
    Ok(target)
}

pub fn running_overlay_data_url(preview_image: &str) -> String {
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {size} {size}">
<image href="{preview_image}" x="0" y="0" width="{size}" height="{size}" preserveAspectRatio="xMidYMid slice"/>
<rect x="4" y="4" width="136" height="136" rx="20" fill="none" stroke="#7ef2a0" stroke-width="6"/>
<circle cx="112" cy="32" r="12" fill="#7ef2a0"/>
<path d="M109 32l3 3 6-7" fill="none" stroke="#0f1f30" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"/>
</svg>"##,
        size = BUTTON_ART_SIZE
    );
    svg_to_data_url(&svg)
}

#[cfg(test)]
mod tests {
    use super::{
        GENERATED_CACHE_VERSION, cache_local_grid_asset, download_to_file, file_to_data_url,
        http_client, square_button_data_url,
    };
    use crate::steam::{SteamGame, SteamPaths};
    use base64::Engine as _;
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_file_path(extension: &str) -> std::path::PathBuf {
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock before unix epoch")
            .as_nanos();
        std::env::temp_dir().join(format!("oasteam_artwork_test_{suffix}.{extension}"))
    }

    fn temp_dir_path() -> PathBuf {
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock before unix epoch")
            .as_nanos();
        std::env::temp_dir().join(format!("oasteam_artwork_dir_{suffix}"))
    }

    fn write_fixture(path: &PathBuf, bytes: &[u8]) {
        fs::write(path, bytes).expect("write fixture");
    }

    fn decode_svg_payload(data_url: &str) -> String {
        let encoded = data_url
            .strip_prefix("data:image/svg+xml;base64,")
            .expect("svg data url");
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .expect("decode svg data url");
        String::from_utf8(bytes).expect("utf8 svg")
    }

    fn sample_game() -> SteamGame {
        SteamGame {
            app_id: "123".to_string(),
            name: "Sample".to_string(),
            library_path: String::new(),
            install_dir: String::new(),
            install_path: String::new(),
            last_played: 0,
            size_on_disk: 0,
            preview_url: String::new(),
        }
    }

    #[test]
    fn file_to_data_url_uses_png_mime() {
        let path = temp_file_path("png");
        fs::write(&path, b"png-bytes").expect("write png fixture");
        let data_url = file_to_data_url(&path).expect("png data url");
        assert!(data_url.starts_with("data:image/png;base64,"));
        let _ = fs::remove_file(path);
    }

    #[test]
    fn file_to_data_url_uses_jpeg_mime() {
        let path = temp_file_path("jpg");
        fs::write(&path, b"jpeg-bytes").expect("write jpg fixture");
        let data_url = file_to_data_url(&path).expect("jpg data url");
        assert!(data_url.starts_with("data:image/jpeg;base64,"));
        let _ = fs::remove_file(path);
    }

    #[test]
    fn file_to_data_url_uses_svg_mime() {
        let path = temp_file_path("svg");
        fs::write(&path, b"<svg/>").expect("write svg fixture");
        let data_url = file_to_data_url(&path).expect("svg data url");
        assert!(data_url.starts_with("data:image/svg+xml;base64,"));
        let _ = fs::remove_file(path);
    }

    #[test]
    fn square_button_data_url_wraps_image_in_square_svg() {
        let data_url = square_button_data_url("data:image/png;base64,cG5n");
        let svg = decode_svg_payload(&data_url);

        assert!(svg.contains(r#"viewBox="0 0 144 144""#));
        assert!(svg.contains(r#"preserveAspectRatio="xMidYMid slice""#));
        assert!(svg.contains(r#"href="data:image/png;base64,cG5n""#));
    }

    #[test]
    fn cache_local_grid_asset_prefers_icon_over_capsule() {
        let grid_dir = temp_dir_path();
        let generated_dir = temp_dir_path();
        fs::create_dir_all(&grid_dir).expect("create grid dir");
        fs::create_dir_all(&generated_dir).expect("create generated dir");

        let icon = grid_dir.join("123_icon.png");
        let capsule = grid_dir.join("123.png");
        write_fixture(&icon, b"icon");
        write_fixture(&capsule, b"capsule");

        let paths = SteamPaths {
            root: PathBuf::new(),
            active_account_id: None,
            grid_dir: Some(grid_dir.clone()),
        };
        let resolved =
            cache_local_grid_asset(&sample_game(), &paths, &generated_dir).expect("resolve art");
        let resolved = resolved.expect("icon art");

        assert_eq!(
            resolved.preview_image.expect("preview"),
            file_to_data_url(&icon).expect("icon data")
        );
        assert!(
            resolved
                .action_image
                .expect("action")
                .starts_with("data:image/png;base64,")
        );

        let _ = fs::remove_dir_all(grid_dir);
        let _ = fs::remove_dir_all(generated_dir);
    }

    #[test]
    fn cache_local_grid_asset_prefers_hero_composition_over_capsule() {
        let grid_dir = temp_dir_path();
        let generated_dir = temp_dir_path();
        fs::create_dir_all(&grid_dir).expect("create grid dir");
        fs::create_dir_all(&generated_dir).expect("create generated dir");

        let hero = grid_dir.join("123_hero.png");
        let logo = grid_dir.join("123_logo.png");
        let capsule = grid_dir.join("123.png");
        write_fixture(&hero, b"hero");
        write_fixture(&logo, b"logo");
        write_fixture(&capsule, b"capsule");

        let paths = SteamPaths {
            root: PathBuf::new(),
            active_account_id: None,
            grid_dir: Some(grid_dir.clone()),
        };
        let resolved =
            cache_local_grid_asset(&sample_game(), &paths, &generated_dir).expect("resolve art");
        let resolved = resolved.expect("hero art");

        let preview = resolved.preview_image.expect("preview");
        assert!(preview.starts_with("data:image/svg+xml;base64,"));
        assert_ne!(preview, file_to_data_url(&capsule).expect("capsule data"));

        let cached = generated_dir.join(format!(
            "steam_composed_{}_123.svg",
            GENERATED_CACHE_VERSION
        ));
        assert!(cached.exists());

        let _ = fs::remove_dir_all(grid_dir);
        let _ = fs::remove_dir_all(generated_dir);
    }

    #[test]
    fn cache_local_grid_asset_ignores_logo_only() {
        let grid_dir = temp_dir_path();
        let generated_dir = temp_dir_path();
        fs::create_dir_all(&grid_dir).expect("create grid dir");
        fs::create_dir_all(&generated_dir).expect("create generated dir");

        let logo = grid_dir.join("123_logo.png");
        write_fixture(&logo, b"logo");

        let paths = SteamPaths {
            root: PathBuf::new(),
            active_account_id: None,
            grid_dir: Some(grid_dir.clone()),
        };
        let resolved =
            cache_local_grid_asset(&sample_game(), &paths, &generated_dir).expect("resolve art");

        assert!(resolved.is_none());

        let _ = fs::remove_dir_all(grid_dir);
        let _ = fs::remove_dir_all(generated_dir);
    }

    #[test]
    fn shared_http_client_is_reused() {
        let first = http_client() as *const _;
        let second = http_client() as *const _;
        assert_eq!(first, second);
    }

    #[tokio::test]
    async fn download_to_file_returns_false_on_request_error() {
        let target = temp_file_path("png");
        let downloaded = download_to_file(http_client(), "http://127.0.0.1:9/unreachable", &target)
            .await
            .expect("download result");

        assert!(!downloaded);
        assert!(!target.exists());
    }
}
