// Runs on claude.ai. Reads the names of chats and projects, never the messages, and changes nothing.
// claude.ai does not document these addresses, so an update there can break this. It then shows "!".
const EVERY = 10 * 60 * 1000;

async function get(path) {
  const response = await fetch(`/api/${path}`);
  if (!response.ok) throw new Error(`claude.ai answered ${response.status}`);
  return response.json();
}

async function readChats(org) {
  const chats = [];
  for (const archived of [false, true]) {
    for (let offset = 0; ; offset += 100) {
      const page = await get(`${org}/chat_conversations_v2?limit=100&offset=${offset}&archived=${archived}&consistency=eventual`);
      chats.push(...page.data.filter((c) => !c.is_temporary));
      if (!page.has_more || !page.data.length) break;
    }
  }
  return chats.map((c) => ({ uuid: c.uuid, name: c.name, project: c.project?.uuid ?? null }));
}

async function readProjects(org) {
  const projects = [];
  for (let offset = 0; ; offset += 30) {
    const page = await get(`${org}/projects?limit=30&offset=${offset}`);
    projects.push(...page);
    if (page.length < 30) break;
  }
  return projects.map((p) => ({ uuid: p.uuid, name: p.name }));
}

async function sync() {
  // Marked first, so several open tabs do not all sync at once.
  await chrome.storage.local.set({ last: Date.now() });
  let message;
  try {
    message = { type: "sync", chats: [], projects: [] };
    for (const { uuid, capabilities } of await get("organizations")) {
      if (!capabilities?.includes("chat")) continue;
      const org = `organizations/${uuid}`;
      message.chats.push(...(await readChats(org)));
      message.projects.push(...(await readProjects(org)));
    }
  } catch (error) {
    message = { type: "failed", why: error.message };
  }
  await chrome.runtime.sendMessage(message);
}

async function syncIfDue() {
  // After the extension is updated, tabs opened before it lose their connection until reloaded.
  if (!chrome.runtime?.id) return clearInterval(timer);
  const { last = 0 } = await chrome.storage.local.get("last");
  if (Date.now() - last >= EVERY) await sync();
}

chrome.runtime.onMessage.addListener((message) => {
  if (message === "sync now") sync();
});
const timer = setInterval(syncIfDue, 60 * 1000);
syncIfDue();
