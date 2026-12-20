// Runs in the picture-in-picture card, a blank page of the shell's own (pip.rs). Answers the page's OFFER, shows its
// video, and draws the controls. Talks to the shell by PREFIX console messages: answer, move, close.
(async () => {
  const shell = text => console.log('PREFIX' + text);
  const sheet = new CSSStyleSheet();
  sheet.replaceSync(`
    body { margin: 0; background: #000; overflow: hidden; user-select: none; font: 12px system-ui, sans-serif; color: #fff }
    video { position: fixed; inset: 0; width: 100%; height: 100%; object-fit: contain }
    #bar, #controls { position: fixed; left: 0; right: 0; display: flex; align-items: center; opacity: 0; transition: opacity .15s }
    html:hover #bar, html:hover #controls, .held #bar, .held #controls { opacity: 1 }
    #bar { top: 0; height: 30px; justify-content: flex-end; padding-right: 4px; cursor: grab; background: linear-gradient(#0009, #0000) }
    #bar:active { cursor: grabbing }
    #controls { bottom: 0; gap: 6px; padding: 16px 8px 6px; background: linear-gradient(#0000, #000b) }
    button { all: unset; width: 26px; height: 26px; flex: none; display: grid; place-items: center; border-radius: 7px; cursor: pointer }
    button:hover { background: #fff3 }
    svg { width: 18px; height: 18px; fill: currentColor }
    span { font-variant-numeric: tabular-nums; text-shadow: 0 1px 2px #000 }
    input { appearance: none; height: 16px; margin: 0; background: none; cursor: pointer; min-width: 0 }
    input::-webkit-slider-runnable-track { height: 4px; border-radius: 2px;
      background: linear-gradient(to right, #fff var(--at, 0%), #fff5 var(--at, 0%)) }
    input::-webkit-slider-thumb { appearance: none; width: 12px; height: 12px; margin-top: -4px; border-radius: 50%; background: #fff }
    #seek { flex: 1 } #volume { width: 56px; flex: none }
    .live #seek, .live #length { display: none } .live #now { flex: 1 }`);
  document.adoptedStyleSheets = [sheet];
  const icon = d => `<svg viewBox="0 0 24 24"><path d="${d}"/></svg>`;
  const PLAY = icon('M8 5v14l11-7z'), PAUSE = icon('M6 5h4v14H6zm8 0h4v14h-4z'), CLOSE = icon('M19 6.4 17.6 5 12 10.6 6.4 5 5 6.4 10.6 12 5 17.6 6.4 19 12 13.4 17.6 19 19 17.6 13.4 12z');
  const SOUND = icon('M3 9v6h4l5 5V4L7 9zm13.5 3A4.5 4.5 0 0 0 14 8v8a4.5 4.5 0 0 0 2.5-4zM14 3.2v2.1a7 7 0 0 1 0 13.4v2.1a9 9 0 0 0 0-17.6z');
  const MUTED = icon('M3 9v6h4l5 5V4L7 9zm18.5.9L20.1 8.5 18 10.6l-2.1-2.1-1.4 1.4 2.1 2.1-2.1 2.1 1.4 1.4 2.1-2.1 2.1 2.1 1.4-1.4-2.1-2.1z');
  document.body.innerHTML = `<video autoplay playsinline></video>
    <div id="bar"><button id="close" title="Back to the page" aria-label="Back to the page">${CLOSE}</button></div>
    <div id="controls"><button id="play"></button><span id="now"></span><input id="seek" type="range" min="0" step="any" aria-label="Seek">
    <span id="length"></span><button id="mute"></button><input id="volume" type="range" min="0" max="1" step="any" aria-label="Volume"></div>`;
  const $ = id => document.getElementById(id);
  const video = document.querySelector('video'), bar = $('bar'), seek = $('seek'), volume = $('volume');
  video.muted = true;
  oncontextmenu = e => e.preventDefault();

  const pc = new RTCPeerConnection();
  let channel = null, held = null;
  const send = (...command) => { if (channel?.readyState === 'open') channel.send(JSON.stringify(command)); };
  const close = () => shell('close');
  const time = s => {
    s = Math.floor(s); const two = n => String(n).padStart(2, '0'), h = Math.floor(s / 3600), m = Math.floor(s / 60) % 60;
    return h ? `${h}:${two(m)}:${two(s % 60)}` : `${m}:${two(s % 60)}`;
  };
  const fill = input => input.style.setProperty('--at', `${input.max > 0 ? input.value / input.max * 100 : 0}%`);
  const set = (id, html, label) => { const b = $(id); if (b.title !== label) { b.innerHTML = html; b.title = label; b.ariaLabel = label; } };
  const show = s => {
    document.body.classList.toggle('live', s.live);
    set('play', s.paused ? PLAY : PAUSE, s.paused ? 'Play' : 'Pause');
    set('mute', s.muted || !s.volume ? MUTED : SOUND, s.muted || !s.volume ? 'Unmute' : 'Mute');
    if (held !== seek) { seek.max = s.d; seek.value = s.t; fill(seek); $('now').textContent = s.live ? 'Live' : time(s.t); }
    $('length').textContent = time(s.d);
    if (held !== volume) { volume.value = s.muted ? 0 : s.volume; fill(volume); }
  };
  pc.ondatachannel = e => {
    channel = e.channel;
    channel.onmessage = m => show(JSON.parse(m.data));
    channel.onclose = close;
  };
  pc.ontrack = e => {
    e.receiver.jitterBufferTarget = 0; // the sound stays in the page: no added delay
    video.srcObject = new MediaStream([e.track]);
  };
  setTimeout(() => { if (!channel) close(); }, 10000);

  video.onclick = $('play').onclick = () => send('play');
  $('mute').onclick = () => send('mute');
  $('close').onclick = close;
  for (const [input, command] of [[seek, 'seek'], [volume, 'volume']]) {
    input.onpointerdown = () => { held = input; document.body.classList.add('held'); };
    input.onpointerup = input.onpointercancel = () => { held = null; document.body.classList.remove('held'); };
    input.oninput = () => { fill(input); if (input === seek) $('now').textContent = time(seek.value); send(command, +input.value); };
  }
  // How far the pointer is from where it took hold: movementX fed the card's own move back in and ran away.
  let grab = null, last = null;
  bar.onpointerdown = e => { if (e.target === bar) { bar.setPointerCapture(e.pointerId); grab = [e.clientX, e.clientY]; } };
  bar.onpointerup = bar.onpointercancel = () => { grab = null; };
  bar.onpointermove = e => {
    if (!grab) return;
    const queued = last;
    last = [e.clientX - grab[0], e.clientY - grab[1]];
    if (!queued) requestAnimationFrame(() => { shell('move ' + last.map(Math.round).join(' ')); last = null; });
  };

  try {
    await pc.setRemoteDescription({ type: 'offer', sdp: OFFER });
    await pc.setLocalDescription();
    if (pc.iceGatheringState !== 'complete') await new Promise(ok => pc.addEventListener('icegatheringstatechange', () => pc.iceGatheringState === 'complete' && ok()));
    // Both ends are on this computer: its address, hidden behind a .local name, is loopback. Sharp from the start
    // too, where a call would begin at 300 kbit/s.
    const id = /^m=video \S+ \S+ (\d+)/m.exec(pc.localDescription.sdp)?.[1];
    shell('answer ' + pc.localDescription.sdp.replace(/\S+\.local\b/g, '127.0.0.1')
      .replace(new RegExp(`^a=rtpmap:${id} .*\r\n`, 'm'), `$&a=fmtp:${id} x-google-start-bitrate=4000\r\n`));
  } catch { close(); }
})();
