(function () {
  let websocket;
  let uuid = "";
  let actionInfo = {};
  let currentSettings = {
    app_id: "",
    name: "",
    library_path: "",
    install_dir: "",
    title_mode: "game_name",
    custom_title: "",
    artwork_mode: "auto",
  };
  let currentGlobalSettings = {
    steam_root_override: "",
    steam_user_id_override: "",
    sgdb_api_key: "",
  };
  let games = [];
  let previewByAppId = {};

  const statusEl = document.getElementById("status");
  const gamesEl = document.getElementById("games");
  const previewPanelEl = document.getElementById("previewPanel");
  const previewImageEl = document.getElementById("previewImage");
  const previewNameEl = document.getElementById("previewName");
  const previewMetaEl = document.getElementById("previewMeta");
  const searchEl = document.getElementById("search");
  const refreshEl = document.getElementById("refresh");
  const titleModeEl = document.getElementById("titleMode");
  const customTitleEl = document.getElementById("customTitle");
  const artworkModeEl = document.getElementById("artworkMode");
  const steamRootOverrideEl = document.getElementById("steamRootOverride");
  const steamUserIdOverrideEl = document.getElementById("steamUserIdOverride");
  const sgdbApiKeyEl = document.getElementById("sgdbApiKey");
  const saveGlobalsEl = document.getElementById("saveGlobals");

  function send(event, payload) {
    if (!websocket || websocket.readyState !== WebSocket.OPEN) {
      return;
    }
    websocket.send(JSON.stringify({
      event,
      context: uuid,
      payload,
    }));
  }

  function sendToPlugin(payload) {
    send("sendToPlugin", payload);
  }

  function requestPreview(appId) {
    if (!appId) {
      return;
    }
    sendToPlugin({ action: "resolve_preview", app_id: appId });
  }

  function setSettings(partial) {
    currentSettings = { ...currentSettings, ...partial };
    send("setSettings", currentSettings);
  }

  function getGlobalSettings() {
    send("getGlobalSettings", {});
  }

  function setGlobalSettings() {
    send("setGlobalSettings", currentGlobalSettings);
  }

  function clearPreviewVisuals(keepMetadata) {
    previewPanelEl.classList.remove("visible");
    previewImageEl.removeAttribute("src");
    if (!keepMetadata) {
      previewNameEl.textContent = "";
      previewMetaEl.textContent = "";
    }
  }

  function renderGames() {
    const query = searchEl.value.trim().toLowerCase();
    const filtered = games.filter((game) => {
      const haystack = `${game.name} ${game.app_id}`.toLowerCase();
      return haystack.includes(query);
    });

    gamesEl.innerHTML = "";
    if (!filtered.length) {
      const empty = document.createElement("p");
      empty.className = "muted";
      empty.textContent = query ? "No games matched your search." : "No installed Steam games found.";
      gamesEl.appendChild(empty);
      return;
    }

    filtered.forEach((game) => {
      const item = document.createElement("button");
      item.type = "button";
      item.className = `game${currentSettings.app_id === game.app_id ? " active" : ""}`;
      const cardPreview = previewByAppId[game.app_id] || game.preview_url || "";
      item.innerHTML = `
        <img class="game-thumb" src="${cardPreview}" alt="" loading="lazy" />
        <div>
          <div class="game-title">${escapeHtml(game.name)}</div>
          <div class="game-meta">AppID ${escapeHtml(game.app_id)}</div>
          <div class="pill">${escapeHtml(game.install_dir)}</div>
        </div>
      `;
      const thumb = item.querySelector("img");
      thumb.addEventListener("error", () => {
        thumb.removeAttribute("src");
      }, { once: true });
      item.addEventListener("click", () => {
        currentSettings = {
          ...currentSettings,
          app_id: game.app_id,
          name: game.name,
          library_path: game.library_path,
          install_dir: game.install_dir,
        };
        setSettings(currentSettings);
        requestPreview(game.app_id);
        renderForm();
        renderGames();
      });
      gamesEl.appendChild(item);
    });
  }

  function renderForm() {
    titleModeEl.value = currentSettings.title_mode || "game_name";
    customTitleEl.value = currentSettings.custom_title || "";
    artworkModeEl.value = currentSettings.artwork_mode || "auto";
    customTitleEl.disabled = titleModeEl.value !== "custom";

    steamRootOverrideEl.value = currentGlobalSettings.steam_root_override || "";
    steamUserIdOverrideEl.value = currentGlobalSettings.steam_user_id_override || "";
    sgdbApiKeyEl.value = currentGlobalSettings.sgdb_api_key || "";

    if (currentSettings.name) {
      statusEl.textContent = `Selected: ${currentSettings.name} (${currentSettings.app_id})`;
      statusEl.className = "";
    }

    const fallbackGame = games.find((game) => game.app_id === currentSettings.app_id);
    const previewSrc =
      previewByAppId[currentSettings.app_id] ||
      (fallbackGame ? fallbackGame.preview_url : "");
    previewNameEl.textContent = currentSettings.name || (fallbackGame ? fallbackGame.name : "");
    previewMetaEl.textContent = currentSettings.app_id
      ? `AppID ${currentSettings.app_id}`
      : "";
    if (previewSrc) {
      previewPanelEl.classList.add("visible");
      previewImageEl.src = previewSrc;
    } else {
      clearPreviewVisuals(!currentSettings.app_id ? false : true);
    }
  }

  function handleMessage(event) {
    const data = JSON.parse(event.data);

    if (data.event === "didReceiveSettings") {
      currentSettings = {
        ...currentSettings,
        ...((data.payload && data.payload.settings) || {}),
      };
      renderForm();
      renderGames();
      return;
    }

    if (data.event === "didReceiveGlobalSettings") {
      currentGlobalSettings = {
        ...currentGlobalSettings,
        ...((data.payload && data.payload.settings) || {}),
      };
      renderForm();
      return;
    }

    if (data.event === "sendToPropertyInspector") {
      const payload = normalizePayload(data.payload);
      if (!payload) {
        return;
      }

      if (payload.action === "games_result") {
        games = payload.games || [];
        if (payload.error) {
          statusEl.textContent = payload.error;
          statusEl.className = "error";
        } else {
          statusEl.textContent = `${games.length} installed Steam games available`;
          statusEl.className = "";
        }
        renderGames();
        renderForm();
        if (currentSettings.app_id) {
          requestPreview(currentSettings.app_id);
        }
      } else if (payload.action === "preview_result") {
        if (payload.app_id && payload.image) {
          previewByAppId[payload.app_id] = payload.image;
          renderGames();
          if (payload.app_id === currentSettings.app_id) {
            previewPanelEl.classList.add("visible");
            previewImageEl.src = payload.image;
          }
        }
      }
    }
  }

  function normalizePayload(payload) {
    if (payload == null) {
      return null;
    }
    if (typeof payload === "string") {
      try {
        return JSON.parse(payload);
      } catch {
        return null;
      }
    }
    return payload;
  }

  function escapeHtml(value) {
    return String(value)
      .replaceAll("&", "&amp;")
      .replaceAll("<", "&lt;")
      .replaceAll(">", "&gt;")
      .replaceAll('"', "&quot;")
      .replaceAll("'", "&#39;");
  }

  function boot(port, inUuid, registerEvent, info, inActionInfo) {
    uuid = inUuid;
    actionInfo = safeJsonParse(inActionInfo) || {};
    currentSettings = {
      ...currentSettings,
      ...((actionInfo.payload && actionInfo.payload.settings) || {}),
    };

    websocket = new WebSocket(`ws://127.0.0.1:${port}`);
    websocket.addEventListener("open", () => {
      websocket.send(JSON.stringify({ event: registerEvent, uuid }));
      websocket.send(JSON.stringify({ event: "getSettings", context: uuid }));
      getGlobalSettings();
      sendToPlugin({ action: "list_games" });
      renderForm();
      if (currentSettings.app_id) {
        requestPreview(currentSettings.app_id);
      }
    });
    websocket.addEventListener("message", handleMessage);
  }

  function safeJsonParse(value) {
    if (typeof value !== "string") {
      return value;
    }
    try {
      return JSON.parse(value);
    } catch {
      return null;
    }
  }

  previewImageEl.addEventListener("error", () => {
    clearPreviewVisuals(true);
  });

  titleModeEl.addEventListener("change", () => {
    currentSettings.title_mode = titleModeEl.value;
    setSettings(currentSettings);
    requestPreview(currentSettings.app_id);
    renderForm();
  });

  customTitleEl.addEventListener("input", () => {
    currentSettings.custom_title = customTitleEl.value;
    setSettings(currentSettings);
    requestPreview(currentSettings.app_id);
  });

  artworkModeEl.addEventListener("change", () => {
    currentSettings.artwork_mode = artworkModeEl.value;
    setSettings(currentSettings);
    requestPreview(currentSettings.app_id);
  });

  searchEl.addEventListener("input", renderGames);
  refreshEl.addEventListener("click", () => {
    statusEl.textContent = "Refreshing Steam library...";
    statusEl.className = "";
    sendToPlugin({ action: "refresh_library" });
  });

  saveGlobalsEl.addEventListener("click", () => {
    currentGlobalSettings = {
      steam_root_override: steamRootOverrideEl.value.trim(),
      steam_user_id_override: steamUserIdOverrideEl.value.trim(),
      sgdb_api_key: sgdbApiKeyEl.value.trim(),
    };
    setGlobalSettings();
    previewByAppId = {};
    clearPreviewVisuals(false);
    sendToPlugin({ action: "refresh_library" });
    statusEl.textContent = "Plugin settings saved.";
    statusEl.className = "";
  });

  window.connectOpenActionSocket = boot;
  window.connectElgatoStreamDeckSocket = boot;
})();
