// The bridge's page: reads /api/v1/bridge (cached, never waits on the
// projector) every few seconds, and sends commands through the same routes
// Node-RED uses.

const $ = (id) => document.getElementById(id);
let sourcesLoaded = false;

function text(id, value) {
  $(id).textContent = value ?? "—";
}

function duration(seconds) {
  const d = Math.floor(seconds / 86400);
  const h = Math.floor((seconds % 86400) / 3600);
  const m = Math.floor((seconds % 3600) / 60);
  return d ? `${d}d ${h}h` : h ? `${h}h ${m}m` : `${m}m`;
}

async function refresh() {
  let s;
  try {
    const r = await fetch("/api/v1/bridge", { cache: "no-store" });
    s = await r.json();
  } catch {
    $("link").textContent = "bridge offline";
    $("link").className = "pill bad";
    return;
  }

  const ok = s.serial_adapter && s.projector_reachable;
  $("link").textContent = !s.serial_adapter
    ? "no serial adapter"
    : ok ? "projector connected" : "projector not answering";
  $("link").className = "pill " + (ok ? "good" : "bad");

  text("power", s.power_label);
  text("source", s.source_label ?? s.source);
  text("mute", s.mute == null ? null : s.mute ? "On" : "Off");
  text("lamp", s.lamp_hours == null ? null : `${s.lamp_hours} h`);
  text("error", s.error_code == null ? "none" : s.error_code.toString(16).padStart(2, "0").toUpperCase());
  text("version", s.version);
  text("uptime", duration(s.uptime_seconds));
  text("adapter", s.serial_adapter ? "PL2303 found" : "not found");
  text("mqtt", s.mqtt_connected ? "connected" : "not connected");

  if (!sourcesLoaded) {
    const select = $("source-select");
    for (const src of s.sources) {
      const opt = document.createElement("option");
      opt.value = src.name;
      opt.textContent = src.label;
      select.append(opt);
    }
    sourcesLoaded = true;
  }
}

async function command(path, body) {
  $("busy").hidden = false;
  document.querySelectorAll("button").forEach((b) => (b.disabled = true));
  try {
    const r = await fetch(path, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
    });
    const reply = await r.json();
    if (reply.message) alert(reply.message);
  } catch (e) {
    alert(`Request failed: ${e}`);
  } finally {
    $("busy").hidden = true;
    document.querySelectorAll("button").forEach((b) => (b.disabled = false));
    refresh();
  }
}

document.querySelectorAll("[data-power]").forEach((b) =>
  b.addEventListener("click", () => command("/api/v1/power", { power: b.dataset.power })),
);
document.querySelectorAll("[data-mute]").forEach((b) =>
  b.addEventListener("click", () => command("/api/v1/mute", { mute: b.dataset.mute === "true" })),
);
$("source-set").addEventListener("click", () =>
  command("/api/v1/source", { source: $("source-select").value }),
);

async function loadSettings() {
  try {
    const r = await fetch("/api/v1/config", { cache: "no-store" });
    const s = await r.json();
    if (!s) return;
    const form = $("settings");
    for (const [k, v] of Object.entries(s)) {
      if (form.elements[k]) form.elements[k].value = v;
    }
  } catch {
    $("settings-note").textContent = "Settings could not be read.";
  }
}

$("settings").addEventListener("submit", async (e) => {
  e.preventDefault();
  const body = Object.fromEntries(new FormData(e.target));
  const r = await fetch("/api/v1/config", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  const outcome = await r.json();
  $("settings-note").textContent = outcome.note;
});

$("restart").addEventListener("click", async () => {
  if (!confirm("Restart the bridge?")) return;
  const r = await fetch("/api/v1/restart", { method: "POST" });
  $("settings-note").textContent = (await r.json()).note;
});

refresh();
loadSettings();
setInterval(refresh, 3000);
