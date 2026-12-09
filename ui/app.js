// Interface BetterScribere : reçoit les événements du moteur Rust et pilote la fenêtre.
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const appWindow = window.__TAURI__.window.getCurrentWindow();
const { LogicalSize } = window.__TAURI__.dpi;
const $ = (id) => document.getElementById(id);

const MAX_CARDS = 30;
const SOURCE_SHORT = { fichiers: "Vos fichiers", ia: "IA", les_deux: "Fichiers + IA" };
const SOURCE_LONG = {
  fichiers: "Mes fichiers uniquement (sinon « Pas trouvé dans vos fichiers »)",
  ia: "Connaissances de l'IA uniquement",
  les_deux: "Les deux : vos fichiers d'abord, puis l'IA",
};
const state = { settings: null, listening: false, started: false, compact: false, pinned: true,
  normalSize: null, cards: new Map(), latestId: 0, draft: null };

// --- Thème ------------------------------------------------------------------------
const media = window.matchMedia("(prefers-color-scheme: dark)");
function applyTheme(theme) {
  const dark = theme === "dark" || (theme === "system" && media.matches);
  document.documentElement.dataset.theme = dark ? "dark" : "light";
}
media.addEventListener("change", () => state.settings && applyTheme(state.settings.theme));

// --- État -------------------------------------------------------------------------
function setStatus(text, st) {
  $("status-text").textContent = text;
  $("dot").className = "dot " + st;
}

function setListenButton() {
  const b = $("listen");
  if (state.listening) { b.textContent = "Pause"; b.classList.remove("start"); }
  else { b.textContent = state.started ? "▶ Reprendre" : "▶ Commencer"; b.classList.add("start"); }
}

async function toggleListening() {
  const b = $("listen");
  b.disabled = true;
  const on = !state.listening;
  if (on) setStatus("Connexion…", "wait");
  try {
    await invoke("set_listening", { on });
    state.listening = on;
    state.started = true;
  } catch (e) {
    setStatus(String(e), "error");
  }
  b.disabled = false;
  setListenButton();
}

// --- Cartes ---------------------------------------------------------------------------
function escapeHtml(s) {
  return s.replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
}

// Mise en forme minimale : puces, blocs de code, code en ligne, gras.
function renderAnswer(text) {
  const out = [];
  let list = null, code = null;
  for (const line of text.split("\n")) {
    if (line.trim().startsWith("```")) {
      if (code === null) { code = []; } else { out.push(`<pre><code>${escapeHtml(code.join("\n"))}</code></pre>`); code = null; }
      continue;
    }
    if (code !== null) { code.push(line); continue; }
    const inline = (s) => escapeHtml(s).replace(/`([^`]+)`/g, "<code>$1</code>").replace(/\*\*([^*]+)\*\*/g, "<b>$1</b>");
    const m = line.match(/^\s*(?:[-*•]|\d+\.)\s+(.*)$/);
    if (m) { (list ??= []).push(`<li>${inline(m[1])}</li>`); continue; }
    if (list) { out.push(`<ul>${list.join("")}</ul>`); list = null; }
    if (line.trim()) out.push(`<p>${inline(line)}</p>`);
  }
  if (list) out.push(`<ul>${list.join("")}</ul>`);
  if (code) out.push(`<pre><code>${escapeHtml(code.join("\n"))}</code></pre>`);
  return out.join("");
}

function addCard(q) {
  $("empty").classList.add("hidden");
  const el = document.createElement("article");
  el.className = "card";
  const who = q.speaker === "Moi" ? "Votre question" : "Interlocuteur";
  const time = new Date(q.at * 1000).toLocaleTimeString("fr-FR", { hour: "2-digit", minute: "2-digit" });
  el.innerHTML = `<div class="meta"><span class="who" style="background:var(${q.speaker === "Moi" ? "--me" : "--them"})"></span>
    <span>${who} · ${time} · ${SOURCE_SHORT[q.source] || ""}</span><button class="copy">Copier</button></div>
    <div class="q"></div><div class="a"><span class="wait">Réponse en cours…</span></div>`;
  el.querySelector(".q").textContent = q.question;
  const card = { el, q, answer: "", done: false };
  el.querySelector(".copy").addEventListener("click", () => copyCard(card));
  state.cards.set(q.id, card);
  $("cards").prepend(el);
  state.latestId = Math.max(state.latestId, q.id);
  for (const [id, c] of state.cards) c.el.classList.toggle("latest", id === state.latestId);
  for (const id of [...state.cards.keys()].sort((a, b) => a - b).slice(0, -MAX_CARDS)) {
    state.cards.get(id).el.remove();
    state.cards.delete(id);
  }
  $("cards").scrollTop = 0;
}

function copyCard(card) {
  navigator.clipboard.writeText(`${card.q.question}\n${card.answer.trim()}`.trim());
  const b = card.el.querySelector(".copy");
  b.textContent = "Copié ✓";
  setTimeout(() => (b.textContent = "Copier"), 1500);
}

// --- Transcription ------------------------------------------------------------------------
let lastTranscript = { turns: [], live: [] };
function renderTranscript() {
  const t = $("transcript");
  if (t.classList.contains("hidden")) return;
  const atBottom = t.scrollTop + t.clientHeight >= t.scrollHeight - 20;
  const p = (turn, live) => `<p class="${live ? "live" : ""}"><span class="sp ${turn.speaker}">${turn.speaker}${live ? " (en cours)" : ""}</span><br>${escapeHtml(turn.text)}</p>`;
  t.innerHTML = lastTranscript.turns.map((x) => p(x, false)).join("") + lastTranscript.live.map((x) => p(x, true)).join("");
  if (atBottom) t.scrollTop = t.scrollHeight;
}

function toggleTranscript() {
  if (state.compact) return;
  const t = $("transcript");
  t.classList.toggle("hidden");
  $("toggle-transcript").textContent = (t.classList.contains("hidden") ? "▸" : "▾") + " Transcription";
  renderTranscript();
}

// --- Fenêtre -------------------------------------------------------------------------------
async function toggleCompact() {
  state.compact = !state.compact;
  document.body.classList.toggle("compact", state.compact);
  $("compact").textContent = state.compact ? "Agrandir" : "Mode compact";
  if (await appWindow.isMaximized()) await appWindow.toggleMaximize();
  if (state.compact) {
    const f = await appWindow.scaleFactor();
    state.normalSize = (await appWindow.innerSize()).toLogical(f);
    await appWindow.setSize(new LogicalSize(440, 340));
  } else if (state.normalSize) {
    await appWindow.setSize(state.normalSize);
  }
}

async function togglePin() {
  state.pinned = !state.pinned;
  await appWindow.setAlwaysOnTop(state.pinned);
  $("pin").textContent = state.pinned ? "📌 Toujours devant" : "Toujours devant : non";
  $("pin").classList.toggle("off", !state.pinned);
}

$("win-min").onclick = () => appWindow.minimize();
$("win-max").onclick = () => appWindow.toggleMaximize();
$("win-close").onclick = () => appWindow.close();
// double-clic sur la barre du haut : agrandir / rétablir (Windows gère déjà le glisser)
document.querySelector(".titlebar").addEventListener("dblclick", (e) => {
  if (e.target.closest("button")) return;
  appWindow.toggleMaximize();
});
$("pin").onclick = togglePin;
$("listen").onclick = toggleListening;
$("toggle-transcript").onclick = toggleTranscript;
$("compact").onclick = toggleCompact;

document.addEventListener("keydown", (e) => {
  if (!e.ctrlKey) return;
  const k = e.key.toLowerCase();
  if (k === "p") { e.preventDefault(); toggleListening(); }
  else if (k === "m") { e.preventDefault(); toggleCompact(); }
  else if (k === "t") { e.preventDefault(); toggleTranscript(); }
  else if (k === "c" && e.shiftKey) { e.preventDefault(); const c = state.cards.get(state.latestId); if (c) copyCard(c); }
});

// --- Paramètres --------------------------------------------------------------------------------
function segmented(id, value, onChange) {
  for (const b of $(id).querySelectorAll("button")) {
    b.classList.toggle("active", b.dataset.value === value);
    b.onclick = () => { segmented(id, b.dataset.value, onChange); onChange?.(b.dataset.value); };
  }
}

// Seulement les périphériques actifs. Un nom enregistré (ex. repris de l'ancienne version)
// est rattaché au périphérique actif qui le contient ; sinon, « Par défaut ».
function fillSelect(sel, names, current) {
  sel.innerHTML = "";
  for (const [value, label] of [["", "Par défaut (Windows)"], ...names.map((n) => [n, n])]) {
    const o = document.createElement("option");
    o.value = value; o.textContent = label;
    sel.appendChild(o);
  }
  const c = (current || "").toLowerCase();
  sel.value = (c && (names.find((n) => n.toLowerCase() === c) || names.find((n) => n.toLowerCase().includes(c)))) || "";
}

async function loadDevices() {
  const d = await invoke("list_devices");
  fillSelect($("set-mic"), d.mics, state.draft.mic_device);
  fillSelect($("set-out"), d.outputs, state.draft.loopback_device);
}

function renderDirs() {
  const ul = $("dirs");
  ul.innerHTML = state.draft.context_dirs.length ? "" : '<li class="hint">Aucun dossier ajouté.</li>';
  for (const d of state.draft.context_dirs) {
    const li = document.createElement("li");
    li.textContent = d;
    const rm = document.createElement("button");
    rm.textContent = "Retirer";
    rm.onclick = () => { state.draft.context_dirs = state.draft.context_dirs.filter((x) => x !== d); renderDirs(); };
    li.appendChild(rm);
    ul.appendChild(li);
  }
}

async function openSettings() {
  const st = await invoke("get_state");
  state.draft = structuredClone(st.settings);
  $("set-detect").checked = st.settings.detect_questions;
  $("set-mine").checked = st.settings.answer_my_questions;
  $("set-suggest").checked = st.settings.suggest_answers;
  segmented("set-source", st.settings.answer_source, (v) => { state.draft.answer_source = v; $("source-hint").textContent = SOURCE_LONG[v]; });
  $("source-hint").textContent = SOURCE_LONG[st.settings.answer_source];
  segmented("set-theme", st.settings.theme, (v) => (state.draft.theme = v));
  $("context-summary").textContent = st.context;
  renderDirs();
  const g = await invoke("gpu_info");
  const rec = g.models.find((m) => m.model === g.recommended);
  $("gpu-line").textContent = g.gpu
    ? `Carte graphique : ${g.gpu.name} (${g.gpu.vram_gb.toFixed(0)} Go de mémoire vidéo)`
    : "Aucune carte graphique détectée : l'IA tournera sur le processeur (plus lent).";
  const sel = $("set-model");
  sel.innerHTML = "";
  const opt = (v, t) => { const o = document.createElement("option"); o.value = v; o.textContent = t; sel.appendChild(o); };
  opt("auto", `Automatique (conseillé pour ce PC : ${rec.label.split(" :")[0]})`);
  for (const m of g.models) opt(m.model, `${m.label} · ${m.size_gb} Go`);
  sel.value = st.settings.ollama_model_auto ? "auto" : st.settings.ollama_model;
  $("settings").classList.remove("hidden");
  await loadDevices();
}

for (const b of document.querySelectorAll(".tabs button")) {
  b.onclick = () => {
    for (const x of document.querySelectorAll(".tabs button")) x.classList.toggle("active", x === b);
    for (const t of document.querySelectorAll(".tab")) t.classList.toggle("hidden", t.dataset.tab !== b.dataset.tab);
  };
}
$("open-settings").onclick = openSettings;
$("settings-cancel").onclick = () => $("settings").classList.add("hidden");
$("refresh-devices").onclick = loadDevices;
$("add-dir").onclick = async () => {
  const dir = await window.__TAURI__.dialog.open({ directory: true, title: "Dossier de fichiers à utiliser" });
  if (dir && !state.draft.context_dirs.includes(dir)) { state.draft.context_dirs.push(dir); renderDirs(); }
};
$("settings-save").onclick = async () => {
  const d = state.draft;
  d.detect_questions = $("set-detect").checked;
  d.answer_my_questions = $("set-mine").checked;
  d.suggest_answers = $("set-suggest").checked;
  d.mic_device = $("set-mic").value || null;
  d.loopback_device = $("set-out").value || null;
  const model = $("set-model").value;
  d.ollama_model_auto = model === "auto";
  if (model !== "auto") d.ollama_model = model;
  const modelBefore = state.settings.ollama_model_auto ? "auto" : state.settings.ollama_model;
  try {
    const msg = await invoke("save_settings", { new: d });
    state.settings = d;
    applyTheme(d.theme);
    $("settings").classList.add("hidden");
    setStatus(msg, msg.includes("IA locale :") ? "error" : state.listening ? "ok" : "wait");
    if (model !== modelBefore) checkAi(); // propose de télécharger le nouveau modèle s'il manque
  } catch (e) {
    setStatus(String(e), "error");
  }
};
$("change-key").onclick = () => { $("settings").classList.add("hidden"); showOnboarding(true); };

// --- Premier lancement --------------------------------------------------------------------------
function showOnboarding(cancellable) {
  $("key-cancel").classList.toggle("hidden", !cancellable);
  $("key").value = "";
  $("key-msg").textContent = "";
  $("onboarding").classList.remove("hidden");
  $("key").focus();
}
for (const b of document.querySelectorAll("[data-url]")) {
  b.onclick = () => window.__TAURI__.opener.openUrl(b.dataset.url);
}
$("key-cancel").onclick = () => $("onboarding").classList.add("hidden");
async function saveKey() {
  const msg = $("key-msg");
  $("key-save").disabled = true;
  $("key-save").textContent = "Vérification…";
  msg.textContent = ""; msg.className = "msg";
  try {
    await invoke("set_deepgram_key", { key: $("key").value });
    msg.textContent = "Clé valide et enregistrée."; msg.className = "msg ok";
    setTimeout(() => { $("onboarding").classList.add("hidden"); checkAi(); }, 700);
  } catch (e) {
    msg.textContent = String(e); msg.className = "msg err";
  }
  $("key-save").disabled = false;
  $("key-save").textContent = "Vérifier et continuer";
}
$("key-save").onclick = saveKey;
$("key").addEventListener("keydown", (e) => e.key === "Enter" && saveKey());

async function checkAi() {
  const ai = await invoke("ai_status");
  if (ai.installed && ai.has_model === true && !ai.needs_amd) return;
  if (ai.installed && ai.has_model === null && !ai.running) return; // démarrage en cours : le moteur s'en charge
  const what = [];
  if (!ai.installed) what.push("Ollama, le moteur d'IA (version portable, environ 1 à 2 Go)");
  if (ai.needs_amd) what.push("le module pour votre carte AMD (environ 1 Go)");
  if (ai.has_model !== true) what.push(`le modèle d'IA ${ai.model} (une seule fois)`);
  $("ai-what").innerHTML = "Pour détecter les questions et suggérer des réponses sur votre PC, sans abonnement, l'appli va télécharger :<br>• " + what.map(escapeHtml).join("<br>• ");
  $("ai-setup").classList.remove("hidden");
}
$("ai-later").onclick = () => $("ai-setup").classList.add("hidden");
$("ai-go").onclick = async () => {
  $("ai-go").disabled = true;
  $("ai-go").textContent = "Installation…";
  $("ai-later").textContent = "Masquer";
  document.querySelector(".progress").classList.add("indeterminate");
  try {
    await invoke("ai_install");
    $("ai-msg").textContent = "IA locale prête."; $("ai-msg").className = "msg ok";
    setTimeout(() => $("ai-setup").classList.add("hidden"), 900);
  } catch (e) {
    $("ai-msg").textContent = `${e} — vous pouvez réessayer, ou continuer sans réponses suggérées.`;
    $("ai-msg").className = "msg err";
    $("ai-go").disabled = false; $("ai-go").textContent = "Réessayer"; $("ai-later").textContent = "Continuer sans";
  }
  document.querySelector(".progress").classList.remove("indeterminate");
};

// --- Événements du moteur ----------------------------------------------------------------------
listen("status", (e) => {
  const { text, state: st } = e.payload;
  setStatus(text, !state.listening && st === "ok" ? "wait" : st);
});
listen("transcript", (e) => { lastTranscript = e.payload; renderTranscript(); });
listen("question", (e) => addCard(e.payload));
listen("answer_chunk", (e) => {
  const c = state.cards.get(e.payload.id);
  if (!c) return;
  c.answer += e.payload.text;
  c.el.querySelector(".a").innerHTML = renderAnswer(c.answer);
});
listen("answer_done", (e) => {
  const c = state.cards.get(e.payload.id);
  if (!c) return;
  c.done = true;
  const a = c.el.querySelector(".a");
  if (e.payload.error) a.innerHTML = renderAnswer(c.answer) + `<p class="err">${escapeHtml(e.payload.error)}</p>`;
  else if (!c.answer) a.innerHTML = '<span class="wait">Pas de réponse suggérée.</span>';
});
listen("ai_progress", (e) => {
  const { text, frac } = e.payload;
  $("ai-msg").textContent = text; $("ai-msg").className = "msg";
  const p = document.querySelector(".progress");
  p.classList.toggle("indeterminate", frac === null);
  if (frac !== null) $("ai-bar").style.width = `${Math.round(frac * 100)}%`;
});

// --- Démarrage -------------------------------------------------------------------------------------
(async () => {
  const st = await invoke("get_state");
  state.settings = st.settings;
  state.listening = st.listening;
  applyTheme(st.settings.theme);
  setListenButton();
  if (st.status) setStatus(st.status.text, st.status.state);
  if (!st.has_key) showOnboarding(false);
  else setTimeout(checkAi, 2500); // laisse le temps à Ollama de démarrer
})();
