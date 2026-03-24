(function () {
  const defaultSettings = {
    app_id: "",
    name: "",
    library_path: "",
    install_dir: "",
    title_mode: "hidden",
    custom_title: "",
    artwork_mode: "auto",
  };
  let websocket;
  let uuid = "";
  let actionInfo = {};
  let currentSettings = { ...defaultSettings };
  let currentGlobalSettings = {
    steam_root_override: "",
    steam_user_id_override: "",
    sgdb_api_key: "",
  };
  let games = [];
  let customTitleDebounceId = null;

  const statusEl = document.getElementById("status");
  const selectionEl = document.getElementById("selection");
  const gamesEl = document.getElementById("games");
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

  function persistSettings(partial) {
    currentSettings = { ...currentSettings, ...partial };
    sendToPlugin(partial);
  }

  function getGlobalSettings() {
    send("getGlobalSettings", {});
  }

  function setGlobalSettings() {
    send("setGlobalSettings", currentGlobalSettings);
  }

  function persistCustomTitleNow() {
    if (customTitleDebounceId !== null) {
      window.clearTimeout(customTitleDebounceId);
      customTitleDebounceId = null;
    }
    persistSettings({ custom_title: customTitleEl.value });
  }

  function queueCustomTitlePersist() {
    if (customTitleDebounceId !== null) {
      window.clearTimeout(customTitleDebounceId);
    }
    customTitleDebounceId = window.setTimeout(() => {
      customTitleDebounceId = null;
      persistSettings({ custom_title: customTitleEl.value });
    }, 250);
  }

  function setSelectionSummary() {
    const fallbackGame = games.find((game) => game.app_id === currentSettings.app_id);
    const name = currentSettings.name || (fallbackGame ? fallbackGame.name : "");

    if (!currentSettings.app_id || !name) {
      selectionEl.textContent = "No game selected";
      selectionEl.classList.add("empty");
      return;
    }

    const installDir = currentSettings.install_dir || (fallbackGame ? fallbackGame.install_dir : "");
    selectionEl.textContent = installDir
      ? `${name} · AppID ${currentSettings.app_id} · ${installDir}`
      : `${name} · AppID ${currentSettings.app_id}`;
    selectionEl.classList.remove("empty");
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
      empty.className = "hint";
      empty.textContent = query ? "No games matched your search." : "No installed Steam games found.";
      gamesEl.appendChild(empty);
      return;
    }

    filtered.forEach((game) => {
      const meta = game.install_dir && game.install_dir !== game.name ? escapeHtml(game.install_dir) : "";
      const item = document.createElement("button");
      item.type = "button";
      item.className = `button game${currentSettings.app_id === game.app_id ? " active" : ""}`;
      item.innerHTML = `
        <div class="game-top">
          <span class="game-title">${escapeHtml(game.name)}</span>
          <span class="game-id">${escapeHtml(game.app_id)}</span>
        </div>
        ${meta ? `<div class="game-meta">${meta}</div>` : ""}
      `;
      item.addEventListener("click", () => {
        currentSettings = {
          ...currentSettings,
          app_id: game.app_id,
          name: game.name,
          library_path: game.library_path,
          install_dir: game.install_dir,
        };
        persistSettings({
          app_id: game.app_id,
          name: game.name,
          library_path: game.library_path,
          install_dir: game.install_dir,
        });
        renderForm();
        renderGames();
      });
      gamesEl.appendChild(item);
    });
  }

  function renderForm() {
    titleModeEl.value = currentSettings.title_mode || "hidden";
    customTitleEl.value = currentSettings.custom_title || "";
    artworkModeEl.value = currentSettings.artwork_mode || "auto";
    customTitleEl.disabled = titleModeEl.value !== "custom";

    steamRootOverrideEl.value = currentGlobalSettings.steam_root_override || "";
    steamUserIdOverrideEl.value = currentGlobalSettings.steam_user_id_override || "";
    sgdbApiKeyEl.value = currentGlobalSettings.sgdb_api_key || "";

    setSelectionSummary();
  }

  function handleMessage(event) {
    const data = JSON.parse(event.data);

    if (data.event === "didReceiveSettings") {
      currentSettings = {
        ...defaultSettings,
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
          statusEl.className = "status error";
        } else {
          statusEl.textContent = `${games.length} games`;
          statusEl.className = "status";
        }
        renderGames();
        renderForm();
        return;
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
      ...defaultSettings,
      ...((actionInfo.payload && actionInfo.payload.settings) || {}),
    };

    websocket = new WebSocket(`ws://127.0.0.1:${port}`);
    websocket.addEventListener("open", () => {
      websocket.send(JSON.stringify({ event: registerEvent, uuid }));
      websocket.send(JSON.stringify({ event: "getSettings", context: uuid }));
      getGlobalSettings();
      sendToPlugin({ action: "list_games" });
      renderForm();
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

  titleModeEl.addEventListener("change", () => {
    persistSettings({ title_mode: titleModeEl.value });
    renderForm();
  });

  customTitleEl.addEventListener("input", () => {
    queueCustomTitlePersist();
  });

  customTitleEl.addEventListener("blur", persistCustomTitleNow);

  customTitleEl.addEventListener("change", persistCustomTitleNow);

  artworkModeEl.addEventListener("change", () => {
    persistSettings({ artwork_mode: artworkModeEl.value });
  });

  searchEl.addEventListener("input", renderGames);

  refreshEl.addEventListener("click", () => {
    statusEl.textContent = "Refreshing Steam library...";
    statusEl.className = "status";
    sendToPlugin({ action: "refresh_library" });
  });

  saveGlobalsEl.addEventListener("click", () => {
    currentGlobalSettings = {
      steam_root_override: steamRootOverrideEl.value.trim(),
      steam_user_id_override: steamUserIdOverrideEl.value.trim(),
      sgdb_api_key: sgdbApiKeyEl.value.trim(),
    };
    setGlobalSettings();
    sendToPlugin({ action: "refresh_library" });
    statusEl.textContent = "Plugin settings saved.";
    statusEl.className = "status";
  });

  window.connectOpenActionSocket = boot;
  window.connectElgatoStreamDeckSocket = boot;
})();
