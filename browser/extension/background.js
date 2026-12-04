// Hands browser downloads to Ferry through native messaging.
//
// A new download is paused first, then offered to Ferry. Only when Ferry confirms is the browser's copy cancelled;
// if Ferry is not reachable the browser simply continues, so nothing is ever lost.

const api = globalThis.browser ?? globalThis.chrome;
const HOST = "io.github.codesxlab.ferry";
const MENU_ID = "ferry-download-link";

async function isEnabled() {
  const { enabled = true } = await api.storage.local.get("enabled");
  return enabled;
}

function isHttp(url) {
  return typeof url === "string" && /^https?:\/\//i.test(url);
}

/** The cookies the browser would send for this URL, as a Cookie header value. */
async function cookieHeader(url) {
  try {
    const cookies = await api.cookies.getAll({ url });
    return cookies.map((c) => `${c.name}=${c.value}`).join("; ");
  } catch {
    return "";
  }
}

function baseName(path) {
  if (!path) return null;
  const name = path.split(/[\\/]/).pop();
  return name || null;
}

async function sendToFerry({ url, referrer, filename }) {
  const message = {
    type: "download",
    url,
    referrer: referrer || null,
    filename: filename || null,
    cookies: await cookieHeader(url),
    user_agent: navigator.userAgent,
  };
  const reply = await api.runtime.sendNativeMessage(HOST, message);
  if (!reply || reply.ok !== true) {
    throw new Error(reply?.error || "Ferry did not accept the download");
  }
}

api.downloads.onCreated.addListener(async (item) => {
  const url = item.finalUrl || item.url;
  if (!isHttp(url) || item.state !== "in_progress" || !(await isEnabled())) return;
  try {
    await api.downloads.pause(item.id);
  } catch {
    // Some downloads cannot be paused (already finished); leave them to the browser.
    return;
  }
  try {
    await sendToFerry({ url, referrer: item.referrer, filename: baseName(item.filename) });
    await api.downloads.cancel(item.id);
    await api.downloads.erase({ id: item.id });
  } catch (error) {
    console.warn("Ferry: keeping the download in the browser:", error);
    try {
      await api.downloads.resume(item.id);
    } catch {
      // The user may have cancelled it meanwhile.
    }
  }
});

api.runtime.onInstalled.addListener(() => {
  api.contextMenus.create({
    id: MENU_ID,
    title: api.i18n.getMessage("menuDownloadWithFerry"),
    contexts: ["link", "video", "audio", "image"],
  });
});

api.contextMenus.onClicked.addListener(async (info, tab) => {
  if (info.menuItemId !== MENU_ID) return;
  const url = info.linkUrl || info.srcUrl;
  if (!isHttp(url)) return;
  try {
    await sendToFerry({ url, referrer: tab?.url });
  } catch (error) {
    console.warn("Ferry is not reachable:", error);
  }
});

// The popup asks whether Ferry answers.
api.runtime.onMessage.addListener((message, _sender, sendResponse) => {
  if (message?.type !== "status") return false;
  api.runtime
    .sendNativeMessage(HOST, { type: "ping" })
    .then((reply) => sendResponse({ ok: reply?.ok === true, version: reply?.version }))
    .catch((error) => sendResponse({ ok: false, error: String(error) }));
  return true;
});
