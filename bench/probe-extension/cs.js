document.documentElement.dataset.cs = 'yes';
chrome.runtime.onMessage.addListener((message, sender, reply) => { reply('cs ' + message); });
