// Shows whether this Chrome is connected to the Dial relay, and offers a reconnect.
const statusEl = document.getElementById("status");
const detailEl = document.getElementById("detail");
const helpEl = document.getElementById("help");
const reconnectEl = document.getElementById("reconnect");
let reconnecting = false;

function show(state, title, detail) {
  document.body.dataset.state = state;
  // The status is a live region, so it only changes when there is something new to announce.
  if (statusEl.textContent !== title) statusEl.textContent = title;
  detailEl.textContent = detail;
  helpEl.hidden = state !== "disconnected";
  reconnectEl.hidden = state === "connected";
}

function render(state) {
  if (!state) {
    show("disconnected", "Extension not responding", "Reload it from chrome://extensions, then open this again.");
  } else if (state.connected) {
    show("connected", "Connected to Dial", `Dial can use the tabs in this browser. Relay on 127.0.0.1:${state.port}.`);
  } else {
    const reason = state.lastError ?? "";
    show("disconnected", "Not connected", reason ? `${reason[0].toUpperCase()}${reason.slice(1)}.` : "Waiting for Dial.");
  }
}

function refresh() {
  chrome.runtime.sendMessage({ t: "status" }, (state) => {
    void chrome.runtime.lastError;
    if (!reconnecting) render(state);
  });
}

reconnectEl.addEventListener("click", () => {
  reconnecting = true;
  reconnectEl.disabled = true;
  reconnectEl.textContent = "Reconnecting…";
  chrome.runtime.sendMessage({ t: "reconnect" }, () => {
    void chrome.runtime.lastError;
    setTimeout(() => {
      reconnecting = false;
      reconnectEl.disabled = false;
      reconnectEl.textContent = "Reconnect";
      refresh();
    }, 500);
  });
});

refresh();
setInterval(refresh, 1000);
