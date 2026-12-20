// Runs in the page (pip.rs). Sends the playing (else the largest) video to the card over a local peer connection,
// takes the card's commands on its data channel, and resolves to the offer. AUTO: the user left the tab, so only a
// playing video counts and Chromium's own window is never used. No innerHTML or <style>: sites with Trusted Types
// or a strict CSP (YouTube) refuse them.
(async () => {
  const auto = AUTO;
  if (window.__browsellaPip) return auto ? null : void window.__browsellaPip();
  if (document.pictureInPictureElement) return auto ? null : void document.exitPictureInPicture();
  const all = [...document.querySelectorAll('video')].filter(v => v.readyState > 0 && !v.disablePictureInPicture);
  const size = v => v.clientWidth * v.clientHeight;
  const video = all.find(v => !v.paused && !v.ended) ?? (auto ? null : all.sort((a, b) => size(b) - size(a))[0]);
  if (!video) return null;
  const native = () => { if (!auto) video.requestPictureInPicture().catch(() => {}); return null; };
  if (video.mediaKeys) return native();
  let stream, pc;
  try { stream = video.captureStream(); pc = new RTCPeerConnection(); } catch { return native(); }
  // The card is 400 wide: 960 is sharp on a scaled screen and cheap to encode.
  const scale = () => Math.max(1, video.videoWidth / 960);
  const line = pc.addTransceiver(stream.getVideoTracks()[0] ?? 'video',
    { direction: 'sendonly', sendEncodings: [{ maxBitrate: 6e6, scaleResolutionDownBy: scale() }] });
  line.setCodecPreferences(RTCRtpSender.getCapabilities('video').codecs.filter(c => /\/(VP8|rtx)$/i.test(c.mimeType)));
  const channel = pc.createDataChannel('pip'), off = new AbortController(), on = { signal: off.signal };
  const tell = () => {
    if (channel.readyState !== 'open') return;
    const live = video.duration === Infinity;
    channel.send(JSON.stringify({ t: video.currentTime, d: live ? 0 : video.duration || 0, live,
      paused: video.paused || video.ended, volume: video.volume, muted: video.muted }));
  };
  for (const e of ['timeupdate', 'durationchange', 'volumechange', 'play', 'pause', 'ended', 'seeked']) video.addEventListener(e, tell, on);
  // The next video of a playlist is a new track; a quality change is a new size.
  stream.addEventListener('addtrack', e => { if (e.track.kind === 'video') line.sender.replaceTrack(e.track).catch(() => {}); }, on);
  video.addEventListener('resize', () => {
    const p = line.sender.getParameters();
    if (p.encodings?.[0]) { p.encodings[0].scaleResolutionDownBy = scale(); line.sender.setParameters(p).catch(() => {}); }
  }, on);
  channel.onopen = tell;
  channel.onmessage = ({ data }) => {
    const [what, value] = JSON.parse(data);
    if (what === 'play') { if (video.paused || video.ended) video.play().catch(() => {}); else video.pause(); }
    if (what === 'seek' && video.duration !== Infinity) video.currentTime = value;
    if (what === 'volume') { video.volume = value; video.muted = value === 0; }
    if (what === 'mute') { video.muted = !video.muted; if (!video.muted && !video.volume) video.volume = 0.5; }
  };
  // Blacked out by a sheet (it outlasts players that rewrite the element's style) and inline (a video in a shadow root).
  const black = new CSSStyleSheet();
  black.replaceSync('video[data-browsella-pip]{filter:brightness(0)!important}');
  document.adoptedStyleSheets = [...document.adoptedStyleSheets, black];
  video.setAttribute('data-browsella-pip', '');
  const filter = [video.style.getPropertyValue('filter'), video.style.getPropertyPriority('filter')];
  video.style.setProperty('filter', 'brightness(0)', 'important');
  const end = () => {
    if (off.signal.aborted) return;
    off.abort(); delete window.__browsellaPip;
    document.adoptedStyleSheets = document.adoptedStyleSheets.filter(s => s !== black);
    video.removeAttribute('data-browsella-pip');
    video.style.setProperty('filter', ...filter);
    pc.close(); stream.getTracks().forEach(t => t.stop());
  };
  channel.onclose = end;
  addEventListener('pagehide', end, on);
  setTimeout(() => { if (channel.readyState !== 'open') end(); }, 10000);
  end.answer = sdp => pc.setRemoteDescription({ type: 'answer', sdp }).catch(end);
  window.__browsellaPip = end;
  try { await pc.setLocalDescription(); } catch { end(); return null; }
  return { sdp: pc.localDescription.sdp, w: video.videoWidth || 16, h: video.videoHeight || 9 };
})()
