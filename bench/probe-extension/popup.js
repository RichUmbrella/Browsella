chrome.tabs.query({active: true, currentWindow: true}).then(tabs => { document.body.dataset.q = tabs.map(tab => new URL(tab.url).pathname).join(); });
b.onclick = () => close();
