// The window of the settings. The app says how everything is, what can be chosen and with which words; this page shows it,
// asks for the changes and writes no HTML from a text.
'use strict';

const KEPT = 'panel-key';
const FEW = 8;
const TABS = {
  screens: ['tab_screens', screens],
  voice: ['tab_voice', voice],
  drawing: ['tab_drawing', drawing],
  memory: ['tab_memory', memory],
  spending: ['tab_spending', spending],
  general: ['tab_general', general],
};
const ENDS = {
  shut: ['shut_title', 'shut_about'],
  gone: ['gone_title', 'gone_about'],
  moved: ['moved_title', 'moved_about'],
};

let texts = {}, lang = '';
/** What this window got when it came in: what it shows to the app, and what the app shows in each answer. */
let key = '', seal = '';
/** The last state the app gave. */
let last = null, over = false;
/** Of each setting: the last change that was asked for, and how many are on their way. Until they are back, its control shows
 * what the user chose. */
const turns = {}, waiting = {};
/** The rows that say that something takes longer than usual: until it is in place. */
const late = new Set();
let tab = '', updates = [], rows = 0;
/** The lists that are asked for apart: what it has learned, and the screens. */
let learned = null, monitors = null;
/** The drop with the light of each state, as the app paints it. */
const lights = {};
/** The tabs are in a row, and not in a column: the same width as in the style. */
const narrow = matchMedia('(max-width: 720px)');

const $ = id => document.getElementById(id);
const pause = ms => new Promise(done => setTimeout(done, ms));
const t = (name, holes = {}) => (texts[name] ?? '').replace(/\{(\w+)\}/g, (all, hole) => holes[hole] ?? all);
const capital = text => text.charAt(0).toLocaleUpperCase(lang) + text.slice(1);
const plain = text => text.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase();
const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);

/** An element with its properties, its listeners (`onclick`) and its children. */
function el(tag, props = {}, ...children) {
  const e = document.createElement(tag);
  for (const [name, value] of Object.entries(props)) {
    if (value == null) continue;
    if (typeof value === 'function') e.addEventListener(name.slice(2), value);
    else if (name in e) e[name] = value;
    else e.setAttribute(name, value);
  }
  e.append(...children.filter(child => child != null));
  return e;
}

// What is asked of the app.

async function ask(path, body) {
  const options = {headers: {'X-Panel-Key': key}, cache: 'no-store'};
  if (body) {
    options.method = 'POST';
    options.headers['Content-Type'] = 'application/json';
    options.body = JSON.stringify(body);
  }
  try {
    const answer = await fetch(path, options);
    const shown = answer.headers.get('X-Panel-Seal');
    if (!seal || shown === seal) return {...await answer.json(), status: answer.status, seal: shown};
    // The app does not know this window any more, or it is closed and somebody else has its port.
    end(answer.status === 401 ? 'shut' : 'gone');
  } catch { /* Nobody is there. */ }
  return {status: 0};
}

/** The pixels of the drop in that state, asked for once. */
async function pixels(state) {
  try {
    const answer = await fetch('/panel/drop/' + state, {cache: 'no-store'});
    const all = new Uint8ClampedArray(await answer.arrayBuffer());
    if (answer.ok) return new ImageData(all, Math.sqrt(all.length / 4));
  } catch { /* Nobody is there. */ }
  delete lights[state];
}

/** Puts in a drop the light of a state. The one that was there goes little by little. */
async function light(drop, state) {
  if (drop.dataset.light === state) return;
  drop.dataset.light = state;
  const picture = await (lights[state] ??= pixels(state));
  // Another one may have been asked for since.
  if (drop.dataset.light !== state) return;
  // It did not come: the next time, it is asked for again.
  if (!picture) return void delete drop.dataset.light;
  let shown = [...drop.children].find(one => one.dataset.of === state);
  if (!shown) {
    shown = el('canvas', {width: picture.width, height: picture.height, 'data-of': state});
    shown.getContext('2d').putImageData(picture, 0, 0);
    drop.append(shown);
    // From nothing: without this, it would be there at once.
    if (drop.children.length > 1) shown.getBoundingClientRect();
  }
  for (const one of drop.children) one.classList.toggle('on', one === shown);
}

/** Asks for a change and says in its row how it went. What the page shows afterwards is what the app answers. A `value` that
 * starts from the one there is, like one more name for a list, comes as a function; `after` brings what is not in that answer. */
async function change(what, value, row, {meanwhile = '', done = '', after} = {}) {
  waiting[what] = (waiting[what] ?? 0) + 1;
  say(row, meanwhile);
  const turn = async before => {
    // Of the same setting, one at a time: whoever writes two names in a hurry gets both.
    await before;
    // Nothing is told, and still less a key, before the app has shown that it is there.
    let answer = await ask('/panel/state');
    if (answer.status === 200) answer = await ask('/panel/change', {what, value: typeof value === 'function' ? value() : value});
    if (answer.state) await take(answer.state);
    await after?.();
    return answer;
  };
  // All that is forgotten goes to the same file.
  const line = what.startsWith('forget') ? 'forget' : what;
  const answer = await (turns[line] = turn(turns[line]));
  waiting[what]--;
  if (last) show(last);
  say(row, answer.message || (answer.ok ? done : t('failed')), !answer.ok);
  if (answer.error === 'timeout') {
    late.add(row);
    // It can be in place by now.
    const state = await ask('/panel/state');
    if (state.status === 200) await take(state);
  }
  return answer.ok === true;
}

async function take(state) {
  if (state.lang !== lang) await speak();
  if (last && state.now < last.now) return;
  const first = !last;
  last = state;
  if (!$('tabs')) build();
  show(state);
  if (first) begin(state);
}

/** Follows the app: it answers when something changes. */
async function follow() {
  let lost = 0;
  while (!over) {
    const state = await ask('/panel/state' + (last ? `?after=${last.now}` : ''));
    if (state.status === 200) {
      lost = 0;
      if (state.old) return end('moved');
      await take(state);
    } else if (state.status === 503 || ++lost > 3) {
      // It says that it is closing, or it says nothing.
      return end('gone');
    }
    await pause(lost ? 500 : 150);
  }
}

async function speak() {
  const answer = await ask('/panel/texts');
  if (answer.status !== 200) return;
  ({texts, lang} = answer);
  document.documentElement.lang = lang;
  document.title = `${$('brand').textContent} · ${t('settings')}`;
  if ($('tabs')) build();
}

async function start() {
  const ticket = location.hash.slice(1);
  // For when nobody is there any more to ask for it.
  light($('alone-drop'), 'resting');
  // It is good only once, and there is no reason to leave it in sight.
  history.replaceState(null, '', location.pathname);
  await speak();
  const came = ticket ? await ask('/panel/enter', {ticket}) : {};
  // Some browsers let no page keep anything. This one works all the same, until it is loaded again.
  try {
    if (came.key) sessionStorage.setItem(KEPT, `${came.key} ${came.seal}`);
    [key, seal = ''] = (sessionStorage.getItem(KEPT) ?? '').split(' ');
  } catch { /* Nothing is kept. */ }
  if (came.key) ({key, seal} = came);
  // The app can close while its window is still coming in.
  if (!key) return end(ticket && came.status !== 401 ? 'gone' : 'shut');
  monitors = (await ask('/panel/screens')).screens ?? null;
  follow();
}

/** There is nothing to do here any more. A window that the app opened closes; a tab of the browser says why. */
function end(why) {
  over = true;
  // One that never came in stays, to say how to open the settings.
  if (why !== 'shut' || last) window.close();
  const [title, about] = ENDS[why];
  $('alone-title').textContent = t(title);
  $('alone-about').textContent = t(about);
  $('app').hidden = true;
  $('alone').hidden = false;
}

// The page.

function build() {
  const focused = document.activeElement?.id;
  updates = [];
  const tabs = el('div', {id: 'tabs', className: 'tabs', role: 'tablist', 'aria-label': t('settings'), onkeydown: move});
  narrow.onchange = () => tabs.setAttribute('aria-orientation', narrow.matches ? 'horizontal' : 'vertical');
  narrow.onchange();
  const sections = Object.entries(TABS).map(([name, [text, make]]) => {
    const icon = $('icons').content.querySelector('.i-' + name).cloneNode(true);
    icon.setAttribute('aria-hidden', true);
    tabs.append(el('button', {
      id: 'tab-' + name, type: 'button', role: 'tab', 'aria-controls': 'panel-' + name, onclick: () => open(name),
    }, icon, t(text)));
    return el('section', {id: 'panel-' + name, role: 'tabpanel', 'aria-labelledby': 'tab-' + name}, ...make());
  });
  const busy = el('p', {className: 'busy', textContent: t('busy')});
  updates.push(state => { busy.hidden = !state.app.busy; });
  $('nav').replaceChildren(tabs);
  $('set').replaceChildren(busy, ...sections);
  $('side').setAttribute('aria-label', t('state'));
  updates.push(side, state => {
    // What the model writes while it uses the computer is not kept.
    for (const field of document.querySelectorAll('.txt:not([type=search])')) field.readOnly = state.app.busy;
  });
  if (tab) open(tab);
  if (focused) $(focused)?.focus();
}

function show(state) {
  for (const update of updates) update(state);
  if (state.settled) for (const row of late) say(row, '');
}

/** The first time: where to start. */
function begin(state) {
  $('app').hidden = false;
  open(state.key.is === 'none' ? 'spending' : hasScreens() ? 'screens' : 'voice');
  if (state.key.is === 'none') $('c-key').click();
}

function open(name) {
  // From its beginning, however far down the last one was.
  if (tab !== name) scrollTo(0, 0);
  tab = name;
  for (const other of Object.keys(TABS)) {
    const [button, chosen] = [$('tab-' + other), other === name];
    button.setAttribute('aria-selected', chosen);
    button.tabIndex = chosen ? 0 : -1;
    $('panel-' + other).hidden = !chosen;
  }
  $('tab-' + name).scrollIntoView({block: 'nearest', inline: 'nearest'});
  look();
}

/** The arrows go from one tab to the next, in a column or, with little room, in a row. */
function move(event) {
  const shown = Object.keys(TABS).filter(name => !$('tab-' + name).hidden);
  const at = shown.indexOf(tab);
  const to = {ArrowDown: at + 1, ArrowRight: at + 1, ArrowUp: at - 1, ArrowLeft: at - 1, Home: 0, End: shown.length - 1}[event.key];
  if (to === undefined) return;
  event.preventDefault();
  const name = shown[(to + shown.length) % shown.length];
  open(name);
  $('tab-' + name).focus();
}

/** Brings the list of the tab in view, if it is one of those with a list. */
async function look() {
  if (tab === 'memory') {
    const answer = await ask('/panel/memory');
    if (answer.status === 200) learned = answer;
  } else {
    const answer = await ask('/panel/screens');
    if (answer.status === 200) monitors = answer.screens ?? null;
  }
  if (last) show(last);
}

function side(state) {
  const {app, voice} = state;
  const missing = state.key.is === 'none' && !app.paused;
  const [title, how, button, name] = [$('state'), $('how'), $('main'), voice.key_name];
  const said = missing ? t('no_key_title') : app.title;
  // The same words again would be read out loud again.
  if (title.textContent !== said) title.textContent = said;
  title.classList.toggle('long', said.length > 18);
  light($('drop'), missing ? 'resting' : app.light);
  // A part can take its time to stop, or to start: until it does, it is not said that it has.
  how.textContent = !state.settled ? t('settling')
    : app.paused ? t('on_hold')
    : missing ? t('no_key_about')
    : app.trouble ? app.trouble
    : state.key.is === 'test' ? t('simulated_about')
    : voice.hands_free ? t('just_talk')
    : t('hold_and_talk', {key: name});
  // One button, with what makes sense now. The hand that goes to «Stop» pauses the task on its way, and it still says the same.
  const stops = app.stops;
  button.textContent = app.paused ? t('resume') : missing ? t('key_add') : stops ? t('stop') : t('pause');
  button.classList.toggle('strong', app.paused || missing || stops);
  button.classList.toggle('stops', stops && !missing);
  // What fails can be the keyboard, and then Esc stops nothing.
  button.title = app.paused ? t('key_is_free', {key: name}) : missing || app.trouble ? '' : t('esc_stops');
  button.onclick = event => {
    // The second click of a double one was for what it said before.
    if (event.detail > 1) return;
    if (missing) askForKey();
    else if (stops) change('stop', true, {said: $('esc')});
    else change('paused', !app.paused, {said: $('esc')});
  };
  // What went wrong with it stays there until it is read.
  if ($('esc').wrong) return;
  $('esc').textContent = '';
  $('esc').className = 'esc';
}

function askForKey() {
  open('spending');
  $('c-key').click();
}

// The pieces of a tab.

/** A row: what it is, what it means, its control and what happened with the last change. */
function row(name, about, control, {wrap, below, target = control} = {}) {
  const id = 'row-' + ++rows;
  const info = el('p', {id: id + '-about', className: 'about', textContent: about ?? '', hidden: !about});
  const said = el('p', {className: 'said', role: 'status'});
  target?.setAttribute('aria-labelledby', id);
  if (about) target?.setAttribute('aria-describedby', info.id);
  const whole = el('div', {className: wrap ? 'row wrap' : 'row'}, el('div', {}, el('b', {id, textContent: name}), info, ...below ?? [], said), control);
  return Object.assign(whole, {info, said});
}

/** What it means, only when that counts. A screen reader also reads what is hidden. */
function note(row, text, counts) {
  row.info.hidden = !counts;
  row.info.textContent = counts ? text : '';
}

function say(row, text, wrong) {
  const said = row.said;
  late.delete(row);
  clearTimeout(said.timer);
  if (said.id === 'esc') {
    // On the left side only what goes wrong is worth a line.
    said.wrong = Boolean(wrong && text);
    if (said.wrong) {
      said.setAttribute('role', 'alert');
      Object.assign(said, {textContent: text, className: 'esc bad'});
      // What is only late goes when it is in place.
      said.timer = setTimeout(() => { if (!late.has(row)) say(row, ''); }, 10_000);
    } else {
      said.removeAttribute('role');
      if (last) side(last);
    }
    return;
  }
  said.className = wrong ? 'said bad' : 'said';
  said.setAttribute('role', wrong ? 'alert' : 'status');
  said.textContent = text;
  if (text && !wrong) said.timer = setTimeout(() => { said.textContent = ''; }, 6000);
}

function toggle(what, name, about, read, words) {
  const button = el('button', {
    id: 'c-' + what, className: 'sw', type: 'button', role: 'switch', 'aria-checked': false,
    onclick: () => {
      const on = button.getAttribute('aria-checked') !== 'true';
      button.setAttribute('aria-checked', on);
      change(what, on, line, words);
    },
  });
  const line = row(name, about, button);
  updates.push(state => { if (!waiting[what]) button.setAttribute('aria-checked', read(state)); });
  return line;
}

/** A list to choose from; `choices` gives the value and the name of each one. */
function choice(what, name, about, choices, read) {
  let shown = null;
  const list = el('select', {id: 'c-' + what, onchange: () => change(what, shown[list.selectedIndex][0], line)});
  const line = row(name, about, list, {wrap: true});
  updates.push(state => {
    if (waiting[what] && shown) return;
    const now = choices(state);
    if (!same(now, shown)) list.replaceChildren(...now.map(([value, text]) => el('option', {value, textContent: text})));
    shown = now;
    const at = now.findIndex(([value]) => value === read(state));
    // It can be open.
    if (list.selectedIndex !== at) list.selectedIndex = at;
  });
  return line;
}

const head = (title, about) => [el('h2', {textContent: title}), el('p', {className: 'lead', textContent: about})];

/** Small pieces that can be taken away one by one: the list, and how to fill it. After the last one goes `next`. */
function chips(take, next) {
  const list = el('ul', {className: 'chips'});
  let shown = null;
  return [list, names => {
    if (same(names, shown)) return;
    const at = [...list.children].findIndex(one => one.contains(document.activeElement));
    shown = names;
    list.replaceChildren(...names.map(([value, name]) => el('li', {}, name, el('button', {
      type: 'button', textContent: '×', 'aria-label': t('remove', {name}), onclick: () => take(value),
    }))));
    // Whoever goes with the keyboard stays where they were.
    if (at >= 0) (list.children[Math.min(at, names.length - 1)]?.querySelector('button') ?? next).focus();
  }];
}

// The tabs.

const hasScreens = () => monitors !== null && (monitors.length > 1 || monitors.some(m => !m.seen));

function screens() {
  const map = el('div', {className: 'map'});
  const said = el('p', {className: 'said', role: 'status'});
  let shown = null;
  updates.push(() => {
    $('tab-screens').hidden = !hasScreens();
    if (tab === 'screens' && !hasScreens()) open('voice');
    if (!hasScreens() || same(monitors, shown)) return;
    const focused = document.activeElement?.id;
    shown = monitors;
    const edge = (pick, at) => pick(...shown.map(at));
    const [left, top] = [edge(Math.min, m => m.at[0]), edge(Math.min, m => m.at[1])];
    const width = edge(Math.max, m => m.at[0] + m.at[2]) - left, height = edge(Math.max, m => m.at[1] + m.at[3]) - top;
    map.style.aspectRatio = `${width} / ${height}`;
    map.style.width = `${Math.round(230 * width / height)}px`;
    map.replaceChildren(...shown.map((m, i) => {
      const size = `${m.pixels[0]} × ${m.pixels[1]}`;
      const parts = [m.name, size, m.seen ? '' : t('screen_unseen'), m.pointer ? t('screen_pointer') : ''];
      const screen = el('button', {
        id: 'screen-' + i, className: 'mon', type: 'button', 'aria-pressed': m.seen, 'aria-label': parts.filter(Boolean).join('. '), title: m.model,
        onclick: () => change('screen', {id: m.id, seen: !m.seen}, {said}, {after: look}),
      }, el('b', {textContent: m.name}), el('small', {textContent: m.seen ? size : t('screen_unseen')}));
      const [x, y, w, h] = [(m.at[0] - left) / width, (m.at[1] - top) / height, m.at[2] / width, m.at[3] / height];
      Object.assign(screen.style, {
        left: `calc(${x * 100}% + 3px)`, top: `calc(${y * 100}% + 3px)`, width: `calc(${w * 100}% - 6px)`, height: `calc(${h * 100}% - 6px)`,
      });
      if (m.pointer && m.seen) {
        const here = el('span', {className: 'drop', 'aria-hidden': true});
        light(here, 'idle');
        screen.append(here);
      }
      return screen;
    }));
    if (focused?.startsWith('screen-')) $(focused)?.focus();
  });
  const places = state => {
    const list = [['usual', t('open_usual')], ['pointer', t('open_pointer')], ...(monitors ?? []).map(m => [m.id, m.name])];
    if (!list.some(([id]) => id === state.open_on)) list.push([state.open_on, t('open_gone', {name: state.open_on})]);
    return list;
  };
  return [...head(t('screens_title'), t('screens_about')), map, said, choice('open_on', t('open_on'), t('open_on_about'), places, s => s.open_on)];
}

function voice() {
  const names = new Intl.DisplayNames([lang], {type: 'language'});
  const nameOf = code => capital(names.of(code) ?? code);

  // With a button: going through a list with the keyboard chooses everything on the way.
  const others = el('select', {id: 'c-voice_languages', 'aria-label': t('add_language')});
  const another = el('form', {className: 'add', onsubmit: event => {
    event.preventDefault();
    const chosen = others.value;
    others.focus();
    if (!chosen) return;
    others.selectedIndex = 0;
    speaks(now => [...now, chosen]);
  }}, others, el('button', {className: 'btn', textContent: t('add'), 'aria-label': `${t('add')}: ${t('languages')}`}));
  const [spoken, speak] = chips(code => speaks(now => now.filter(l => l !== code)), others);
  const languages = row(t('languages'), t('languages_auto'), null, {below: [spoken, another]});
  const speaks = next => change('voice_languages', () => next(last.voice.languages), languages);
  let left = null;
  updates.push(({voice: v}) => {
    languages.info.hidden = !v.auto;
    languages.info.textContent = v.languages.length ? t('languages_auto') : t('languages_any');
    speak(v.languages.map(code => [code, nameOf(code)]));
    const now = v.all_languages.filter(code => !v.languages.includes(code)).map(code => [code, nameOf(code)]);
    now.sort((a, b) => a[1].localeCompare(b[1], lang));
    if (same(now, left)) return;
    const chosen = others.value;
    others.replaceChildren(...[['', t('add_language')], ...now].map(([value, text]) => el('option', {value, textContent: text})));
    others.value = now.some(([code]) => code === chosen) ? chosen : '';
    left = now;
  });

  const word = el('input', {id: 'c-words', className: 'txt', maxLength: 60, autocomplete: 'off', placeholder: t('new_word'), 'aria-label': t('new_word')});
  const [known, know] = chips(gone => change('words', () => last.voice.words.filter(w => w !== gone), words), word);
  const add = el('form', {className: 'add', onsubmit: async event => {
    event.preventDefault();
    const name = word.value.trim();
    word.focus();
    if (!name) return;
    // The next one can be written at once. One that is not kept comes back, if nothing has been written since.
    word.value = '';
    if (!await change('words', () => [...last.voice.words, name], words) && !word.value) word.value = name;
  }}, word, el('button', {className: 'btn', textContent: t('add'), 'aria-label': `${t('add')}: ${t('words')}`}));
  const words = row(t('words'), t('words_about'), null, {below: [known, add]});
  updates.push(({voice: v}) => know(v.words.map(w => [w, w])));

  const hold = choice('talk_key', t('talk_key'), t('talk_key_pause'), s => s.voice.keys, s => s.voice.key);
  updates.push(({voice: v}) => note(hold, t('talk_key_pause'), v.key === 'pause'));
  const free = toggle('hands_free', t('hands_free'), t('hands_free_about'), s => s.voice.hands_free);
  updates.push(({app, voice: v}) => {
    free.info.textContent = app.paused && v.hands_free ? t('hands_free_later') : t('hands_free_about');
  });
  return [
    ...head(t('voice_title'), t('voice_about')), hold, free, languages, words,
  ];
}

function drawing() {
  const sample = el('div', {className: 'draw'}, $('sample').content.cloneNode(true));
  sample.querySelector('.on-thing').textContent = t('sample_button');
  sample.querySelector('.word').textContent = t('sample_mark');

  const colors = el('div', {className: 'colors', role: 'radiogroup'});
  const color = row(t('color'), null, colors, {wrap: true});
  const width = el('input', {
    id: 'c-mark_width', type: 'range', min: 2, max: 11, step: 0.5,
    oninput: () => {
      moving = true;
      sample.style.setProperty('--width', width.value);
    },
    onchange: () => {
      moving = false;
      change('mark_width', width.valueAsNumber, thick);
    },
    // Let go where it was, nothing changes.
    onblur: () => { moving = false; },
  });
  const thick = row(t('width'), null, width, {wrap: true});
  let shown = null, moving = false;
  updates.push(({pen}) => {
    sample.style.setProperty('--pen', pen.rgb);
    if (!moving && !waiting.mark_width) {
      sample.style.setProperty('--width', pen.width);
      width.value = pen.width;
    }
    // One written by hand in the file is one more.
    const all = pen.colors.some(([name]) => name === pen.color) ? pen.colors : [...pen.colors, [pen.color, pen.rgb]];
    if (!same(all, shown)) {
      shown = all;
      colors.replaceChildren(...all.map(([name, rgb]) => {
        // The title is also its name for a screen reader.
        const one = el('input', {type: 'radio', name: 'color', value: name, title: t(name) || rgb, onchange: () => change('mark_color', name, color)});
        one.style.setProperty('--color', rgb);
        return one;
      }));
    }
    if (!waiting.mark_color) for (const one of colors.children) one.checked = one.value === pen.color;
  });
  const follow = toggle('mark_follow', t('mark_follow'), t('mark_follow_about'), s => s.pen.follows);
  const said = el('p', {className: 'about', textContent: t('drawing_by_voice')});
  return [...head(t('drawing_title'), t('drawing_about')), sample, color, thick, follow, said];
}

function memory() {
  const title = el('h2', {textContent: t('memory_title'), tabIndex: -1});
  const said = el('p', {className: 'said', role: 'status'});
  const find = el('input', {className: 'txt find', type: 'search', placeholder: t('find'), 'aria-label': t('find'), oninput: () => list()});
  const [recipes, facts, lessons] = [el('ul', {className: 'know'}), el('ul', {className: 'know'}), el('ul', {className: 'know'})];
  const none = el('p', {className: 'none'});
  const more = el('button', {className: 'btn more', type: 'button', onclick: () => {
    const next = recipes.children.length;
    all = true;
    list();
    recipes.children[next]?.querySelector('button').focus();
  }});
  const [programs, advice] = [[t('programs'), facts], [t('advice'), lessons]].map(([text, items]) => el('details', {}, el('summary', {textContent: text}), items));
  let all = false, shown = null;

  // Whoever goes with the keyboard stays where they were, also when the list is another one: each button says what it is for.
  const go = (items, of) => ([...items.querySelectorAll('button')].find(button => button.dataset.of === of) ?? title).focus();
  const fill = (items, lines) => {
    const here = items.contains(document.activeElement) ? document.activeElement.dataset.of : null;
    items.replaceChildren(...lines);
    if (here !== null) go(items, here);
  };
  /** One of the things it knows, and the button that makes it forget it. */
  const item = (name, tag, what, value, own) => {
    const button = el('button', {className: 'btn', type: 'button', textContent: t('forget'), 'aria-label': t('forget_one', {name}), 'data-of': value, onclick: async () => {
      const line = button.closest('li'), items = line.parentNode;
      const next = (line.nextElementSibling ?? line.previousElementSibling)?.querySelector('button').dataset.of;
      if (!await change(what, value, {said}, {done: t('forgotten')})) return;
      // Whoever is writing by now stays there: on the next button, a space would forget another one.
      const at = document.activeElement, is_here = at === document.body || at?.dataset.of === value;
      line.remove();
      if (is_here) go(items, next);
      look();
    }});
    return el('li', {className: 'row'}, el('div', {}, el('b', {textContent: name}), tag && el('p', {className: own ? 'tag own' : 'tag', textContent: tag})), button);
  };
  const list = () => {
    const words = plain(find.value).split(/\s+/).filter(Boolean);
    const named = shown.recipes.map(r => ({...r, name: capital(r.name.replace(/\{[^}]*\}/g, '…'))}));
    const found = named.filter(r => words.every(w => plain(r.name + ' ' + r.app).includes(w)));
    // What it learned with the user, first.
    found.sort((a, b) => a.factory - b.factory);
    const few = all || words.length || found.length <= FEW + 2 ? found : found.slice(0, FEW);
    fill(recipes, few.map(r => {
      const from = r.factory ? t('built_in') : t('learned_here');
      return item(r.name, r.app ? `${from} · ${capital(r.app)}` : from, 'forget_recipe', r.id, !r.factory);
    }));
    find.hidden = named.length <= FEW;
    more.hidden = few.length === found.length;
    more.textContent = t('show_more', {count: found.length - few.length});
    none.hidden = found.length > 0;
    none.textContent = named.length ? t('find_nothing') : t('memory_empty');
  };
  updates.push(() => {
    if (!learned || same(learned, shown)) return;
    shown = learned;
    list();
    fill(facts, shown.facts.map(f => item(capital(f.app), f.text, 'forget_fact', f.id)));
    fill(lessons, shown.lessons.map(l => item(l, null, 'forget_lesson', l)));
    programs.hidden = !shown.facts.length;
    advice.hidden = !shown.lessons.length;
  });

  const forget = el('button', {
    id: 'c-forget_asked', className: 'btn', type: 'button', textContent: t('forget_all'),
    onclick: () => change('forget_asked', true, asked, {done: t('forgotten'), after: look}),
  });
  const asked = row(t('asked'), t('asked_about'), forget, {wrap: true});
  // The name of the button says what it forgets.
  forget.setAttribute('aria-label', `${t('forget_all')}: ${t('asked')}`);
  forget.removeAttribute('aria-labelledby');
  const catalog = toggle('catalog', t('catalog'), null, () => learned?.catalog === true, {after: look});
  let mark = null;
  updates.push(state => {
    catalog.hidden = typeof learned?.catalog !== 'boolean';
    const empty = learned?.asked === 0;
    forget.disabled = empty;
    asked.info.textContent = empty ? t('asked_nothing') : t('asked_about');
    if (tab === 'memory' && mark !== null && mark !== state.memory.mark) look();
    mark = state.memory.mark;
  });
  return [
    title, el('p', {className: 'lead', textContent: t('memory_about')}), find, said, recipes, none, more, programs, advice,
    toggle('memory', t('learn'), t('learn_about'), s => s.memory.on), catalog, asked,
  ];
}

function spending() {
  const money = new Intl.NumberFormat(lang, {style: 'currency', currency: 'USD', currencyDisplay: 'narrowSymbol'});
  const amount = new Intl.NumberFormat(lang, {maximumFractionDigits: 2, useGrouping: false});
  const [spent, of] = [el('p', {className: 'big'}), el('p', {className: 'of'})];
  const part = el('i');
  const bar = el('div', {className: 'bar', 'aria-hidden': true}, part);
  const field = el('input', {
    id: 'c-limit', className: 'txt money', inputMode: 'decimal', autocomplete: 'off',
    onchange: async () => {
      const written = field.value;
      // It is seen as it was kept, unless something else has been written since.
      if (await change('limit', written, limit, {done: t('saved')}) && field.value === written) field.value = amount.format(last.spending.limit);
    },
  });
  const sides = lang === 'en' ? ['$', field] : [field, '$'];
  const limit = row(t('limit'), t('limit_about'), el('div', {className: 'pair'}, ...sides), {target: field});
  updates.push(({spending: s}) => {
    spent.textContent = money.format(s.total);
    of.textContent = s.limit > 0 ? t('spent_of', {limit: money.format(s.limit)}) : t('spent_free');
    bar.hidden = !(s.limit > 0);
    const share = s.limit > 0 ? Math.min(1, s.total / s.limit) : 0;
    part.style.width = `${share * 100}%`;
    bar.classList.toggle('full', share === 1);
    if (!waiting.limit && document.activeElement !== field) field.value = amount.format(s.limit);
  });

  // It is hidden like a password, but it is not one: the browser would offer to keep it.
  const hides = CSS.supports('-webkit-text-security', 'disc');
  const written = el('input', {
    id: 'c-new-key', className: 'txt secret', type: hides ? 'text' : 'password', maxLength: 400, autocomplete: 'off', spellcheck: false,
    autocapitalize: 'off', placeholder: 'sk-…', 'aria-label': t('key_new'),
  });
  const save = el('button', {className: 'btn strong', textContent: t('save')});
  const leave = el('button', {className: 'btn', type: 'button', textContent: t('cancel'), onclick: () => edit(false)});
  const edit = on => {
    // Once it is on its way there is no going back: the app keeps it if OpenAI takes it.
    if (waiting.key) return;
    form.hidden = !on;
    written.value = '';
    (on ? written : button).focus();
    say(whole, '');
  };
  const form = el('form', {
    className: 'form', hidden: true,
    onkeydown: event => { if (event.key === 'Escape') edit(false); },
    onsubmit: async event => {
      event.preventDefault();
      const value = written.value;
      if (!value.trim()) return written.focus();
      written.value = '';
      save.disabled = leave.disabled = true;
      const kept = await change('key', value, whole, {meanwhile: t('checking')});
      save.disabled = leave.disabled = false;
      if (kept) form.hidden = true;
      (kept ? button : written).focus();
    },
  }, el('p', {className: 'about', textContent: t('key_about')}), written, save, leave);
  const button = el('button', {id: 'c-key', className: 'btn', type: 'button', onclick: () => edit(true)});
  const whole = row(t('key'), ' ', button, {wrap: true, below: [form]});
  button.removeAttribute('aria-labelledby');
  updates.push(({key: k}) => {
    whole.info.textContent = {none: t('key_none'), kept: k.sealed ? t('key_sealed') : t('key_private'), env: t('key_env'), test: t('key_test')}[k.is];
    button.textContent = k.is === 'none' ? t('key_add') : t('key_change');
    button.hidden = k.is === 'env' || k.is === 'test';
  });
  return [...head(t('spending_title'), t('spending_about')), spent, of, bar, limit, whole];
}

function general() {
  const about = el('p', {className: 'lead'});
  const autostart = toggle('autostart', t('autostart'), t('autostart_about'), s => s.general.autostart);
  updates.push(({version, general: g}) => {
    about.textContent = t('version', {version});
    // Where the desktop opens nothing by itself, the switch would do nothing.
    $('c-autostart').hidden = !!g.by_hand;
    // Only once: whoever is copying it keeps it selected.
    if (g.by_hand && !autostart.info.querySelector('code')) {
      const [before, after] = t('autostart_alone').split('{command}');
      autostart.info.replaceChildren(before, el('code', {textContent: g.by_hand}), after);
    }
  });
  const drops = () => [['yes', t('drop_moving')], ['still', t('drop_still')], ['no', t('drop_hidden')]];
  const cursor = toggle('cursor', t('cursor'), t('cursor_about'), s => s.general.cursor === true);
  updates.push(({general: g}) => { cursor.hidden = g.cursor === null; });
  // Each language with its own name, for whoever does not understand this one.
  const tongues = () => [['auto', t('language_auto')], ['es', 'Español'], ['en', 'English']];
  const tongue = choice('language', t('language'), t('language_env'), tongues, s => s.general.language);
  updates.push(({general: g}) => {
    note(tongue, t('language_env'), g.language_env);
    $('c-language').disabled = g.language_env;
  });
  return [
    el('h2', {textContent: t('general_title')}), about, autostart,
    choice('drop', t('drop'), t('drop_about'), drops, s => s.general.drop),
    cursor,
    choice('steps', t('steps'), t('steps_about'), s => s.general.steps_choices, s => s.general.steps),
    tongue,
  ];
}

// Another ticket for this same window, and what may have changed while nobody looked.
addEventListener('hashchange', () => { if (location.hash.length > 1) location.reload(); });
addEventListener('focus', () => { if (last && !over) look(); });
// A screen that is plugged in, or the pointer that goes to another one, tells nobody.
setInterval(() => { if (!over && tab === 'screens' && document.hasFocus()) look(); }, 4000);
start();
