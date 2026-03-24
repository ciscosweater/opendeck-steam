use crate::steam::{SteamGame, SteamPaths};
use anyhow::{Context, Result};
use base64::{Engine as _, engine::general_purpose};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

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
            if let Some(resolved) = cache_local_grid_asset(game, paths, &generated_dir)? {
                Some(resolved)
            } else if let Some(resolved) = fetch_and_cache_steam_art(game, &generated_dir).await? {
                Some(resolved)
            } else {
                fetch_and_cache_sgdb_art(game, &generated_dir, sgdb_api_key).await?
            }
        }
    };

    Ok(resolved.unwrap_or(ResolvedArtwork {
        action_image: None,
        preview_image: None,
    }))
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

    let candidates = [
        grid_dir.join(format!("{}_icon.png", game.app_id)),
        grid_dir.join(format!("{}_icon.jpg", game.app_id)),
        grid_dir.join(format!("{}.png", game.app_id)),
        grid_dir.join(format!("{}.jpg", game.app_id)),
        grid_dir.join(format!("{}_logo.png", game.app_id)),
        grid_dir.join(format!("{}_hero.png", game.app_id)),
    ];

    for candidate in candidates {
        if candidate.exists() {
            log::info!(
                "Using local Steam grid asset for app {} from {}",
                game.app_id,
                candidate.display()
            );
            let extension = candidate
                .extension()
                .and_then(|value| value.to_str())
                .unwrap_or("png");
            let target = generated_dir.join(format!("steam_local_{}.{}", game.app_id, extension));
            if !target.exists() {
                fs::copy(&candidate, &target).with_context(|| {
                    format!(
                        "Failed to cache artwork from {} to {}",
                        candidate.display(),
                        target.display()
                    )
                })?;
            }
            let image_data = file_to_data_url(&target)?;
            return Ok(Some(ResolvedArtwork {
                action_image: Some(image_data.clone()),
                preview_image: Some(image_data),
            }));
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
        return Ok(Some(ResolvedArtwork {
            action_image: Some(image_data.clone()),
            preview_image: Some(image_data),
        }));
    }

    Ok(None)
}

async fn fetch_and_cache_steam_art(
    game: &SteamGame,
    generated_dir: &Path,
) -> Result<Option<ResolvedArtwork>> {
    let candidates = [
        (
            format!(
                "https://cdn.cloudflare.steamstatic.com/steam/apps/{}/library_600x900_2x.jpg",
                game.app_id
            ),
            "jpg",
        ),
        (
            format!(
                "https://cdn.cloudflare.steamstatic.com/steam/apps/{}/header.jpg",
                game.app_id
            ),
            "jpg",
        ),
    ];

    for (url, extension) in candidates {
        let target = generated_dir.join(format!("steam_remote_{}.{}", game.app_id, extension));
        if target.exists() {
            log::info!(
                "Using cached Steam CDN artwork for app {} from {}",
                game.app_id,
                target.display()
            );
            let image_data = file_to_data_url(&target)?;
            return Ok(Some(ResolvedArtwork {
                action_image: Some(image_data.clone()),
                preview_image: Some(image_data),
            }));
        }

        if download_to_file(&url, &target).await? {
            log::info!(
                "Downloaded Steam CDN artwork for app {} from {}",
                game.app_id,
                url
            );
            let image_data = file_to_data_url(&target)?;
            return Ok(Some(ResolvedArtwork {
                action_image: Some(image_data.clone()),
                preview_image: Some(image_data),
            }));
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

    let target = generated_dir.join(format!("sgdb_{}.png", game.app_id));
    if target.exists() {
        log::info!(
            "Using cached SteamGridDB artwork for app {} from {}",
            game.app_id,
            target.display()
        );
        let image_data = file_to_data_url(&target)?;
        return Ok(Some(ResolvedArtwork {
            action_image: Some(image_data.clone()),
            preview_image: Some(image_data),
        }));
    }

    let client = reqwest::Client::new();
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
    let image_url = grid_body
        .get("data")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .and_then(|item| item.get("url"))
        .and_then(Value::as_str);

    let Some(image_url) = image_url else {
        return Ok(None);
    };

    if download_to_file(image_url, &target).await? {
        log::info!(
            "Downloaded SteamGridDB artwork for app {} from {}",
            game.app_id,
            image_url
        );
        let image_data = file_to_data_url(&target)?;
        return Ok(Some(ResolvedArtwork {
            action_image: Some(image_data.clone()),
            preview_image: Some(image_data),
        }));
    }

    Ok(None)
}

async fn download_to_file(url: &str, target: &Path) -> Result<bool> {
    let response = match reqwest::get(url).await {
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

fn compose_hero_logo_asset(
    game: &SteamGame,
    generated_dir: &Path,
    hero_path: &Path,
    logo_path: Option<&Path>,
) -> Result<PathBuf> {
    let target = generated_dir.join(format!("steam_composed_{}.svg", game.app_id));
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
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 144 144">
<defs>
  <linearGradient id="shade" x1="0%" y1="0%" x2="0%" y2="100%">
    <stop offset="0%" stop-color="rgba(0,0,0,0)" />
    <stop offset="100%" stop-color="rgba(0,0,0,0.7)" />
  </linearGradient>
</defs>
<image href="{hero_data}" x="0" y="0" width="144" height="144" preserveAspectRatio="xMidYMid slice"/>
<rect x="0" y="0" width="144" height="144" rx="18" fill="url(#shade)"/>
<rect x="4" y="4" width="136" height="136" rx="20" fill="none" stroke="#e5f0ff" stroke-width="4"/>
{logo_image}
</svg>"##
    );

    fs::write(&target, svg)
        .with_context(|| format!("Failed to write composed artwork to {}", target.display()))?;
    Ok(target)
}

pub fn running_overlay_data_url(preview_image: &str) -> String {
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 144 144">
<image href="{preview_image}" x="0" y="0" width="144" height="144" preserveAspectRatio="xMidYMid slice"/>
<rect x="4" y="4" width="136" height="136" rx="20" fill="none" stroke="#7ef2a0" stroke-width="6"/>
<circle cx="112" cy="32" r="12" fill="#7ef2a0"/>
<path d="M109 32l3 3 6-7" fill="none" stroke="#0f1f30" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"/>
</svg>"##
    );
    format!(
        "data:image/svg+xml;base64,{}",
        general_purpose::STANDARD.encode(svg.as_bytes())
    )
}

#[cfg(test)]
mod tests {
    use super::file_to_data_url;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_file_path(extension: &str) -> std::path::PathBuf {
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock before unix epoch")
            .as_nanos();
        std::env::temp_dir().join(format!("oasteam_artwork_test_{suffix}.{extension}"))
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
}
