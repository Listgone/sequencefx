(function () {
  "use strict";

  const PIPE = "\\\\.\\pipe\\SequenceFX.v1";
  const state = {
    socket: null,
    connected: false,
    connecting: false,
    sequence: 0,
    pending: new Map(),
    effects: [],
    variants: [],
    variantThumbnails: {},
    query: "",
    filter: "all",
    roleFilter: "",
    readySymbols: new Map(),
    draggingId: null,
    inserting: false,
    agentBusy: false,
    agentTimer: null,
    loading: false,
    renderedKey: "",
    toastTimer: null,
  };

  const elements = {
    search: document.getElementById("searchInput"),
    assetFilters: document.getElementById("assetFilters"),
    roleFilter: document.getElementById("roleFilter"),
    refresh: document.getElementById("refreshButton"),
    banner: document.getElementById("connectionBanner"),
    connectionText: document.getElementById("connectionText"),
    content: document.getElementById("content"),
    count: document.getElementById("resultCount"),
    toast: document.getElementById("toast"),
  };

  function nodeRequire(name) {
    try {
      return require(name);
    } catch (_) {
      try {
        return window.cep_node.require(name);
      } catch (__) {
        return null;
      }
    }
  }

  const net = nodeRequire("net");
  const fs = nodeRequire("fs");
  const os = nodeRequire("os");
  const path = nodeRequire("path");
  const url = nodeRequire("url");

  function setConnection(kind, text) {
    elements.banner.className = "banner visible " + kind;
    elements.connectionText.textContent = text;
  }

  function clearConnection() {
    elements.banner.className = "banner";
  }

  function connect() {
    if (!net || state.connecting || state.connected) {
      if (!net) {
        setConnection("error", "当前宿主未提供 CEP 本地接口。");
      }
      return;
    }
    state.connecting = true;
    setConnection("", "正在连接 SequenceFX…");
    const socket = net.createConnection(PIPE);
    state.socket = socket;
    let buffer = "";

    socket.setEncoding("utf8");
    socket.on("connect", () => {
      state.connecting = false;
      state.connected = true;
      setConnection("connected", "已连接主程序 · 单击加载后可直接拖入");
      elements.refresh.disabled = false;
      request("ping")
        .then(() => loadEffects())
        .then(() => startAgentLoop())
        .catch((error) => showToast(error.message, true));
    });
    socket.on("data", (chunk) => {
      buffer += chunk;
      let newline = buffer.indexOf("\n");
      while (newline >= 0) {
        const line = buffer.slice(0, newline).trim();
        buffer = buffer.slice(newline + 1);
        if (line) acceptResponse(line);
        newline = buffer.indexOf("\n");
      }
    });
    socket.on("error", () => {});
    socket.on("close", () => {
      state.connected = false;
      state.connecting = false;
      state.socket = null;
      for (const pending of state.pending.values()) {
        pending.reject(new Error("与主程序的连接已断开。"));
      }
      state.pending.clear();
      elements.refresh.disabled = true;
      window.clearTimeout(state.agentTimer);
      showOffline();
      window.setTimeout(connect, 1500);
    });
  }

  function acceptResponse(line) {
    let message;
    try {
      message = JSON.parse(line);
    } catch (_) {
      return;
    }
    const pending = state.pending.get(message.id);
    if (!pending) return;
    state.pending.delete(message.id);
    if (message.ok) pending.resolve(message);
    else pending.reject(new Error(message.error || "主程序无法完成请求。"));
  }

  function request(method, payload) {
    return new Promise((resolve, reject) => {
      if (!state.connected || !state.socket) {
        reject(new Error("请先打开 SequenceFX 主程序。"));
        return;
      }
      const id = String(++state.sequence);
      state.pending.set(id, { resolve, reject });
      const message = JSON.stringify(Object.assign({ v: 1, id, method }, payload || {})) + "\n";
      state.socket.write(message, "utf8");
    });
  }

  async function loadEffects(manualRefresh) {
    if (!state.connected) {
      if (manualRefresh) showToast("尚未连接 SequenceFX 主程序。", true);
      return;
    }
    if (state.loading) {
      if (manualRefresh) showToast("正在刷新素材与角色…", false);
      return;
    }
    state.loading = true;
    let succeeded = false;
    if (manualRefresh) {
      elements.refresh.disabled = true;
      elements.refresh.classList.add("is-refreshing");
      elements.refresh.setAttribute("aria-busy", "true");
    }
    try {
      const response = await request("list", { query: state.query });
      state.effects = response.effects || [];
      state.variants = response.variants || [];
      state.variantThumbnails = response.variant_thumbnails || {};
      succeeded = true;
      // The panel re-reads the library every 4 seconds. Rebuild cards only when the payload
      // actually changed so images, focus and hover state stay stable between polls.
      if (renderKey() !== state.renderedKey) renderEffects();
    } catch (error) {
      showToast(error.message, true);
    } finally {
      state.loading = false;
      if (manualRefresh) {
        elements.refresh.classList.remove("is-refreshing");
        elements.refresh.removeAttribute("aria-busy");
        elements.refresh.disabled = !state.connected;
        if (succeeded) {
          showToast(
            "已刷新 · " + state.effects.length + " 个素材 / " + state.variants.length + " 个成品角色",
            false
          );
        }
      }
    }
  }

  function showOffline() {
    elements.refresh.disabled = true;
    elements.count.textContent = "0 个素材";
    elements.content.replaceChildren(createEmpty(
      "等待桌面程序",
      "打开 SequenceFX 主程序后，这里会显示带预览图的图形元件。"
    ));
  }

  function createElement(tag, className, text) {
    const node = document.createElement(tag);
    if (className) node.className = className;
    if (text !== undefined) node.textContent = text;
    return node;
  }

  function createEmpty(title, description, waiting) {
    const wrap = createElement("div", "empty-state");
    const mark = createElement("div", "empty-mark");
    mark.innerHTML = waiting
      ? '<svg viewBox="0 0 48 48" aria-hidden="true"><rect x="9" y="14" width="25" height="25" rx="5"></rect><rect x="15" y="8" width="24" height="24" rx="5"></rect><path d="M23 15v10l9-5z"></path></svg>'
      : '<svg viewBox="0 0 48 48" aria-hidden="true"><circle cx="22" cy="22" r="11"></circle><path d="m30 30 9 9"></path></svg>';
    const heading = createElement("strong", "", title);
    const copy = createElement("p", "", description);
    wrap.append(mark, heading, copy);
    return wrap;
  }

  function syncRoleFilters() {
    const roles = Array.from(new Set(
      state.variants.map((variant) => String(variant.character_name || "").trim()).filter(Boolean)
    )).sort((left, right) => left.localeCompare(right, "zh-CN"));
    if (state.roleFilter && !roles.includes(state.roleFilter)) state.roleFilter = "";
    const signature = roles.join("\u001f");
    if (elements.roleFilter.dataset.signature !== signature) {
      elements.roleFilter.dataset.signature = signature;
      elements.roleFilter.replaceChildren(new Option("全部角色", ""));
      for (const role of roles) elements.roleFilter.append(new Option(role, role));
    }
    elements.roleFilter.value = state.roleFilter;
    elements.roleFilter.disabled = state.filter === "effect" || !roles.length;
    for (const button of elements.assetFilters.querySelectorAll("[data-filter]")) {
      const active = button.dataset.filter === state.filter;
      button.classList.toggle("active", active);
      button.setAttribute("aria-pressed", active ? "true" : "false");
    }
  }

  function renderKey() {
    return JSON.stringify([
      state.query,
      state.filter,
      state.roleFilter,
      state.effects,
      state.variants,
      state.variantThumbnails,
    ]);
  }

  function renderEffects() {
    state.renderedKey = renderKey();
    syncRoleFilters();
    const query = state.query.toLocaleLowerCase();
    const effects = state.effects.filter((effect) =>
      state.filter !== "character" &&
      (!query ||
        effect.name.toLocaleLowerCase().includes(query) ||
        (effect.tags || []).some((tag) => tag.toLocaleLowerCase().includes(query)))
    );
    const variants = state.variants.filter((variant) =>
      state.filter !== "effect" &&
      (!state.roleFilter || variant.character_name === state.roleFilter) &&
      (!query ||
        [
          variant.name,
          variant.character_name,
          variant.action_name,
          variant.expression_name,
        ].some((value) => String(value || "").toLocaleLowerCase().includes(query)))
    );
    const noun = state.filter === "effect"
      ? "个特效"
      : state.filter === "character"
        ? "个角色成品"
        : "个素材";
    elements.count.textContent = (effects.length + variants.length) + " " + noun;
    elements.content.replaceChildren();
    if (!effects.length && !variants.length) {
      const emptyTitle = state.query
        ? "没有匹配的素材"
        : state.filter === "character"
          ? "还没有可用的成品角色"
          : state.filter === "effect"
            ? "素材库里还没有特效"
            : "素材库还是空的";
      const emptyDescription = state.query
        ? "换一个名称、角色或标签试试。"
        : state.filter === "character"
          ? "在桌面程序生成成品后，这里会按角色显示。"
          : "在桌面程序里导入素材后，回到这里刷新。";
      elements.content.append(createEmpty(
        emptyTitle,
        emptyDescription
      ));
      return;
    }
    const grid = createElement("div", "grid");
    for (const effect of effects) {
      const card = createElement("article", "card");
      const loaded = state.readySymbols.has(effect.id);
      if (loaded) {
        card.classList.add("ready");
        card.draggable = true;
      }
      card.tabIndex = 0;
      card.dataset.effectId = String(effect.id);
      card.title = effect.name + "\n" + effect.frame_count + " 帧 · " + formatFps(effect.fps) + " fps";
      card.setAttribute("role", "button");
      card.setAttribute("aria-label", "导入图形元件到文档库：" + effect.name);

      const preview = createElement("div", "card-preview");
      if (effect.thumbnail) {
        const image = new Image();
        image.src = effect.thumbnail;
        image.alt = "";
        image.draggable = false;
        preview.append(image);
      } else {
        preview.innerHTML = '<svg viewBox="0 0 24 24" aria-hidden="true"><rect x="4" y="5" width="13" height="13" rx="2.5"></rect><rect x="8" y="2.5" width="13" height="13" rx="2.5"></rect><path d="M11 6.5v5l4-2.5z"></path></svg>';
      }
      const name = createElement("div", "card-name", effect.name);
      const meta = createElement(
        "div",
        "card-meta",
        effect.frame_count + " 帧 · " + formatFps(effect.fps) + " fps · " + effect.width + "×" + effect.height
      );
      const stateLabel = createElement(
        "div",
        "card-state",
        loaded ? "已加载 · 可拖入" : "单击加载"
      );
      card.append(preview, name, meta, stateLabel);
      // First click loads the symbol. Once ready, html drag carries only the private MIME type
      // below so Animate cannot turn the drag payload into a stage text object.
      card.addEventListener("click", () => insertEffect(effect.id, effect.name));
      card.addEventListener("dragstart", (event) => {
        if (!state.readySymbols.has(effect.id) || state.inserting) {
          event.preventDefault();
          return;
        }
        state.draggingId = effect.id;
        card.classList.add("dragging");
        event.dataTransfer.effectAllowed = "copy";
        // Private MIME only. Never add text/plain or text/html: Animate would insert that
        // payload into the stage as a text object instead of treating it as plugin intent.
        event.dataTransfer.setData(
          "application/x-sequencefx-symbol",
          JSON.stringify({ effectId: effect.id, contentHash: effect.content_hash })
        );
      });
      card.addEventListener("dragend", (event) => {
        card.classList.remove("dragging");
        const id = state.draggingId;
        state.draggingId = null;
        if (id !== null) {
          // If Chromium reports a cancelled drag with empty coordinates, do not place anything.
          if (event.screenX === 0 && event.screenY === 0) return;
          const insidePanel =
            event.screenX >= window.screenX &&
            event.screenX <= window.screenX + window.outerWidth &&
            event.screenY >= window.screenY &&
            event.screenY <= window.screenY + window.outerHeight;
          if (insidePanel) return;
          placeLoadedEffect(id, effect.name);
        }
      });
      card.addEventListener("keydown", (event) => {
        if (event.key === "Enter" || event.key === " ") {
          event.preventDefault();
          insertEffect(effect.id, effect.name);
        }
      });
      grid.append(card);
    }
    for (const variant of variants) {
      const key = "variant:" + variant.id;
      const card = createElement("article", "card");
      const loaded = state.readySymbols.has(key);
      if (loaded) {
        card.classList.add("ready");
        card.draggable = true;
      }
      card.tabIndex = 0;
      card.dataset.variantId = String(variant.id);
      card.title = variant.name + "\n" + variant.preview_frame_count + " 帧 · 合成成品";
      card.setAttribute("role", "button");
      card.setAttribute("aria-label", "导入成品角色到文档库：" + variant.name);
      const preview = createElement("div", "card-preview");
      const variantThumbnail = state.variantThumbnails[variant.id];
      if (variantThumbnail) {
        const image = new Image();
        image.src = variantThumbnail;
        image.alt = "";
        image.draggable = false;
        preview.append(image);
      } else {
        preview.innerHTML = '<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="7" r="3"></circle><path d="M6 20c.4-4.5 2.4-7 6-7s5.6 2.5 6 7"></path><path d="M8.5 13.5 12 16l3.5-2.5"></path></svg>';
      }
      const name = createElement("div", "card-name", variant.name);
      const meta = createElement(
        "div",
        "card-meta",
        "成品 · " + variant.preview_frame_count + " 帧 · " + variant.frame_count + " 帧母版"
      );
      const stateLabel = createElement(
        "div",
        "card-state",
        loaded ? "已加载 · 可拖入" : "单击加载成品"
      );
      card.append(preview, name, meta, stateLabel);
      card.addEventListener("click", () => insertVariant(variant.id));
      card.addEventListener("dragstart", (event) => {
        if (!state.readySymbols.has(key) || state.inserting) {
          event.preventDefault();
          return;
        }
        state.draggingId = key;
        card.classList.add("dragging");
        event.dataTransfer.effectAllowed = "copy";
        event.dataTransfer.setData(
          "application/x-sequencefx-symbol",
          JSON.stringify({ variantId: variant.id, contentHash: key })
        );
      });
      card.addEventListener("dragend", (event) => {
        card.classList.remove("dragging");
        const id = state.draggingId;
        state.draggingId = null;
        if (id !== null) {
          if (event.screenX === 0 && event.screenY === 0) return;
          const insidePanel =
            event.screenX >= window.screenX &&
            event.screenX <= window.screenX + window.outerWidth &&
            event.screenY >= window.screenY &&
            event.screenY <= window.screenY + window.outerHeight;
          if (insidePanel) return;
          if (typeof id === "string" && id.indexOf("variant:") === 0) {
            placeLoadedVariant(Number(id.slice(8)));
          }
        }
      });
      card.addEventListener("keydown", (event) => {
        if (event.key === "Enter" || event.key === " ") {
          event.preventDefault();
          insertVariant(variant.id);
        }
      });
      grid.append(card);
    }
    elements.content.append(grid);
  }

  function formatFps(value) {
    return Math.abs(value - Math.round(value)) < 0.001 ? String(Math.round(value)) : Number(value).toFixed(1);
  }

  function extensionPath() {
    if (window.__adobe_cep__ && window.__adobe_cep__.getSystemPath) {
      let value = String(window.__adobe_cep__.getSystemPath("extension"));
      if (/^file:/i.test(value)) {
        value = value.replace(/^file:[\\/]*/i, "");
        try { value = decodeURIComponent(value); } catch (_) {}
        value = value.replace(/\//g, "\\");
      }
      return value;
    }
    return path.resolve(".");
  }

  function literal(value) {
    return JSON.stringify(value)
      .replace(/\u2028/g, "\\u2028")
      .replace(/\u2029/g, "\\u2029");
  }

  async function runHostExpression(expression, label) {
    const tempDirectory = path.join(os.tmpdir(), "sequencefx-animate");
    fs.mkdirSync(tempDirectory, { recursive: true });
    const token = label + "-" + Date.now() + "-" + Math.floor(Math.random() * 100000);
    const wrapperPath = path.join(tempDirectory, token + ".jsfl");
    const resultPath = path.join(tempDirectory, token + ".result");
    const resultUri = url.pathToFileURL(resultPath).href;
    const scriptPath = path.join(extensionPath(), "host", "insert.jsfl");
    // CEP's Animate host does not reliably forward extra runScript arguments. A generated
    // one-shot script embeds the host functions and expression, then writes the return value.
    const wrapper = [
      fs.readFileSync(scriptPath, "utf8"),
      "var __sequenceFxResult = " + expression + ";",
      "FLfile.write(" + jsString(resultUri) + ", String(__sequenceFxResult));",
    ].join("\n");
    try {
      fs.writeFileSync(wrapperPath, wrapper, "utf8");
      await evalHost("fl.runScript(" + jsString(url.pathToFileURL(wrapperPath).href) + ")");
      return fs.existsSync(resultPath) ? fs.readFileSync(resultPath, "utf8") : "";
    } finally {
      for (const temporary of [wrapperPath, resultPath]) {
        try { fs.unlinkSync(temporary); } catch (_) {}
      }
    }
  }

  function beginAgentLoop() {
    window.clearTimeout(state.agentTimer);
    if (!state.connected) return;
    state.agentTimer = window.setTimeout(runAgentTask, 700);
  }

  function startAgentLoop() {
    beginAgentLoop();
  }

  async function runAgentTask() {
    if (!state.connected || state.agentBusy) return;
    state.agentBusy = true;
    try {
      const response = await request("agent_poll");
      const task = response.animate_task;
      if (!task) return;
      showToast("Animate 正在处理：" + task.symbol_name, false);
      let config;
      let expression;
      if (task.kind === "variant_generate") {
        config = {
          inputUri: url.pathToFileURL(task.input_path).href,
          expressionUri: url.pathToFileURL(task.expression_source).href,
          outputUri: url.pathToFileURL(task.output_path).href,
          actionSymbol: task.symbol_name,
          placeholderSymbol: task.placeholder_symbol,
          replacementSymbol: task.replacement_symbol,
          symbolName: task.result_symbol_name,
          matrices: JSON.parse(task.keyframes_json),
          placements: JSON.parse(task.above_counts_json),
        };
        expression = "sequenceFxComposeVariant(" + literal(config) + ")";
      } else {
        config = {
          inputUri: url.pathToFileURL(task.input_path).href,
          outputDirectoryUri: url.pathToFileURL(task.output_directory).href,
          symbolName: task.symbol_name,
          frameCount: task.frame_count,
        };
        expression = "sequenceFxRenderSymbol(" + literal(config) + ")";
      }
      let result;
      try {
        result = await runHostExpression(expression, "agent");
      } catch (error) {
        result = "ERR|" + (error.message || String(error));
      }
      const ok = typeof result === "string" && result.indexOf("OK|") === 0;
      await request("agent_complete", {
        task_id: task.id,
        task_ok: ok,
        task_error: ok ? "" : String(result || "Animate 未返回代理结果。").replace(/^ERR\|/, ""),
      });
      if (ok) await loadEffects();
      const taskLabel = task.kind === "variant_generate"
        ? "成品合成完成"
        : task.kind === "variant_preview"
          ? "成品预览已更新"
          : task.kind === "expression_preview"
            ? "表情预览已完成"
            : "母版校准已完成";
      const failure = String(result || "Animate 未返回代理结果。").replace(/^ERR\|/, "");
      showToast(
        ok ? taskLabel + "：" + task.symbol_name : "处理失败：" + task.symbol_name + " · " + failure,
        !ok
      );
    } catch (_) {
      // Connection failures are surfaced by the connection banner and normal reconnect loop.
    } finally {
      state.agentBusy = false;
      beginAgentLoop();
    }
  }

  function setCardReady(effectId, symbolName, ready) {
    if (ready) state.readySymbols.set(effectId, symbolName);
    else state.readySymbols.delete(effectId);
    const card = elements.content.querySelector('[data-effect-id="' + effectId + '"]');
    if (!card) return;
    card.classList.toggle("ready", ready);
    card.draggable = ready;
    const label = card.querySelector(".card-state");
    if (label) label.textContent = ready ? "已加载 · 可拖入" : "单击加载";
  }

  async function insertEffect(effectId, effectName) {
    if (state.inserting) return;
    if (!window.__adobe_cep__ || !window.__adobe_cep__.evalScript) {
      showToast("只能在 Adobe Animate 的 CEP 面板中插入。", true);
      return;
    }
    if (!fs || !os || !path || !url) {
      showToast("CEP 本地文件接口不可用。", true);
      return;
    }
    const effect = state.effects.find((item) => item.id === effectId);
    if (!effect) {
      showToast("素材列表已变化，请刷新后重试。", true);
      return;
    }
    state.inserting = true;
    elements.refresh.disabled = true;
    let materialized = null;
    try {
      // Existing symbols are resolved entirely inside Animate. No frame files are copied and
      // no import API is called, so reuse on additional frames is fast and never raises a
      // library-conflict dialog.
      const lookupConfig = {
        id: effectId,
        name: effectName,
        contentHash: effect.content_hash,
      };
      const lookup = await runHostExpression(
        "sequenceFxLookup(" + literal(lookupConfig) + ")",
        "lookup"
      );
      if (!lookup) throw new Error("Animate 未返回元件查询结果。");
      if (lookup.indexOf("ERR|") === 0) throw new Error(lookup.slice(4));
      if (lookup.indexOf("FOUND|") === 0) {
        const symbolName = lookup.slice(6);
        setCardReady(effectId, symbolName, true);
        showToast("已加载 “" + symbolName + "” · 现在可直接拖到 Animate 图层帧", false);
        return;
      }
      if (lookup !== "MISSING") throw new Error("未知的元件查询结果：" + lookup);

      showToast("首次导入 “" + effectName + "” 到 Animate…", false);
      const response = await request("materialize", { effect_id: effectId });
      materialized = response.materialized;
      const config = {
        id: materialized.effect_id,
        name: effectName,
        contentHash: materialized.content_hash,
        fps: materialized.fps,
        width: materialized.width,
        height: materialized.height,
        frameCount: materialized.frame_count,
        frames: materialized.frames,
        uris: materialized.frames.map((frame) => url.pathToFileURL(frame).href),
      };
      const result = await runHostExpression(
        "sequenceFxInsert(" + literal(config) + ")",
        "insert"
      );
      if (!result || result.indexOf("OK|") !== 0) {
        throw new Error(String(result || "Animate 未返回导入结果。").replace(/^ERR\|/, ""));
      }
      const parts = result.split("|");
      const warning = parts[3] ? "；" + parts[3] : "";
      setCardReady(effectId, parts[1], true);
      showToast(
        "已加载图形元件 “" + parts[1] + "” · 现在可直接拖到 Animate 图层帧" + warning,
        false
      );
    } catch (error) {
      showToast(error.message || String(error), true);
    } finally {
      if (materialized && materialized.content_hash) {
        try {
          await request("release", {
            effect_id: materialized.effect_id,
            content_hash: materialized.content_hash,
          });
        } catch (_) {}
      }
      state.inserting = false;
      elements.refresh.disabled = !state.connected;
    }
  }

  async function placeLoadedEffect(effectId, effectName) {
    if (state.inserting || !state.readySymbols.has(effectId)) return;
    const effect = state.effects.find((item) => item.id === effectId);
    if (!effect) return;
    state.inserting = true;
    elements.refresh.disabled = true;
    try {
      const config = {
        id: effectId,
        name: effectName,
        contentHash: effect.content_hash,
        frameCount: effect.frame_count,
        fps: effect.fps,
        width: effect.width,
        height: effect.height,
      };
      const result = await runHostExpression(
        "sequenceFxPlaceExisting(" + literal(config) + ")",
        "place"
      );
      if (result.indexOf("MISSING|") === 0) {
        setCardReady(effectId, "", false);
        throw new Error("当前 Animate 文档尚未加载这个特效，请先单击卡片加载。");
      }
      if (!result || result.indexOf("OK|") !== 0) {
        throw new Error(String(result || "Animate 未返回放置结果。").replace(/^ERR\|/, ""));
      }
      const parts = result.split("|");
      const warning = parts[3] ? "；" + parts[3] : "";
      showToast(
        "已放到当前图层和帧：“" + parts[1] + "”" + warning,
        false
      );
    } catch (error) {
      showToast(error.message || String(error), true);
    } finally {
      state.inserting = false;
      elements.refresh.disabled = !state.connected;
    }
  }

  function setVariantCardReady(variantId, ready) {
    const key = "variant:" + variantId;
    if (ready) state.readySymbols.set(key, "成品");
    else state.readySymbols.delete(key);
    const card = elements.content.querySelector('[data-variant-id="' + variantId + '"]');
    if (!card) return;
    card.classList.toggle("ready", ready);
    card.draggable = ready;
    const label = card.querySelector(".card-state");
    if (label) label.textContent = ready ? "已加载 · 可拖入" : "单击加载成品";
  }

  async function insertVariant(variantId) {
    if (state.inserting) return;
    if (!window.__adobe_cep__ || !window.__adobe_cep__.evalScript) {
      showToast("只能在 Adobe Animate 的 CEP 面板中插入。", true);
      return;
    }
    const variant = state.variants.find((item) => item.id === variantId);
    if (!variant) {
      showToast("成品列表已变化，请刷新后重试。", true);
      return;
    }
    const key = "variant:" + variant.id;
    state.inserting = true;
    elements.refresh.disabled = true;
    try {
      if (state.readySymbols.has(key)) return;
      const config = {
        outputUri: url.pathToFileURL(variant.output_path).href,
        symbolName: variant.symbol_name,
        name: variant.name,
        contentHash: key,
      };
      const result = await runHostExpression(
        "sequenceFxImportVariant(" + literal(config) + ")",
        "variant"
      );
      if (!result || result.indexOf("OK|") !== 0) {
        throw new Error(String(result || "Animate 未返回成品导入结果。").replace(/^ERR\|/, ""));
      }
      state.readySymbols.set(key, result.slice(3));
      setVariantCardReady(variant.id, true);
      showToast("已加载成品 “" + variant.name + "” · 现在可拖到当前图层帧", false);
    } catch (error) {
      showToast(error.message || String(error), true);
    } finally {
      state.inserting = false;
      elements.refresh.disabled = !state.connected;
    }
  }

  async function placeLoadedVariant(variantId) {
    const variant = state.variants.find((item) => item.id === variantId);
    const key = "variant:" + variantId;
    if (!variant || state.inserting || !state.readySymbols.has(key)) return;
    state.inserting = true;
    elements.refresh.disabled = true;
    try {
      const config = {
        id: variantId,
        name: variant.name,
        contentHash: key,
        frameCount: variant.frame_count,
        fps: variant.preview_fps,
        width: variant.preview_width,
        height: variant.preview_height,
      };
      const result = await runHostExpression(
        "sequenceFxPlaceExisting(" + literal(config) + ")",
        "place-variant"
      );
      if (result.indexOf("MISSING|") === 0) {
        setVariantCardReady(variantId, false);
        throw new Error("当前 Animate 文档尚未加载这个成品，请先单击卡片。");
      }
      if (!result || result.indexOf("OK|") !== 0) {
        throw new Error(String(result || "Animate 未返回放置结果。").replace(/^ERR\|/, ""));
      }
      showToast("已把成品放到当前图层和帧：" + variant.name, false);
    } catch (error) {
      showToast(error.message || String(error), true);
    } finally {
      state.inserting = false;
      elements.refresh.disabled = !state.connected;
    }
  }

  function jsString(value) {
    return JSON.stringify(String(value));
  }

  function evalHost(script) {
    return new Promise((resolve) => {
      window.__adobe_cep__.evalScript(script, (result) => resolve(result));
    });
  }

  function showToast(message, error) {
    window.clearTimeout(state.toastTimer);
    elements.toast.textContent = message;
    elements.toast.className = "toast visible" + (error ? " error" : "");
    state.toastTimer = window.setTimeout(() => {
      elements.toast.className = "toast";
    }, error ? 6000 : 3200);
  }

  let searchTimer = null;
  elements.search.addEventListener("input", () => {
    state.query = elements.search.value.trim();
    window.clearTimeout(searchTimer);
    searchTimer = window.setTimeout(loadEffects, 140);
  });
  for (const button of elements.assetFilters.querySelectorAll("[data-filter]")) {
    button.addEventListener("click", () => {
      state.filter = button.dataset.filter || "all";
      renderEffects();
    });
  }
  elements.roleFilter.addEventListener("change", () => {
    state.roleFilter = elements.roleFilter.value;
    if (state.roleFilter) state.filter = "character";
    renderEffects();
  });
  elements.refresh.addEventListener("click", () => loadEffects(true));
  window.setInterval(() => {
    if (state.connected && !state.inserting && !state.agentBusy) loadEffects();
  }, 4000);
  elements.refresh.disabled = true;
  connect();
})();

