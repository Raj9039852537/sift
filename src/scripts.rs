/// Builds the complete document-start injection script for a web page tab.
/// Combines Search's Shield cosmetic CSS, YouTube pre-roll & ad scrubber,
/// Curtain element hider + selector picker, Dusk auto-darkener, custom site CSS,
/// Reader mode + Markdown helper, Picture-in-Picture, Password Vault bridge,
/// Find-in-Page helper, and custom Context Menu event extractor.
#[allow(clippy::too_many_arguments)]
pub fn build_page_init_script(
    tab_id: &str,
    shield_css: &str,
    youtube_adblock: bool,
    curtain_css: &str,
    site_css: &str,
    dusk_active: bool,
    backspace_back: bool,
    shaping_hide: bool,
) -> String {
    let shield_lit = serde_json::to_string(shield_css).unwrap_or_else(|_| "\"\"".into());
    let curtain_lit = serde_json::to_string(curtain_css).unwrap_or_else(|_| "\"\"".into());
    let site_lit = serde_json::to_string(site_css).unwrap_or_else(|_| "\"\"".into());
    let tab_lit = serde_json::to_string(tab_id).unwrap_or_else(|_| "\"\"".into());

    let yt_block = if youtube_adblock { YOUTUBE_ADBLOCK_JS } else { "" };
    let dusk_block = if dusk_active { DUSK_JS } else { "" };

    format!(
        r#"(function() {{
  if (window.__siftInstalled) return;
  window.__siftInstalled = true;
  const TAB_ID = {tab_lit};
  const post = (obj) => {{
    try {{ window.chrome.webview.postMessage(JSON.stringify(Object.assign({{ tabId: TAB_ID }}, obj))); }} catch (e) {{}}
  }};

  window.__officeSheet = function(id, css) {{
    if (!css) {{
      var old = document.getElementById(id);
      if (old) old.textContent = '';
      if (window.__officeSheets && window.__officeSheets[id]) window.__officeSheets[id].replaceSync('');
      return;
    }}
    var all = window.__officeSheets || (window.__officeSheets = {{}});
    try {{
      var made = all[id] || (all[id] = new CSSStyleSheet());
      made.replaceSync(css);
      var adopted = document.adoptedStyleSheets;
      if (adopted.indexOf(made) < 0) document.adoptedStyleSheets = adopted.concat([made]);
      return;
    }} catch (e) {{}}
    var s = document.getElementById(id);
    if (!s) {{
      s = document.createElement('style');
      s.id = id;
      (document.head || document.documentElement).appendChild(s);
    }}
    s.textContent = css;
  }};

  {CURTAIN_MARKS_JS}

  window.__officeSheet('office-shield', {shield_lit});
  window.__officeSheet('office-veil', {curtain_lit});
  window.__officeGuard({curtain_lit});
  window.__officeSheet('office-site-style', {site_lit});

  {yt_block}
  {dusk_block}
  {CURTAIN_PICKER_JS}
  window.__siftShaping = {shaping_hide};
  {READER_JS}
  {PAGE_HELPERS_JS}

  // Dirty form input tracking so tab sleeping never drops unsaved typing
  document.addEventListener('input', function(e) {{
    var t = e.target;
    if (t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.isContentEditable)) {{
      post({{ type: 'dirtyInput', dirty: true }});
    }}
  }}, true);

  // Hover link preview URL status
  var lastHref = '';
  document.addEventListener('mouseover', function(e) {{
    var a = e.target && e.target.closest ? e.target.closest('a[href]') : null;
    var href = a ? a.href : '';
    if (href !== lastHref) {{
      lastHref = href;
      post({{ type: 'hoverLink', url: href }});
    }}
  }}, true);

  // Alt-click Split View & Shift-click Peek link modifiers
  document.addEventListener('click', function(e) {{
    var a = e.target && e.target.closest ? e.target.closest('a[href]') : null;
    if (!a || !a.href || a.href.startsWith('javascript:')) return;
    if (e.altKey && !e.ctrlKey && !e.shiftKey) {{
      e.preventDefault(); e.stopPropagation();
      post({{ type: 'openSplitLink', url: a.href }});
    }} else if (e.shiftKey && !e.ctrlKey && !e.altKey) {{
      e.preventDefault(); e.stopPropagation();
      post({{ type: 'peekLink', url: a.href }});
    }}
  }}, true);

  // Replace native Edge right-click menu with Sift's clean custom menu
  document.addEventListener('contextmenu', function(e) {{
    if (window.__officeVeil && window.__officeVeil.isLive()) return;
    e.preventDefault();
    var target = e.target;
    var a = target && target.closest ? target.closest('a[href]') : null;
    var img = target && target.closest ? target.closest('img[src]') : null;
    var vid = target && target.closest ? target.closest('video[src]') : null;
    var sel = '';
    try {{ sel = (window.getSelection() || '').toString().trim(); }} catch (err) {{}}
    var tag = (target && target.tagName) || '';
    var isEditable = tag === 'INPUT' || tag === 'TEXTAREA' || !!(target && target.isContentEditable);
    window.__siftLastContextEl = target;
    post({{
      type: 'pageContextMenu',
      x: Math.round(e.clientX),
      y: Math.round(e.clientY),
      href: a ? a.href : '',
      mediaSrc: img ? img.src : (vid ? (vid.currentSrc || vid.src) : ''),
      mediaKind: img ? 'image' : (vid ? 'video' : ''),
      selection: sel.slice(0, 300),
      isEditable: isEditable
    }});
  }}, false);

  // Password Vault capture & autofill prompt triggers
  document.addEventListener('submit', function(e) {{
    var form = e.target;
    if (!form || !form.querySelector) return;
    var pw = form.querySelector('input[type="password"]');
    if (!pw || !pw.value) return;
    var userEl = form.querySelector('input[type="email"],input[name*="user" i],input[name*="mail" i],input[name*="login" i],input[type="text"]');
    post({{
      type: 'credentialCapture',
      host: location.hostname,
      username: userEl ? (userEl.value || '') : '',
      password: pw.value
    }});
  }}, true);

  function classifyInput(el) {{
    if (!el || el.tagName !== 'INPUT') return null;
    var t = (el.type || 'text').toLowerCase();
    if (/^(hidden|submit|button|reset|checkbox|radio|file|image|range|color)$/.test(t)) return null;
    if (t === 'password') return 'password';
    var ac = (el.autocomplete || '').toLowerCase();
    var meta = ((el.name || '') + ' ' + (el.id || '') + ' ' + (el.placeholder || '') + ' ' + ac).toLowerCase();
    if (/cc-number|cardnumber|card.?num/.test(meta)) return 'cardNumber';
    if (/cc-name|cardholder|name.?on.?card/.test(meta)) return 'cardHolder';
    if (/cc-exp|exp.?date|expir/.test(meta)) return 'cardExp';
    if (/username|user.?id|login/.test(meta)) return 'username';
    if (t === 'email' || /\bemail\b|e-mail/.test(meta)) return 'email';
    if (t === 'tel' || /phone|mobile|tel/.test(meta)) return 'phone';
    if (/postal|zip/.test(meta)) return 'zip';
    if (/street|address-line1|addr/.test(meta)) return 'street';
    if (/address-level2|\bcity\b/.test(meta)) return 'city';
    if (/address-level1|\bstate\b|province/.test(meta)) return 'state';
    if (/country/.test(meta)) return 'country';
    if (/full.?name|your.?name|\bfname\b|\blname\b/.test(meta)) return 'name';
    return null;
  }}

  var activeAnchorEl = null, blurTimer = null;
  function sendAnchor(el) {{
    var kind = classifyInput(el);
    if (!kind) return;
    var r = el.getBoundingClientRect();
    if (r.width < 20 || r.height < 12) return;
    activeAnchorEl = el;
    post({{
      type: 'inputAnchor',
      kind: kind,
      host: location.hostname,
      rect: {{ left: Math.round(r.left), top: Math.round(r.top), right: Math.round(r.right), bottom: Math.round(r.bottom), width: Math.round(r.width), height: Math.round(r.height) }}
    }});
  }}
  document.addEventListener('focusin', function(e) {{
    if (blurTimer) {{ clearTimeout(blurTimer); blurTimer = null; }}
    var el = e.target;
    if (classifyInput(el)) sendAnchor(el);
    else {{ activeAnchorEl = null; post({{ type: 'inputAnchorClear' }}); }}
  }}, true);
  document.addEventListener('focusout', function() {{
    if (blurTimer) clearTimeout(blurTimer);
    blurTimer = setTimeout(function() {{
      activeAnchorEl = null;
      post({{ type: 'inputAnchorClear' }});
    }}, 160);
  }}, true);
  window.addEventListener('scroll', function() {{
    if (activeAnchorEl && document.activeElement === activeAnchorEl) sendAnchor(activeAnchorEl);
  }}, true);

  // Keyboard fallback & Backspace navigation inside document
  window.__siftPost = post;
  document.addEventListener('keydown', function(e) {{
    if (e.key === 'Escape') {{
      if (window.__officeVeil && window.__officeVeil.isLive()) {{
        e.preventDefault(); e.stopPropagation();
        window.__officeVeil.off();
        return;
      }}
      post({{ type: 'escapePressed' }});
      return;
    }}
    if ({backspace_back} && e.key === 'Backspace' && !e.ctrlKey && !e.altKey && !e.metaKey) {{
      var tag = (e.target && e.target.tagName) || '';
      if (!/INPUT|TEXTAREA|SELECT/.test(tag) && !(e.target && e.target.isContentEditable)) {{
        e.preventDefault();
        if (e.shiftKey) history.forward(); else history.back();
        return;
      }}
    }}
  }}, true);
}})();"#,
        tab_lit = tab_lit,
        shield_lit = shield_lit,
        curtain_lit = curtain_lit,
        site_lit = site_lit,
        yt_block = yt_block,
        dusk_block = dusk_block,
        backspace_back = if backspace_back { "true" } else { "false" },
        shaping_hide = if shaping_hide { "true" } else { "false" },
        CURTAIN_MARKS_JS = CURTAIN_MARKS_JS,
        CURTAIN_PICKER_JS = CURTAIN_PICKER_JS,
        READER_JS = READER_JS,
        PAGE_HELPERS_JS = PAGE_HELPERS_JS,
    )
}

const YOUTUBE_ADBLOCK_JS: &str = r#"
(function() {
  var ytHosts = ['youtube.com','www.youtube.com','m.youtube.com','music.youtube.com','youtube-nocookie.com','www.youtube-nocookie.com'];
  if (ytHosts.indexOf(location.hostname) < 0) return;
  var apply = Reflect.apply, owns = Object.prototype.hasOwnProperty, define = Object.defineProperty, isArray = Array.isArray;
  var ads = ['adPlacements', 'adSlots', 'playerAds', 'adBreakHeartbeatParams'];
  var marks = ['responseContext', 'playabilityStatus', 'streamingData', 'videoDetails'];
  function plain(o) { return o !== null && typeof o === 'object' && !isArray(o); }
  function youtubes(o) { for (var i = 0; i < marks.length; i++) if (apply(owns, o, [marks[i]])) return true; return false; }
  function strip(o) {
    if (!plain(o) || !youtubes(o)) return false;
    var cut = false;
    for (var i = 0; i < ads.length; i++) if (apply(owns, o, [ads[i]])) { delete o[ads[i]]; cut = true; }
    return cut;
  }
  function prune(v) {
    try {
      if (isArray(v)) { for (var i = 0; i < v.length && i < 8; i++) { strip(v[i]); if (plain(v[i]) && plain(v[i].playerResponse)) strip(v[i].playerResponse); } }
      else if (plain(v)) { strip(v); if (plain(v.playerResponse)) strip(v.playerResponse); }
    } catch (e) {}
    return v;
  }
  try {
    var p = JSON.parse;
    if (typeof p === 'function') define(JSON, 'parse', { value: function() { return prune(apply(p, JSON, arguments)); }, writable: true, enumerable: false, configurable: true });
  } catch (e) {}
  try {
    if (typeof Response === 'function' && typeof Response.prototype.json === 'function') {
      var j = Response.prototype.json, then = Promise.prototype.then;
      define(Response.prototype, 'json', { value: function() { return apply(then, apply(j, this, []), [prune]); }, writable: true, enumerable: true, configurable: true });
    }
  } catch (e) {}
  ['ytInitialPlayerResponse', 'ytInitialData'].forEach(function(name) {
    try {
      if (apply(owns, window, [name])) return;
      var held;
      define(window, name, {
        get: function() { return held; },
        set: function(v) { held = prune(v); },
        enumerable: true, configurable: true
      });
    } catch (e) {}
  });
  var heldMute = new WeakMap();
  var playerCache = new WeakMap();
  var lastCheckAt = new WeakMap();
  function checkAd(video, force) {
    if (!(video instanceof HTMLVideoElement)) return;
    var now = Date.now();
    if (!force && (now - (lastCheckAt.get(video) || 0)) < 350) return;
    lastCheckAt.set(video, now);
    var player = playerCache.get(video);
    if (player === undefined) {
      player = video.closest('.html5-video-player') || null;
      playerCache.set(video, player);
    }
    var ad = !!player && player.classList.contains('ad-showing');
    var was = heldMute.get(video);
    try {
      if (ad) {
        if (!was) { heldMute.set(video, { muted: video.muted }); video.muted = true; }
        var skip = player.querySelector('.ytp-skip-ad-button, .ytp-ad-skip-button, .ytp-ad-skip-button-modern');
        if (skip) skip.click();
      } else if (was) {
        heldMute.delete(video); video.muted = was.muted;
      }
    } catch (err) {}
  }
  ['playing', 'durationchange', 'emptied'].forEach(function(type) {
    document.addEventListener(type, function(e) { checkAd(e.target, true); }, true);
  });
  document.addEventListener('timeupdate', function(e) { checkAd(e.target, false); }, true);
})();
"#;

const CURTAIN_MARKS_JS: &str = r#"
if (!window.__officePrint) (function() {
  window.__officePrint = function(el) {
    var media = /^(IMG|VIDEO|IFRAME)$/.test(el.tagName) ? el : el.querySelector('img,video,iframe');
    var src = media ? (media.getAttribute('src') || '').split('?')[0].slice(0, 200) : '';
    var text = (el.textContent || '').replace(/\s+/g, ' ').trim().slice(0, 160);
    return el.tagName.toLowerCase() + '\n' + src + '\n' + text;
  };
  var parts = function(p) {
    var a = p.indexOf('\n'), b = p.indexOf('\n', a + 1);
    return { tag: p.slice(0, a), src: p.slice(a + 1, b), text: p.slice(b + 1) };
  };
  var words = function(t) {
    var s = {}; t.toLowerCase().split(' ').forEach(function(w) { if (w) s[w] = true; });
    return Object.keys(s);
  };
  var alike = function(el, p) {
    var was = parts(p), now = parts(window.__officePrint(el));
    if (was.tag !== now.tag) return false;
    if (!was.text || !now.text) return !was.text && !now.text && was.src === now.src;
    var a = words(was.text), b = words(now.text), shared = 0;
    a.forEach(function(w) { if (b.indexOf(w) >= 0) shared++; });
    return shared / (a.length + b.length - shared) >= 0.75;
  };
  var guards = [], seen = null;
  var mark = function(el, key, on) {
    var list = (el.getAttribute('data-office-veiled') || '').split(' ').filter(function(k) { return k && k !== key; });
    if (on) list.push(key);
    if (list.length) el.setAttribute('data-office-veiled', list.join(' '));
    else el.removeAttribute('data-office-veiled');
  };
  var pass = function() {
    guards.forEach(function(g) {
      var found = [];
      try { found = Array.prototype.filter.call(document.querySelectorAll(g.s), function(el) { return alike(el, g.p); }); } catch (e) {}
      var said = parts(g.p).text;
      if (!found.length && g.f && said.length >= 4) {
        try {
          var kin = document.querySelectorAll(g.f);
          for (var i = 0; i < kin.length && i < 1000; i++) { if (window.__officePrint(kin[i]) === g.p) found.push(kin[i]); }
        } catch (e) {}
      }
      if (found.length !== 1) found = [];
      document.querySelectorAll('[data-office-veiled~="' + g.k + '"]').forEach(function(el) { if (found.indexOf(el) < 0) mark(el, g.k, false); });
      found.forEach(function(el) { mark(el, g.k, true); });
    });
  };
  var passQueued = false;
  var schedulePass = function() {
    if (passQueued || !guards.length) return;
    passQueued = true;
    (window.requestAnimationFrame || function(cb){ return setTimeout(cb, 16); })(function() {
      passQueued = false;
      pass();
    });
  };
  window.__officeGuard = function(css) {
    guards = [];
    if (!css) return;
    var re = /\/\*office-guard (.*?)\*\//g, m;
    while ((m = re.exec(css))) { try { guards.push(JSON.parse(m[1])); } catch (e) {} }
    if (guards.length && !seen) {
      seen = new MutationObserver(function() { if (guards.length) schedulePass(); });
      seen.observe(document, { childList: true, subtree: true, characterData: true, attributes: true, attributeFilter: ['src','class','id'] });
    }
    pass();
  };
})();
"#;

const CURTAIN_PICKER_JS: &str = r#"
(function() {
  if (window.__officeVeil) return;
  var frame = null, tag = null, selFrame = null, host = null, ui = null;
  var target = null, picked = null, pickedSel = null, pickedAll = false;
  var live = false, under = null, trail = [], all = false, atTop = false;

  function mk(t, css, txt) {
    var n = document.createElement(t);
    if (css) n.style.cssText = css;
    if (txt != null) n.textContent = txt;
    return n;
  }
  function boxCss(color, fill) {
    return 'position:fixed;z-index:2147483646;pointer-events:none;border:2px solid ' + color + ';background:' + fill + ';border-radius:4px;display:none';
  }
  function btn(text, primary) {
    var b = mk('button', 'cursor:pointer;border:0;border-radius:7px;padding:5px 11px;font:600 12px "Segoe UI",sans-serif;color:' + (primary ? '#fff' : '#f2f2f2') + ';background:' + (primary ? '#d93025' : '#333') + ';', text);
    b.type = 'button';
    return b;
  }
  function field(label, readonly) {
    var row = mk('div', 'display:flex;align-items:center;gap:6px');
    row.appendChild(mk('span', 'width:44px;flex:none;color:#9a9a9a;font-size:11px', label));
    var inp = mk('input', 'flex:1;min-width:0;background:#262626;color:#f2f2f2;border:1px solid #3a3a3a;border-radius:6px;padding:5px 8px;font:11.5px ui-monospace,Consolas,monospace;outline:none');
    inp.type = 'text'; inp.spellcheck = false; inp.readOnly = !!readonly;
    row.appendChild(inp);
    var cp = btn('Copy', false);
    row.appendChild(cp);
    return { row: row, input: inp, copy: cp };
  }

  function chrome() {
    if (frame) return;
    frame = mk('div', boxCss('rgba(23,23,23,.9)', 'rgba(23,23,23,.08)') + ';transition:all .06s ease-out');
    tag = mk('div', 'position:absolute;font:500 11px "Segoe UI",sans-serif;color:#fff;background:#171717;padding:2px 7px;border-radius:5px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis');
    frame.appendChild(tag);
    selFrame = mk('div', boxCss('#e8710a', 'rgba(232,113,10,.16)'));
    document.documentElement.appendChild(frame);
    document.documentElement.appendChild(selFrame);

    host = mk('div', 'all:initial;position:fixed;z-index:2147483647;left:50%;transform:translateX(-50%);bottom:16px');
    var root = host.attachShadow({ mode: 'closed' });
    var box = mk('div', 'box-sizing:border-box;width:min(680px,94vw);background:#171717;color:#f2f2f2;font:12px/1.4 "Segoe UI",sans-serif;border-radius:12px;box-shadow:0 8px 32px rgba(0,0,0,.38);padding:10px 12px;display:flex;flex-direction:column;gap:7px');
    ['keydown', 'keyup', 'keypress'].forEach(function(k) { box.addEventListener(k, function(e) { e.stopPropagation(); }); });

    var head = mk('div', 'display:flex;align-items:center;gap:8px');
    var title = mk('span', 'font-weight:600;font-size:13px;flex:1;min-width:0;white-space:nowrap;overflow:hidden;text-overflow:ellipsis', 'Hide element');
    var bMove = btn('Move', false);
    var bClose = btn('Done (Esc)', false);
    head.appendChild(title); head.appendChild(bMove); head.appendChild(bClose);

    var fCss = field('CSS', false), fXp = field('XPath', true);
    var status = mk('div', 'color:#b8b8b8;font-size:11.5px;min-height:16px');
    var acts = mk('div', 'display:flex;gap:6px;align-items:center;flex-wrap:wrap');
    var bUp = btn('Parent', false), bDown = btn('Child', false), bClear = btn('Clear', false), bHide = btn('Hide element', true);
    var spacer = mk('div', 'flex:1');
    acts.appendChild(bUp); acts.appendChild(bDown); acts.appendChild(bClear); acts.appendChild(spacer); acts.appendChild(bHide);

    box.appendChild(head); box.appendChild(fCss.row); box.appendChild(fXp.row); box.appendChild(status); box.appendChild(acts);
    root.appendChild(box);
    document.documentElement.appendChild(host);

    ui = { title: title, css: fCss.input, xp: fXp.input, status: status, up: bUp, down: bDown, clear: bClear, hide: bHide };
    bClose.addEventListener('click', function() { off(); });
    bMove.addEventListener('click', function() {
      atTop = !atTop;
      host.style.bottom = atTop ? 'auto' : '16px';
      host.style.top = atTop ? '16px' : 'auto';
    });
    fCss.copy.addEventListener('click', function() { copyText(ui.css.value, fCss.copy); });
    fXp.copy.addEventListener('click', function() { copyText(ui.xp.value, fXp.copy); });
    bUp.addEventListener('click', function() { climb(true); });
    bDown.addEventListener('click', function() { climb(false); });
    bClear.addEventListener('click', function() { clearPick(); });
    bHide.addEventListener('click', function() { hidePicked(); });
    fCss.input.addEventListener('input', function() { check(); });
    fCss.input.addEventListener('keydown', function(e) { if (e.key === 'Enter') { e.preventDefault(); check(); if (!ui.hide.disabled) hidePicked(); } });
    refresh();
  }

  function copyText(text, b) {
    if (!text) return;
    post({ type: 'veilCopy', text: text });
    var was = b.textContent;
    b.textContent = 'Copied';
    setTimeout(function() { b.textContent = 'Copy'; }, 1200);
  }

  function clip(t, n) { return t.length > n ? t.slice(0, n) + '...' : t; }
  function name(el) {
    var s = el.getAttribute && (el.getAttribute('aria-label') || el.getAttribute('title'));
    if (s && s.trim()) return clip(s.trim(), 40);
    var t = el.tagName.toLowerCase();
    var known = { nav:'Navigation', header:'Header', footer:'Footer', aside:'Sidebar', form:'Form', dialog:'Dialog', video:'Video', img:'Image', button:'Button', iframe:'Embed' };
    if (known[t]) return known[t];
    var txt = (el.innerText || '').trim().replace(/\s+/g, ' ');
    return txt ? clip(txt, 40) : t;
  }
  function steady(c) { return /^[a-zA-Z][\w-]{2,29}$/.test(c) && !/\d{3,}/.test(c) && !/^(css|sc|jsx|emotion|svelte|styles?)-/.test(c); }
  function steadyId(id) { return /^[a-zA-Z][\w-]{0,59}$/.test(id) && !/\d{3,}/.test(id); }
  function only(sel, el) { try { var q = document.querySelectorAll(sel); return q.length === 1 && q[0] === el; } catch (e) { return false; } }
  function step(node) {
    var tn = node.tagName.toLowerCase(), p = node.parentElement;
    if (!p) return tn;
    var kin = Array.prototype.filter.call(p.children, function(c) { return c.tagName === node.tagName; });
    return tn + ':nth-of-type(' + (kin.indexOf(node) + 1) + ')';
  }
  function path(el, anchored) {
    var parts = [], node = el;
    while (node && node.nodeType === 1 && node !== document.documentElement) {
      if (node === document.body) { parts.unshift('body'); break; }
      if (anchored && node !== el && node.id && steadyId(node.id) && only('#' + CSS.escape(node.id), node)) {
        parts.unshift('#' + CSS.escape(node.id)); break;
      }
      var here = step(node);
      if (node === el) {
        var cls = (typeof el.className === 'string' ? el.className.trim().split(/\s+/) : []).filter(steady).slice(0, 2);
        if (cls.length) here = here.replace(/:nth-of-type/, '.' + cls.map(CSS.escape).join('.') + ':nth-of-type');
      }
      parts.unshift(here);
      node = node.parentElement;
    }
    return parts.join(' > ');
  }
  function pattern(el) {
    var cls = (typeof el.className === 'string' ? el.className.trim().split(/\s+/) : []).filter(steady).slice(0, 6);
    return cls.length ? el.tagName.toLowerCase() + '.' + cls.map(CSS.escape).join('.') : '';
  }
  function selectorFor(el) {
    if (el.id && steadyId(el.id) && only('#' + CSS.escape(el.id), el)) return { s: '#' + CSS.escape(el.id) };
    var p = window.__officePrint(el);
    var anc = path(el, true);
    if (only(anc, el)) return { s: anc, p: p };
    var full = path(el, false);
    return only(full, el) ? { s: full, p: p } : null;
  }
  function xpathFor(el) {
    if (el.id && steadyId(el.id)) {
      var q = '//*[@id="' + el.id + '"]';
      try {
        if (document.evaluate('count(' + q + ')', document, null, XPathResult.NUMBER_TYPE, null).numberValue === 1) return q;
      } catch (e) {}
    }
    var parts = [];
    for (var n = el; n && n.nodeType === 1; n = n.parentElement) {
      var tn = n.tagName.toLowerCase(), html = n.namespaceURI === 'http://www.w3.org/1999/xhtml';
      var same = n.parentElement ? Array.prototype.filter.call(n.parentElement.children, function(c) { return c.tagName === n.tagName; }) : [n];
      var seg = html ? tn : "*[name()='" + tn + "']";
      if (same.length > 1) seg += '[' + (same.indexOf(n) + 1) + ']';
      parts.unshift(seg);
      if (n === document.documentElement) break;
    }
    return '/' + parts.join('/');
  }

  function putBox(box, el) {
    var r = el.getBoundingClientRect();
    box.style.display = 'block';
    box.style.left = r.left + 'px'; box.style.top = r.top + 'px';
    box.style.width = r.width + 'px'; box.style.height = r.height + 'px';
    return r;
  }
  function place(el) {
    var r = putBox(frame, el);
    var n = all && pattern(el) ? document.querySelectorAll(pattern(el)).length : 0;
    tag.textContent = name(el) + (all ? (n > 1 ? ' - all ' + n + ' like it' : '') : '');
    tag.style.top = r.top >= 26 ? '-21px' : '3px';
    tag.style.left = Math.max(2, -r.left + 4) + 'px';
  }

  // Keeps the panel in step with the hovered or selected element.
  function refresh() {
    if (!ui) return;
    var el = picked || target;
    var busy = !!picked;
    ui.up.disabled = ui.down.disabled = ui.clear.disabled = !busy;
    ui.css.readOnly = !busy;
    ui.css.style.opacity = busy ? '1' : '.65';
    ui.xp.style.opacity = busy ? '1' : '.65';
    if (!el) {
      ui.title.textContent = 'Hide element';
      ui.css.value = ''; ui.xp.value = '';
      ui.status.textContent = 'Move over the page and click an element to select it.';
      ui.hide.disabled = true;
      return;
    }
    ui.title.textContent = (busy ? 'Selected: ' : 'Under cursor: ') + name(el);
    ui.xp.value = xpathFor(el);
    if (busy) {
      ui.css.value = pickedSel ? pickedSel.s : '';
      check();
    } else {
      var sel = all ? { s: pattern(el) } : selectorFor(el);
      ui.css.value = sel && sel.s ? sel.s : '(no unique selector - click to select, then edit)';
      ui.status.textContent = 'Click to select. Alt+Click selects all similar. Esc to stop.';
      ui.hide.disabled = true;
    }
  }
  function check() {
    var v = ui.css.value.trim(), n = 0, ok = false;
    if (v) { try { n = document.querySelectorAll(v).length; ok = true; } catch (e) {} }
    ui.status.textContent = !v ? 'No unique selector for this element - type one or use Parent.'
      : !ok ? 'Not a valid CSS selector.'
      : n === 0 ? 'Matches nothing on this page.'
      : n === 1 ? 'Matches 1 element. Press Hide element to hide it.'
      : 'Matches ' + n + ' elements - all of them will be hidden.';
    ui.hide.disabled = !(ok && n > 0);
  }

  function setPicked(el, wantAll) {
    picked = el; pickedAll = !!wantAll;
    pickedSel = wantAll ? { s: pattern(el) } : selectorFor(el);
    if (!pickedSel) pickedSel = { s: '' };
    putBox(selFrame, el);
    refresh();
  }
  function clearPick() {
    picked = null; pickedSel = null; pickedAll = false; trail = [];
    if (selFrame) selFrame.style.display = 'none';
    refresh();
  }
  function climb(up) {
    var base = picked || target;
    if (!base) return;
    if (up) {
      var p = base.parentElement;
      if (!p || p === document.body || p === document.documentElement) return;
      trail.push(base); base = p;
    } else {
      if (!trail.length) return;
      base = trail.pop();
    }
    if (picked) setPicked(base, pickedAll);
    else { target = base; place(base); refresh(); }
  }
  function hidePicked() {
    if (!picked || !ui) return;
    var v = ui.css.value.trim();
    if (!v) return;
    var computed = !!pickedSel && pickedSel.s === v;
    var xp = '';
    try { var q = document.querySelectorAll(v); if (q.length === 1) xp = xpathFor(q[0]); } catch (e) { return; }
    var label = pickedAll ? 'All like "' + name(picked) + '"' : (computed ? name(picked) : 'Custom: ' + clip(v, 30));
    post({ type: 'veilHide', selector: v, print: computed && !pickedAll && pickedSel.p ? pickedSel.p : '', label: label, xpath: xp });
    clearPick();
    target = null; under = null;
    if (frame) frame.style.display = 'none';
    refresh();
  }

  function inPanel(e) {
    var p = e.composedPath ? e.composedPath() : [];
    return !!host && p.indexOf(host) >= 0;
  }
  function onMove(e) {
    if (!live || inPanel(e)) return;
    all = e.altKey;
    var el = document.elementFromPoint(e.clientX, e.clientY);
    if (!el || el === frame || el === selFrame || el === host || el === document.documentElement || el === document.body) return;
    if (el === under && target) { place(target); return; }
    under = el; trail = []; target = el; place(el);
    if (!picked) refresh();
  }
  function onKey(e) {
    if (!live) return;
    if (e.type === 'keydown' && e.key === 'Escape') {
      e.preventDefault(); e.stopPropagation(); e.stopImmediatePropagation();
      off();
      return;
    }
    if (inPanel(e)) return;
    if (e.key === 'Alt') { all = e.type === 'keydown'; if (target) place(target); return; }
    if (e.type !== 'keydown') return;
    if (e.key === 'ArrowUp') { e.preventDefault(); e.stopPropagation(); climb(true); }
    else if (e.key === 'ArrowDown') { e.preventDefault(); e.stopPropagation(); climb(false); }
    else if (e.key === 'Enter' && picked && ui && !ui.hide.disabled) { e.preventDefault(); e.stopPropagation(); hidePicked(); }
  }
  function swallow(e) {
    if (!live || inPanel(e)) return;
    e.preventDefault(); e.stopPropagation(); e.stopImmediatePropagation();
  }
  function onPress(e) {
    if (!live || inPanel(e)) return;
    swallow(e);
    var el = target || document.elementFromPoint(e.clientX, e.clientY);
    if (!el || el === frame || el === selFrame || el === host || el === document.documentElement || el === document.body) return;
    setPicked(el, e.altKey && !!pattern(el));
  }
  function onShift() { if (live && picked) putBox(selFrame, picked); }

  var EVS = ['pointerdown','mousedown','pointerup','mouseup','click','contextmenu'];
  function off() {
    if (!live) return;
    live = false; target = null; under = null; trail = []; picked = null; pickedSel = null;
    [frame, selFrame, host].forEach(function(n) { if (n && n.parentNode) n.parentNode.removeChild(n); });
    frame = selFrame = host = tag = ui = null;
    document.documentElement.style.cursor = '';
    document.removeEventListener('mousemove', onMove, true);
    document.removeEventListener('pointermove', onMove, true);
    document.removeEventListener('keydown', onKey, true);
    document.removeEventListener('keyup', onKey, true);
    window.removeEventListener('scroll', onShift, true);
    window.removeEventListener('resize', onShift, true);
    EVS.forEach(function(k) {
      document.removeEventListener(k, k === 'pointerdown' ? onPress : swallow, true);
    });
    post({ type: 'veilOff' });
  }
  window.__officeVeil = {
    isLive: function() { return live; },
    on: function() {
      if (live) return;
      live = true; chrome();
      document.documentElement.style.cursor = 'crosshair';
      document.addEventListener('mousemove', onMove, true);
      document.addEventListener('pointermove', onMove, true);
      document.addEventListener('keydown', onKey, true);
      document.addEventListener('keyup', onKey, true);
      window.addEventListener('scroll', onShift, true);
      window.addEventListener('resize', onShift, true);
      EVS.forEach(function(k) {
        document.addEventListener(k, k === 'pointerdown' ? onPress : swallow, true);
      });
    },
    off: off,
    apply: function(css) {
      window.__officeSheet('office-veil', css);
      window.__officeGuard(css);
    }
  };
})();
"#;

const DUSK_JS: &str = r#"
(function() {
  var skipHosts = ['youtube.com','www.youtube.com','m.youtube.com','music.youtube.com','youtu.be','twitch.tv','www.twitch.tv','netflix.com','www.netflix.com','vimeo.com'];
  function parseBgLum(el) {
    if (!el) return null;
    try {
      var bg = getComputedStyle(el).backgroundColor;
      var m = bg && bg.match(/rgba?\((\d+),\s*(\d+),\s*(\d+)(?:,\s*([\d.]+))?/);
      if (!m) return null;
      var a = m[4] !== undefined ? parseFloat(m[4]) : 1;
      if (a <= 0.1) return null;
      return (0.299 * (+m[1]) + 0.587 * (+m[2]) + 0.114 * (+m[3])) / 255;
    } catch (e) { return null; }
  }
  function hasDarkOrVideoSurface() {
    var host = (location.hostname || '').toLowerCase();
    if (skipHosts.indexOf(host) >= 0) return true;
    var root = document.documentElement, body = document.body;
    if (root && (root.hasAttribute('dark') || root.dataset.theme === 'dark' || root.dataset.colorMode === 'dark' || /\b(dark|night)\b/i.test(root.className || ''))) return true;
    if (body && (body.hasAttribute('dark') || body.dataset.theme === 'dark' || /\b(dark|night)\b/i.test(body.className || ''))) return true;
    var meta = document.querySelector('meta[name="color-scheme"]');
    if (meta && /dark/i.test(meta.content || '')) return true;
    try {
      var cs = (getComputedStyle(root).colorScheme || '');
      if (/dark/i.test(cs)) return true;
    } catch (e) {}
    var probes = [body, root, document.querySelector('ytd-app, main, #app, [role="main"]')];
    for (var i = 0; i < probes.length; i++) {
      var lum = parseBgLum(probes[i]);
      if (lum !== null && lum < 0.45) return true;
    }
    var vids = document.getElementsByTagName('video');
    for (var j = 0; j < vids.length; j++) {
      var r = vids[j].getBoundingClientRect();
      if (r.width >= 320 && r.height >= 180) return true;
    }
    return false;
  }
  function applyDusk() {
    if (!document.body) return;
    if (hasDarkOrVideoSurface()) {
      window.__officeSheet('office-dusk', '');
      return;
    }
    var css = [
      ':root { color-scheme: dark !important; background: #1c1c1c !important; }',
      'html { filter: invert(0.89) hue-rotate(180deg) !important; background: #fff !important; }',
      'img, video, picture, canvas, svg image, [style*="background-image"] { filter: invert(1) hue-rotate(180deg) !important; }'
    ].join('\n');
    window.__officeSheet('office-dusk', css);
  }
  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', function() { applyDusk(); setTimeout(applyDusk, 250); }, { once: true });
  } else {
    applyDusk();
  }
  window.addEventListener('load', applyDusk, { once: true });
  document.addEventListener('playing', function(e) {
    if (e.target && e.target.tagName === 'VIDEO') applyDusk();
  }, true);
})();
"#;

const READER_JS: &str = r#"
window.__siftReaderToggle = function(dark) {
  if (document.getElementById('office-reader')) {
    location.reload();
    return false;
  }
  function mdToHtml(md) {
    var esc = function(s){return s.replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;');};
    var inline = function(s){
      return esc(s)
        .replace(/`([^`]+)`/g,'<code>$1</code>')
        .replace(/\*\*([^*]+)\*\*/g,'<strong>$1</strong>')
        .replace(/\*([^*]+)\*/g,'<em>$1</em>')
        .replace(/\[([^\]]+)\]\(([^)]+)\)/g,'<a href="$2">$1</a>');
    };
    var lines = (md || '').replace(/\r/g,'').split('\n');
    var out = [], inCode = false, inList = false;
    for (var i = 0; i < lines.length; i++) {
      var l = lines[i];
      if (l.indexOf('```') === 0) {
        if (inList) { out.push('</ul>'); inList = false; }
        out.push(inCode ? '</code></pre>' : '<pre><code>');
        inCode = !inCode;
        continue;
      }
      if (inCode) { out.push(esc(l) + '\n'); continue; }
      if (/^#{1,3}\s+/.test(l)) {
        if (inList) { out.push('</ul>'); inList = false; }
        var lvl = l.match(/^(#+)/)[1].length;
        out.push('<h' + lvl + '>' + inline(l.replace(/^#+\s+/,'')) + '</h' + lvl + '>');
      } else if (/^>\s*/.test(l)) {
        if (inList) { out.push('</ul>'); inList = false; }
        out.push('<blockquote>' + inline(l.replace(/^>\s*/,'')) + '</blockquote>');
      } else if (/^\s*[-*+]\s+/.test(l)) {
        if (!inList) { out.push('<ul>'); inList = true; }
        out.push('<li>' + inline(l.replace(/^\s*[-*+]\s+/,'')) + '</li>');
      } else if (!l.trim()) {
        if (inList) { out.push('</ul>'); inList = false; }
      } else {
        if (inList) { out.push('</ul>'); inList = false; }
        out.push('<p>' + inline(l) + '</p>');
      }
    }
    if (inList) out.push('</ul>');
    if (inCode) out.push('</code></pre>');
    return out.join('\n');
  }
  function prose(el) {
    var ps = el.querySelectorAll('p');
    if (ps.length < 2) return 0;
    var letters = 0;
    for (var i = 0; i < ps.length; i++) letters += (ps[i].innerText || '').length;
    if (letters < 300) return 0;
    var whole = (el.textContent || '').length || 1;
    var inside = 0, links = el.querySelectorAll('a');
    for (var j = 0; j < links.length; j++) inside += (links[j].textContent || '').length;
    return letters * (1 - Math.min(inside / whole, 1));
  }
  var rawPre = document.body && document.body.children.length === 1 && document.body.firstElementChild && document.body.firstElementChild.tagName === 'PRE';
  var isRawMd = document.contentType === 'text/markdown' || (/\.mdx?($|\?)/i.test(location.href) && rawPre);
  var mdLink = document.querySelector('link[rel="alternate"][type*="markdown" i]');
  var heading = document.querySelector('h1');
  var title = (heading && heading.innerText.trim()) || document.title;
  var wrap = document.createElement('div');
  wrap.id = 'office-reader';
  if (isRawMd) {
    wrap.innerHTML = mdToHtml(document.body.innerText || '');
  } else {
    var cands = document.querySelectorAll('article, main, [role="main"], .post, .entry, .article, .content, #content, div, section');
    var top = null, mark = 0;
    for (var i = 0; i < cands.length; i++) {
      var el = cands[i], s = prose(el);
      if (!s) continue;
      if (!top) { top = el; mark = s; }
      else if (top.contains(el)) { if (s * 1.25 > mark) { top = el; mark = s; } }
      else if (el.contains(top)) { if (s > mark * 1.25) { top = el; mark = s; } }
      else if (s > mark) { top = el; mark = s; }
    }
    if (!top && !mdLink) return false;
    if (top) {
      wrap.innerHTML = top.innerHTML;
      wrap.querySelectorAll('script,style,noscript,form,nav,aside,footer,button,input,[role="complementary"],[role="navigation"]').forEach(function(n) { n.remove(); });
    }
  }
  document.querySelectorAll('style, link[rel~="stylesheet" i]').forEach(function(n) { if ((n.id || '').indexOf('office-') !== 0) n.remove(); });
  function setLook(isDark) {
    var sheet = [
      ':root{--r-ground:' + (isDark ? '#1c1c1c' : '#ffffff') + ';--r-ink:' + (isDark ? '#e0e0e0' : '#171717') + ';--r-quiet:' + (isDark ? '#8a8a8a' : '#8c8c8c') + ';--r-rule:' + (isDark ? '#333333' : '#e8e8e8') + ';--r-code:' + (isDark ? '#2a2a2a' : '#f5f5f5') + '}',
      'html,body{background:var(--r-ground) !important;margin:0 !important;padding:0 !important}',
      '#office-reader{max-width:38em;margin:0 auto;padding:72px 24px 160px;font:400 18px/1.72 Georgia,serif;color:var(--r-ink)}',
      '#office-reader h1{font:600 30px/1.24 "Segoe UI Variable","Segoe UI",sans-serif;margin:0 0 8px}',
      '#office-reader .office-from{font:400 12px/1 "Segoe UI",sans-serif;color:var(--r-quiet);margin:0 0 36px;text-transform:uppercase;letter-spacing:.06em}',
      '#office-reader p{margin:0 0 1.35em}',
      '#office-reader img,#office-reader video{max-width:100%;height:auto;border-radius:6px;margin:1.6em 0;display:block}',
      '#office-reader a{color:var(--r-ink);text-underline-offset:3px}',
      '#office-reader h2,#office-reader h3{font:600 20px/1.3 "Segoe UI Variable","Segoe UI",sans-serif;margin:2em 0 .6em}',
      '#office-reader pre,#office-reader code{background:var(--r-code);border-radius:6px;font-family:Consolas,monospace;font-size:14px}',
      '#office-reader pre{padding:14px;overflow:auto}',
      '#office-reader code{padding:2px 5px}',
      '#office-reader blockquote{margin:1.6em 0;padding-left:1.2em;border-left:2px solid var(--r-rule);opacity:.8}',
      '#office-reader-pill{position:fixed;top:16px;right:18px;display:flex;gap:4px;padding:4px;border-radius:999px;background:var(--r-code);border:1px solid var(--r-rule);font:500 11.5px/1 "Segoe UI",sans-serif;z-index:9999}',
      '#office-reader-pill button{border:none;background:transparent;color:var(--r-ink);padding:5px 10px;border-radius:999px;cursor:pointer}',
      '#office-reader-pill button:hover{background:rgba(128,128,128,.16)}'
    ].join('');
    window.__officeSheet('office-reader-sheet', sheet);
  }
  setLook(dark);
  var h1 = document.createElement('h1'); h1.textContent = title;
  var from = document.createElement('p'); from.className = 'office-from';
  from.textContent = location.host.replace(/^www\./, '') + (isRawMd ? ' · Markdown' : mdLink ? ' · Site Markdown ready' : '');
  var pill = document.createElement('div'); pill.id = 'office-reader-pill';
  var curDark = !!dark;
  var bTheme = document.createElement('button'); bTheme.textContent = curDark ? 'Light' : 'Dark';
  bTheme.onclick = function() { curDark = !curDark; setLook(curDark); bTheme.textContent = curDark ? 'Light' : 'Dark'; };
  var bCopyMd = document.createElement('button'); bCopyMd.textContent = isRawMd ? 'Copy Markdown' : mdLink ? 'Read Markdown' : 'Copy Text';
  bCopyMd.onclick = function() {
    if (!isRawMd && mdLink && mdLink.href) {
      fetch(mdLink.href).then(function(r){return r.text();}).then(function(txt){
        wrap.innerHTML = mdToHtml(txt);
        wrap.insertBefore(from, wrap.firstChild);
        wrap.insertBefore(h1, wrap.firstChild);
      }).catch(function(){ location.href = mdLink.href; });
      return;
    }
    var text = '# ' + title + '\n\n' + (wrap.innerText || '');
    if (navigator.clipboard && navigator.clipboard.writeText) navigator.clipboard.writeText(text);
    bCopyMd.textContent = 'Copied';
  };
  var bExit = document.createElement('button'); bExit.textContent = 'Exit';
  bExit.onclick = function() { location.reload(); };
  pill.appendChild(bTheme); pill.appendChild(bCopyMd); pill.appendChild(bExit);
  document.body.innerHTML = '';
  wrap.insertBefore(from, wrap.firstChild);
  wrap.insertBefore(h1, wrap.firstChild);
  document.body.appendChild(wrap);
  document.body.appendChild(pill);
  window.scrollTo(0, 0);
  if (!isRawMd && mdLink && mdLink.href && !wrap.innerText.trim()) { bCopyMd.click(); }
  return true;
};
"#;

const PAGE_HELPERS_JS: &str = r#"
window.__siftPiPToggle = function() {
  if (document.pictureInPictureElement) {
    document.exitPictureInPicture().catch(function() {});
    return true;
  }
  var vids = Array.prototype.slice.call(document.querySelectorAll('video'));
  if (!vids.length) return false;
  vids.sort(function(a, b) {
    if (!a.paused && b.paused) return -1;
    if (a.paused && !b.paused) return 1;
    return (b.clientWidth * b.clientHeight) - (a.clientWidth * a.clientHeight);
  });
  var v = vids[0];
  if (v && v.requestPictureInPicture) {
    v.requestPictureInPicture().catch(function() {});
    return true;
  }
  return false;
};

window.__siftEnterPiPIfPlaying = function() {
  if (document.pictureInPictureElement) return true;
  var vids = document.querySelectorAll('video');
  for (var i = 0; i < vids.length; i++) {
    var v = vids[i];
    if (!v.paused && !v.ended && v.readyState >= 2 && v.requestPictureInPicture) {
      v.requestPictureInPicture().catch(function() {});
      return true;
    }
  }
  return false;
};

window.__siftExitPiPIfActive = function() {
  if (document.pictureInPictureElement && document.exitPictureInPicture) {
    document.exitPictureInPicture().catch(function() {});
  }
};

window.__siftTogglePlayback = function() {
  var els = document.querySelectorAll('video, audio');
  for (var i = 0; i < els.length; i++) {
    if (!els[i].paused) { els[i].pause(); return 'paused'; }
  }
  for (var j = 0; j < els.length; j++) {
    els[j].play().catch(function() {});
    return 'playing';
  }
  return 'none';
};

window.__siftFillCredential = function(username, password) {
  var pw = document.querySelector('input[type="password"]');
  if (!pw) return false;
  var scope = pw.form || document;
  var userEl = scope.querySelector('input[type="email"],input[name*="user" i],input[name*="mail" i],input[name*="login" i],input[type="text"]');
  var setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
  if (userEl && username) {
    setter.call(userEl, username);
    userEl.dispatchEvent(new Event('input', { bubbles: true }));
    userEl.dispatchEvent(new Event('change', { bubbles: true }));
  }
  setter.call(pw, password);
  pw.dispatchEvent(new Event('input', { bubbles: true }));
  pw.dispatchEvent(new Event('change', { bubbles: true }));
  return true;
};

window.__siftFind = function(query, backwards) {
  if (!query) {
    try { window.getSelection().removeAllRanges(); } catch (e) {}
    if (window.__siftPost) window.__siftPost({ type: 'findResult', count: 0 });
    return { found: false, count: 0 };
  }
  var count = 0;
  try {
    var esc = query.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
    var m = (document.body ? document.body.innerText : '').match(new RegExp(esc, 'gi'));
    count = m ? m.length : 0;
  } catch (e) {}
  var found = false;
  try {
    found = window.find(query, false, !!backwards, true, false, false, false);
  } catch (e) {}
  if (window.__siftPost) window.__siftPost({ type: 'findResult', count: count });
  return { found: found, count: count };
};

window.__siftShowAccountCard = function(items) {
  var old = document.getElementById('__sift-acct-host');
  if (!items || !items.length || !document.activeElement) {
    if (old) old.remove();
    return;
  }
  var rect = document.activeElement.getBoundingClientRect();
  if (rect.width < 12) return;
  if (old) old.remove();
  var host = document.createElement('div');
  host.id = '__sift-acct-host';
  host.style.cssText = 'position:fixed;z-index:2147483647;left:' + Math.max(8, Math.round(rect.left)) + 'px;top:' + Math.round(rect.bottom + 6) + 'px;';
  var root = host.attachShadow({ mode: 'closed' });
  var style = document.createElement('style');
  var dark = window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)').matches;
  style.textContent = [
    '.card{min-width:240px;max-width:340px;border-radius:10px;padding:5px;font-family:"Segoe UI Variable Text","Segoe UI",system-ui,sans-serif;box-shadow:0 12px 32px rgba(0,0,0,' + (dark ? '.55' : '.18') + ');background:' + (dark ? '#1c1c1e' : '#ffffff') + ';border:1px solid ' + (dark ? 'rgba(255,255,255,.14)' : 'rgba(0,0,0,.1)') + ';color:' + (dark ? '#ededed' : '#171717') + ';}',
    '.row{width:100%;display:flex;align-items:center;gap:9px;padding:7px 9px;border:0;background:transparent;color:inherit;border-radius:7px;cursor:pointer;text-align:left;font-family:inherit;}',
    '.row:hover{background:' + (dark ? 'rgba(255,255,255,.09)' : 'rgba(0,0,0,.05)') + ';}',
    '.ico{width:22px;height:22px;border-radius:6px;background:' + (dark ? 'rgba(255,255,255,.08)' : 'rgba(0,0,0,.05)') + ';display:flex;align-items:center;justify-content:center;flex-shrink:0;}',
    '.t{font-size:12.5px;font-weight:500;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;}',
    '.s{font-size:11px;color:' + (dark ? '#949498' : '#737373') + ';white-space:nowrap;overflow:hidden;text-overflow:ellipsis;}'
  ].join('');
  var card = document.createElement('div');
  card.className = 'card';
  items.forEach(function(item, idx) {
    var btn = document.createElement('button');
    btn.type = 'button';
    btn.className = 'row';
    var svgPath = item.kind === 'card'
      ? '<rect x="3" y="5" width="18" height="14" rx="2"/><path d="M3 10h18"/>'
      : item.kind === 'contact'
        ? '<circle cx="12" cy="8" r="4"/><path d="M4 20a8 8 0 0 1 16 0"/>'
        : '<circle cx="8" cy="15" r="4"/><path d="M11 12l8-8m-3 3 2 2"/>';
    btn.innerHTML = '<span class="ico"><svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">' + svgPath + '</svg></span>'
      + '<div style="flex:1;min-width:0"><div class="t"></div><div class="s"></div></div>';
    btn.querySelector('.t').textContent = item.title || '';
    btn.querySelector('.s').textContent = item.subtitle || '';
    btn.addEventListener('mousedown', function(ev) {
      ev.preventDefault();
      if (window.__siftPost) window.__siftPost({ type: 'fillAccountItem', kind: item.kind, refId: item.refId, idx: idx });
      host.remove();
    });
    card.appendChild(btn);
  });
  root.appendChild(style);
  root.appendChild(card);
  document.documentElement.appendChild(host);
};

window.__siftPasteAtContext = function() {
  var el = document.activeElement || window.__siftLastContextEl;
  if (el && el.focus) el.focus();
  if (navigator.clipboard && navigator.clipboard.readText) {
    navigator.clipboard.readText().then(function(txt) {
      if (!txt || !el) return;
      if (typeof el.value === 'string') {
        var s = el.selectionStart || 0, end = el.selectionEnd || 0;
        el.value = el.value.slice(0, s) + txt + el.value.slice(end);
        el.dispatchEvent(new Event('input', { bubbles: true }));
      } else if (el.isContentEditable) {
        document.execCommand('insertText', false, txt);
      }
    }).catch(function() {});
  }
};

window.__siftFillContact = function(c) {
  if (!c) return false;
  var scope = (document.activeElement && document.activeElement.form) || document;
  var setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
  var inputs = Array.prototype.slice.call(scope.querySelectorAll('input'));
  var setVal = function(el, v) {
    if (!el || !v || el.value) return;
    setter.call(el, v);
    el.dispatchEvent(new Event('input', { bubbles: true }));
    el.dispatchEvent(new Event('change', { bubbles: true }));
  };
  inputs.forEach(function(el) {
    var meta = ((el.name || '') + ' ' + (el.id || '') + ' ' + (el.autocomplete || '') + ' ' + (el.placeholder || '')).toLowerCase();
    if (el.type === 'email' || /email|e-mail/.test(meta)) setVal(el, c.email);
    else if (el.type === 'tel' || /phone|mobile|tel/.test(meta)) setVal(el, c.phone);
    else if (/postal|zip/.test(meta)) setVal(el, c.zip);
    else if (/street|address-line1|addr/.test(meta)) setVal(el, c.street);
    else if (/city|address-level2/.test(meta)) setVal(el, c.city);
    else if (/state|province|address-level1/.test(meta)) setVal(el, c.state);
    else if (/country/.test(meta)) setVal(el, c.country);
    else if (/name/.test(meta)) setVal(el, c.name);
  });
  return true;
};

window.__siftFillCard = function(card) {
  if (!card) return false;
  var scope = (document.activeElement && document.activeElement.form) || document;
  var setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
  var inputs = Array.prototype.slice.call(scope.querySelectorAll('input'));
  var setVal = function(el, v) {
    if (!el || !v) return;
    setter.call(el, v);
    el.dispatchEvent(new Event('input', { bubbles: true }));
    el.dispatchEvent(new Event('change', { bubbles: true }));
  };
  inputs.forEach(function(el) {
    var meta = ((el.name || '') + ' ' + (el.id || '') + ' ' + (el.autocomplete || '') + ' ' + (el.placeholder || '')).toLowerCase();
    if (/cc-number|cardnumber|card.?num/.test(meta)) setVal(el, card.number);
    else if (/cc-name|cardholder|name.?on.?card/.test(meta)) setVal(el, card.holder);
    else if (/cc-exp-month|exp.?month/.test(meta)) setVal(el, card.exp_month);
    else if (/cc-exp-year|exp.?year/.test(meta)) setVal(el, card.exp_year);
    else if (/cc-exp|exp.?date|expir/.test(meta)) setVal(el, (card.exp_month || '') + '/' + (card.exp_year || ''));
  });
  return true;
};
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dusk_skips_youtube_and_video_surfaces() {
        let js = build_page_init_script("tab1", "", true, "", "", true, false, false);
        assert!(js.contains("youtube.com"));
        assert!(js.contains("hasDarkOrVideoSurface"));
        assert!(js.contains("r.width >= 320 && r.height >= 180"));
        assert!(js.contains("office-dusk"));
    }
}

/// Adds an "Add to Sift" button on Chrome Web Store item pages. The store's own
/// "Add to Chrome" button is disabled for non-Chrome browsers, which made installing from the
/// store tab a dead end. The button posts `storeInstall`; the app re-checks the tab's host.
pub fn store_install_button_script(tab_id: &str) -> String {
    let tab_lit = serde_json::to_string(tab_id).unwrap_or_else(|_| "\"\"".into());
    format!(
        r#"(function() {{
  if (location.hostname !== 'chromewebstore.google.com' || window.__siftStoreBtn) return;
  window.__siftStoreBtn = true;
  const TAB_ID = {tab_lit};
  const ID_RE = /\/detail\/(?:[^\/]+\/)?([a-p]{{32}})(?:[\/?#]|$)/;
  let btn = null;
  function currentId() {{
    const m = location.pathname.match(ID_RE);
    return m ? m[1] : null;
  }}
  function ensure() {{
    const id = currentId();
    if (!id) {{ if (btn) btn.style.display = 'none'; return; }}
    if (!document.body) return;
    if (!btn) {{
      btn = document.createElement('button');
      btn.textContent = 'Add to Sift';
      btn.setAttribute('style', [
        'position:fixed', 'right:20px', 'bottom:20px', 'z-index:2147483647',
        'padding:10px 18px', 'border:none', 'border-radius:999px',
        'background:#1a73e8', 'color:#fff', 'font:600 14px system-ui,sans-serif',
        'box-shadow:0 4px 14px rgba(0,0,0,.25)', 'cursor:pointer'
      ].join(';'));
      btn.addEventListener('click', function() {{
        const cur = currentId();
        if (!cur) return;
        btn.textContent = 'Installing...';
        btn.disabled = true;
        try {{
          window.chrome.webview.postMessage(JSON.stringify({{
            tabId: TAB_ID, type: 'storeInstall', url: location.origin + location.pathname
          }}));
        }} catch (e) {{}}
        setTimeout(function() {{ btn.textContent = 'Add to Sift'; btn.disabled = false; }}, 4000);
      }});
      document.body.appendChild(btn);
    }}
    btn.style.display = '';
  }}
  // The store is a SPA: follow client-side navigations.
  let last = '';
  setInterval(function() {{
    if (location.href !== last) {{ last = location.href; ensure(); }}
    else if (btn && !btn.isConnected && document.body) {{ document.body.appendChild(btn); }}
  }}, 700);
  document.addEventListener('DOMContentLoaded', ensure);
}})();"#
    )
}
