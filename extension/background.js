// Hands what sync.js read to the Red app, and shows how it went on the toolbar button.
function show(ok, text) {
  chrome.action.setBadgeText({ text: ok ? "" : "!" });
  chrome.action.setBadgeBackgroundColor({ color: "#C94A4A" });
  chrome.action.setTitle({ title: `Red Sync: ${text}` });
}

async function handOver(message) {
  if (message.type === "failed") return show(false, message.why);
  try {
    const reply = await chrome.runtime.sendNativeMessage("local.red", message);
    show(reply.ok, reply.text);
  } catch (error) {
    show(false, `could not reach the Red app (${error.message})`);
  }
}

chrome.runtime.onMessage.addListener((message, _sender, done) => {
  handOver(message).then(done);
  // Keeps this worker awake until Red has answered.
  return true;
});

// The button syncs from the claude.ai tab in front, or opens one, which then syncs by itself.
chrome.action.onClicked.addListener(async (tab) => {
  try {
    await chrome.tabs.sendMessage(tab.id, "sync now");
  } catch {
    await chrome.storage.local.remove("last");
    chrome.tabs.create({ url: "https://claude.ai/recents" });
  }
});
