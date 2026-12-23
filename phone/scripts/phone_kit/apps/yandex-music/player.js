const el = (id) => document.getElementById(id);
const ru = navigator.language.toLowerCase().startsWith('ru');
const msg = {
  connecting: ru ? 'Подключение к радио…' : 'Connecting to radio…',
  unavailable: ru ? 'Запустите Яндекс Музыку на ПК' : 'Open Yandex Music on your PC',
  tune: ru ? 'Нажмите ▶ для включения музыки' : 'Press ▶ to play music',
  tuning: ru ? 'Включаем музыку…' : 'Tuning in…',
  no_receiver: ru ? 'Сядьте в машину или наденьте наушники' : 'Enter a car or equip earbuds',
  receiver_unknown: ru ? 'Не удалось проверить наушники или машину' : 'Could not check the headphones or vehicle',
  switching: ru ? 'Переключаем трек…' : 'Changing track…',
  pausing: ru ? 'Ставим на паузу…' : 'Pausing…',
  playing_pending: ru ? 'Запускаем воспроизведение…' : 'Starting playback…',
  unresponsive: ru ? 'Яндекс Музыка не ответила. Повторите' : 'Yandex Music did not respond. Retry',
  timeout: ru ? 'Радио не ответило. Попробуйте снова' : 'Radio did not respond. Try again',
  unsupported: ru ? 'Прямое включение недоступно' : 'Direct tuning unavailable',
  ready: ru ? 'Воспроизведение через игру' : 'Playing through the game',
  paused: ru ? 'На паузе' : 'Paused',
  disconnected: ru ? 'Радиомод недоступен' : 'Radio mod unavailable',
};
let state = null;
let coverId = '';
let pending = null;
let serial = 0;
let lastProgress = null;
let fetchingCover = false;
let refreshTimer = null;
let refreshing = false;

const resetPalette = () => {
  const style = document.documentElement.style;
  for (const key of ['--accent','--top','--bottom','--muted']) style.removeProperty(key);
};

// Pick a dominant hue from the cover, weighted towards colour over grey and black.
// Keep the surrounding UI dark and the accent light enough for legible controls.
function palette(pixels) {
  const bins = Array.from({length: 24}, () => ({weight: 0, saturation: 0}));
  for (let y = 2; y < 256; y += 6) for (let x = 2; x < 256; x += 6) {
    const i = (y * 256 + x) * 4;
    if (pixels[i+3] < 128) continue;
    const r = pixels[i]/255, g = pixels[i+1]/255, b = pixels[i+2]/255;
    const hi = Math.max(r,g,b), lo = Math.min(r,g,b), chroma = hi-lo;
    const light = (hi+lo)/2;
    if (chroma < 0.045 || light < 0.06 || light > 0.95) continue;
    const saturation = chroma / (1 - Math.abs(2*light-1));
    if (saturation < .13) continue;
    const hue = 60 * (hi === r ? (g-b)/chroma : hi === g ? (b-r)/chroma + 2 : (r-g)/chroma + 4);
    const bin = bins[Math.floor((hue + 360) % 360 / 15)];
    const weight = chroma * (0.25 + saturation);
    bin.weight += weight;
    bin.saturation += saturation * weight;
  }
  const best = bins.reduce((winner, bin, index) => bin.weight > bins[winner].weight ? index : winner, 0);
  const selected = bins[best];
  const hue = best*15 + 7.5;
  const s = selected.weight > 1 ? Math.min(88, Math.max(32, selected.saturation/selected.weight*100)) : 0;
  const style = document.documentElement.style;
  style.setProperty('--accent', `hsl(${hue} ${s}% ${s ? 70 : 83}%)`);
  style.setProperty('--top', `hsl(${hue} ${s*.55}% 23%)`);
  style.setProperty('--bottom', `hsl(${hue} ${s*.28}% 8%)`);
  style.setProperty('--muted', `hsl(${hue} ${s*.20}% 79%)`);
}

const time = (ms) => {
  if (!Number.isFinite(ms) || ms < 0) return '—:—';
  const seconds = Math.max(0, Math.floor(ms / 1000));
  return Math.floor(seconds / 60) + ':' + String(seconds % 60).padStart(2, '0');
};

function setText(id, value) { if (el(id).textContent !== value) el(id).textContent = value; }
function setAttr(id, key, value) { if (el(id).getAttribute(key) !== value) el(id).setAttribute(key, value); }
function disable(id, value) { if (el(id).disabled !== value) el(id).disabled = value; }
function hideCover(value) { if (el('cover').hidden !== value) el('cover').hidden = value; }

function show(next) {
  state = next;
  const online = next && Date.now() - next.updated < 3500;
  const available = online && next.available;
  const tuned = available && next.tuned;
  setText('title', available && next.title || 'Yandex Music');
  setText('artist', available && next.artist || '—');
  setText('position', time(available ? next.position_ms : -1));
  setText('duration', time(available ? next.duration_ms : -1));
  const fraction = available && next.duration_ms > 0 ? Math.floor(next.position_ms / 1000) * 1000 / next.duration_ms : 0;
  const width = Math.max(0, Math.min(1, fraction)) * 100;
  const style = width.toFixed(2) + '%';
  if (lastProgress !== style) { el('progress').style.width = style; lastProgress = style; }
  if (pending && (next?.ack === pending.id || Date.now() > pending.expires || next?.session !== pending.session)) pending = null;
  const playing = tuned && (next.playing || next.want_play && ['switching','playing_pending'].includes(next.control));
  const visualPlaying = pending?.name === 'pause' ? false : pending?.name === 'play' && tuned ? true : playing;
  setAttr('play-symbol','d', visualPlaying ? 'M7 5h4v14H7zM14 5h4v14h-4z' : 'M8 5v14l11-7z');
  setAttr('play','aria-label', visualPlaying ? 'Pause' : 'Play');
  const activating = pending?.name === 'play' || ['pending','sent'].includes(next?.activation);
  const failed = (['no_receiver','receiver_unknown','timeout','unsupported'].includes(next?.activation) || next?.control === 'unresponsive') && !activating;
  disable('previous', !tuned);
  disable('next', !tuned);
  disable('play', !available);
  setAttr('previous','aria-busy', String(pending?.name === 'previous'));
  setAttr('next','aria-busy', String(pending?.name === 'next'));
  setAttr('play','aria-busy', String(Boolean(activating || pending?.name === 'pause')));
  setAttr('notice','data-error', String(Boolean(available && failed)));
  setText('notice', !online ? msg.disconnected : !available ? msg.unavailable : activating ? msg.tuning : pending?.name === 'pause' ? msg.pausing : pending ? msg.switching : msg[next.activation] || msg[next.control] || (!tuned ? msg.tune : playing ? msg.ready : msg.paused));
  if ((!available || !next.cover_id) && coverId) { hideCover(true); coverId = ''; resetPalette(); }
}

async function updateCover(id) {
  if (!id || id === coverId || fetchingCover) return;
  fetchingCover = true;
  try {
    const text = await phone.call('file.read', 'cover');
    const cover = JSON.parse(text || 'null');
    if (!cover || cover.id !== id || state?.cover_id !== id || cover.rgba?.length !== 256 * 256 * 8) return;
    const pixels = new Uint8ClampedArray(256 * 256 * 4);
    const nibble = c => c <= 57 ? c - 48 : c - 87;
    for (let i = 0; i < pixels.length; ++i) pixels[i] = (nibble(cover.rgba.charCodeAt(i*2)) << 4) | nibble(cover.rgba.charCodeAt(i*2+1));
    el('cover').getContext('2d').putImageData(new ImageData(pixels, 256, 256), 0, 0);
    palette(pixels);
    coverId = id;
    hideCover(false);
  } catch (_) { /* A file replacement can race with the read; retry on the next state poll. */ }
  finally { fetchingCover = false; }
}

async function refresh() {
  if (refreshing) return;
  clearTimeout(refreshTimer);
  refreshing = true;
  try {
    const text = await phone.call('file.read', 'state');
    const next = JSON.parse(text || 'null');
    show(next);
    if (next?.available && Date.now() - next.updated < 3500) {
      void updateCover(next.cover_id);
    }
  } catch (_) {
    show(null);
  } finally {
    refreshing = false;
    refreshTimer = setTimeout(refresh, pending || ['pending','sent'].includes(state?.activation) ? 80 : 200);
  }
}

async function command(name) {
  if (!state?.available || (!state.tuned && name !== 'play') || pending || Date.now() - state.updated > 3500) return;
  if (['pending','sent'].includes(state.activation)) return;
  const id = Date.now() + '-' + (++serial);
  pending = { id, name, session:state.session, expires:Date.now() + 6000 };
  show(state);
  try { await phone.call('file.write','command',JSON.stringify({session:state.session,id,command:name})); void refresh(); }
  catch (_) { pending = null; show(state); }
}

el('previous').onclick = () => command('previous');
el('next').onclick = () => command('next');
el('play').onclick = () => command(state?.tuned && (state.playing || state.want_play && ['switching','playing_pending'].includes(state.control)) ? 'pause' : 'play');
// Modified phone-kit hosts capture this app only when something visible changes.
new MutationObserver(() => phone.emit('frame-dirty', null)).observe(document.documentElement, {
  subtree:true, childList:true, characterData:true, attributes:true,
  attributeFilter:['class','style','hidden','disabled','aria-busy','data-error']
});
el('notice').textContent = msg.connecting;
refresh();
