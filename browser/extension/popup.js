const api = globalThis.browser ?? globalThis.chrome;
const t = (key, ...subs) => api.i18n.getMessage(key, subs);

for (const el of document.querySelectorAll("[data-i18n]")) {
  el.textContent = t(el.dataset.i18n);
}

const toggle = document.getElementById("enabled");
const status = document.getElementById("status");
const help = document.getElementById("help");

const { enabled = true } = await api.storage.local.get("enabled");
toggle.checked = enabled;
toggle.addEventListener("change", () => api.storage.local.set({ enabled: toggle.checked }));

status.textContent = t("popupChecking");
const reply = await api.runtime.sendMessage({ type: "status" });
if (reply?.ok) {
  status.textContent = t("popupConnected", reply.version ?? "");
  status.className = "status ok";
} else {
  status.textContent = t("popupNotConnected");
  status.className = "status bad";
  help.hidden = false;
}
