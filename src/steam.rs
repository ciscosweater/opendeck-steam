use anyhow::{Context, Result, anyhow};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default)]
enum VdfValue {
    #[default]
    Empty,
    String(String),
    Object(BTreeMap<String, VdfValue>),
}

impl VdfValue {
    fn as_object(&self) -> Option<&BTreeMap<String, VdfValue>> {
        match self {
            Self::Object(map) => Some(map),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(value) => Some(value),
            _ => None,
        }
    }

    fn get(&self, key: &str) -> Option<&VdfValue> {
        self.as_object()?.get(key)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SteamGame {
    pub app_id: String,
    pub name: String,
    pub library_path: String,
    pub install_dir: String,
    pub install_path: String,
    pub last_played: u64,
    pub size_on_disk: u64,
    pub preview_url: String,
}

#[derive(Debug, Clone)]
pub struct SteamPaths {
    pub root: PathBuf,
    pub active_account_id: Option<String>,
    pub grid_dir: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct SteamCatalog {
    pub paths: SteamPaths,
    pub games: Vec<SteamGame>,
    pub by_app_id: HashMap<String, SteamGame>,
}

pub fn detect_paths(
    root_override: Option<&str>,
    user_override: Option<&str>,
) -> Result<SteamPaths> {
    let home = std::env::var("HOME").context("HOME is not set")?;
    let mut candidates = Vec::new();

    if let Some(root_override) = root_override
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        candidates.push(PathBuf::from(root_override));
    }
    candidates.push(PathBuf::from(format!("{home}/.local/share/Steam")));
    candidates.push(PathBuf::from(format!("{home}/.steam/root")));

    let root = candidates
        .into_iter()
        .find(|path| path.join("config/libraryfolders.vdf").exists())
        .ok_or_else(|| anyhow!("Steam installation not found"))?;

    let active_account_id = if let Some(user_override) = user_override
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(user_override.to_string())
    } else {
        detect_active_account_id(&root).ok().flatten()
    };

    let grid_dir = active_account_id
        .as_ref()
        .map(|account_id| root.join("userdata").join(account_id).join("config/grid"))
        .filter(|path| path.exists());

    Ok(SteamPaths {
        root,
        active_account_id,
        grid_dir,
    })
}

pub fn load_catalog(
    root_override: Option<&str>,
    user_override: Option<&str>,
) -> Result<SteamCatalog> {
    let paths = detect_paths(root_override, user_override)?;
    let libraries = read_library_paths(&paths.root)?;
    let mut games = Vec::new();
    let mut seen = HashSet::new();

    for library_path in libraries {
        let steamapps_dir = library_path.join("steamapps");
        let entries = match fs::read_dir(&steamapps_dir) {
            Ok(entries) => entries,
            Err(_) => continue,
        };

        for entry in entries.flatten() {
            let path = entry.path();
            let Some(file_name) = path.file_name().and_then(|value| value.to_str()) else {
                continue;
            };
            if !file_name.starts_with("appmanifest_") || !file_name.ends_with(".acf") {
                continue;
            }

            let manifest = match parse_app_manifest(&path, &library_path) {
                Ok(game) => game,
                Err(error) => {
                    log::warn!("Skipping invalid appmanifest {}: {}", path.display(), error);
                    continue;
                }
            };

            if seen.insert(manifest.app_id.clone()) {
                games.push(manifest);
            }
        }
    }

    games.sort_by(|left, right| {
        right
            .last_played
            .cmp(&left.last_played)
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
    });

    let by_app_id = games
        .iter()
        .cloned()
        .map(|game| (game.app_id.clone(), game))
        .collect();

    Ok(SteamCatalog {
        paths,
        games,
        by_app_id,
    })
}

pub fn official_preview_url(app_id: &str) -> String {
    format!("https://cdn.cloudflare.steamstatic.com/steam/apps/{app_id}/library_600x900_2x.jpg")
}

fn parse_app_manifest(path: &Path, library_path: &Path) -> Result<SteamGame> {
    let raw = fs::read_to_string(path)
        .with_context(|| format!("Failed to read appmanifest {}", path.display()))?;
    let parsed = parse_vdf(&raw)?;
    let state = parsed
        .get("AppState")
        .and_then(VdfValue::as_object)
        .ok_or_else(|| anyhow!("AppState block missing"))?;

    let app_id = state
        .get("appid")
        .and_then(VdfValue::as_str)
        .ok_or_else(|| anyhow!("appid missing"))?
        .to_string();
    let name = state
        .get("name")
        .and_then(VdfValue::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| anyhow!("name missing"))?
        .trim()
        .to_string();
    let install_dir = state
        .get("installdir")
        .and_then(VdfValue::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| anyhow!("installdir missing"))?
        .trim()
        .to_string();
    let install_path = library_path.join("steamapps/common").join(&install_dir);
    let last_played = state
        .get("LastPlayed")
        .and_then(VdfValue::as_str)
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or_default();
    let size_on_disk = state
        .get("SizeOnDisk")
        .and_then(VdfValue::as_str)
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or_default();

    Ok(SteamGame {
        app_id: app_id.clone(),
        name,
        library_path: library_path.to_string_lossy().into_owned(),
        install_dir,
        install_path: install_path.to_string_lossy().into_owned(),
        last_played,
        size_on_disk,
        preview_url: official_preview_url(&app_id),
    })
}

fn detect_active_account_id(root: &Path) -> Result<Option<String>> {
    let path = root.join("config/loginusers.vdf");
    if !path.exists() {
        return Ok(None);
    }

    let raw =
        fs::read_to_string(&path).with_context(|| format!("Failed to read {}", path.display()))?;
    let parsed = parse_vdf(&raw)?;
    let users = match parsed.get("users").and_then(VdfValue::as_object) {
        Some(users) => users,
        None => return Ok(None),
    };

    for (steam_id64, entry) in users {
        let most_recent = entry
            .get("MostRecent")
            .and_then(VdfValue::as_str)
            .map(|value| value == "1")
            .unwrap_or(false);
        if most_recent {
            return Ok(steam_id64_to_account_id(steam_id64));
        }
    }

    Ok(None)
}

fn steam_id64_to_account_id(steam_id64: &str) -> Option<String> {
    const OFFSET: u64 = 76_561_197_960_265_728;
    let steam_id64 = steam_id64.parse::<u64>().ok()?;
    Some(steam_id64.checked_sub(OFFSET)?.to_string())
}

fn read_library_paths(root: &Path) -> Result<Vec<PathBuf>> {
    let primary_path = root.join("config/libraryfolders.vdf");
    let secondary_path = root.join("steamapps/libraryfolders.vdf");
    let path = if primary_path.exists() {
        primary_path
    } else if secondary_path.exists() {
        secondary_path
    } else {
        return Err(anyhow!("libraryfolders.vdf not found"));
    };

    let raw =
        fs::read_to_string(&path).with_context(|| format!("Failed to read {}", path.display()))?;
    let parsed = parse_vdf(&raw)?;
    let libraryfolders = parsed
        .get("libraryfolders")
        .and_then(VdfValue::as_object)
        .ok_or_else(|| anyhow!("libraryfolders block missing"))?;

    let mut libraries = Vec::new();
    for folder in libraryfolders.values() {
        let Some(folder_map) = folder.as_object() else {
            continue;
        };
        let Some(path) = folder_map.get("path").and_then(VdfValue::as_str) else {
            continue;
        };
        let normalized = path.replace("\\\\", "\\");
        libraries.push(PathBuf::from(normalized));
    }

    if libraries.is_empty() {
        libraries.push(root.to_path_buf());
    }

    Ok(libraries)
}

fn parse_vdf(input: &str) -> Result<VdfValue> {
    let tokens = tokenize_vdf(input)?;
    let mut index = 0usize;
    parse_object(&tokens, &mut index, false)
}

fn tokenize_vdf(input: &str) -> Result<Vec<String>> {
    let bytes = input.as_bytes();
    let mut tokens = Vec::new();
    let mut index = 0usize;

    while index < bytes.len() {
        match bytes[index] {
            b' ' | b'\t' | b'\r' | b'\n' => index += 1,
            b'/' if index + 1 < bytes.len() && bytes[index + 1] == b'/' => {
                while index < bytes.len() && bytes[index] != b'\n' {
                    index += 1;
                }
            }
            b'{' | b'}' => {
                tokens.push((bytes[index] as char).to_string());
                index += 1;
            }
            b'"' => {
                index += 1;
                let start = index;
                while index < bytes.len() && bytes[index] != b'"' {
                    if bytes[index] == b'\\' && index + 1 < bytes.len() {
                        index += 2;
                    } else {
                        index += 1;
                    }
                }
                if index >= bytes.len() {
                    return Err(anyhow!("unterminated VDF string"));
                }
                tokens.push(String::from_utf8_lossy(&bytes[start..index]).into_owned());
                index += 1;
            }
            _ => {
                let start = index;
                while index < bytes.len()
                    && !matches!(bytes[index], b' ' | b'\t' | b'\r' | b'\n' | b'{' | b'}')
                {
                    index += 1;
                }
                tokens.push(String::from_utf8_lossy(&bytes[start..index]).into_owned());
            }
        }
    }

    Ok(tokens)
}

fn parse_object(
    tokens: &[String],
    index: &mut usize,
    stop_on_closing_brace: bool,
) -> Result<VdfValue> {
    let mut object = BTreeMap::new();

    while *index < tokens.len() {
        let token = &tokens[*index];
        if token == "}" {
            if stop_on_closing_brace {
                *index += 1;
                break;
            }
            return Err(anyhow!("unexpected closing brace"));
        }
        if token == "{" {
            return Err(anyhow!("unexpected opening brace"));
        }

        let key = token.clone();
        *index += 1;
        let next = tokens
            .get(*index)
            .ok_or_else(|| anyhow!("value missing for key {key}"))?;

        if next == "{" {
            *index += 1;
            let nested = parse_object(tokens, index, true)?;
            object.insert(key, nested);
            continue;
        }

        object.insert(key, VdfValue::String(next.clone()));
        *index += 1;
    }

    Ok(VdfValue::Object(object))
}

#[cfg(test)]
mod tests {
    use super::{parse_vdf, steam_id64_to_account_id};

    #[test]
    fn parses_nested_vdf() {
        let raw = r#"
			"libraryfolders"
			{
				"0"
				{
					"path" "/home/user/.local/share/Steam"
					"apps"
					{
						"730" "1"
					}
				}
			}
		"#;

        let parsed = parse_vdf(raw).unwrap();
        let path = parsed
            .get("libraryfolders")
            .unwrap()
            .get("0")
            .unwrap()
            .get("path")
            .unwrap()
            .as_str()
            .unwrap();
        assert_eq!(path, "/home/user/.local/share/Steam");
    }

    #[test]
    fn converts_steam_id64_to_account_id() {
        assert_eq!(
            steam_id64_to_account_id("76561198064414628").as_deref(),
            Some("104148900")
        );
    }
}
