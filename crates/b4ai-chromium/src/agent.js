// Runs in an isolated world: it shares the page's DOM but not its JavaScript,
// so the page cannot see these functions or tamper with them.
(() => {
  if (globalThis.__b4ai) return;

  const ab = {
    nextId: 1,
    ids: new WeakMap(),    // element -> id
    byId: new Map(),       // id -> WeakRef(element)
    fps: new Map(),        // id -> fingerprint (role|name)
    ghosts: new Map(),     // fingerprint -> [ids of removed elements]
    lastMutation: performance.now(),
  };
  globalThis.__b4ai = ab;

  try {
    new MutationObserver(() => { ab.lastMutation = performance.now(); })
      .observe(document, { subtree: true, childList: true, attributes: true, characterData: true });
  } catch (_) {}

  const SKIP = new Set(['SCRIPT', 'STYLE', 'NOSCRIPT', 'TEMPLATE', 'HEAD', 'META', 'LINK', 'svg', 'SVG', 'CANVAS', 'VIDEO', 'AUDIO', 'MAP', 'OBJECT', 'EMBED']);
  const ROLE_MAP = {
    button: 'button', link: 'link', checkbox: 'checkbox', radio: 'radio', switch: 'switch',
    tab: 'tab', menuitem: 'menuitem', menuitemcheckbox: 'menuitem', menuitemradio: 'menuitem',
    option: 'option', combobox: 'combobox', textbox: 'textbox', searchbox: 'textbox',
    slider: 'slider', spinbutton: 'input:number', treeitem: 'treeitem',
  };
  const NATIVE_INTERACTIVE = 'a[href],button,input:not([type=hidden]),select,textarea,summary,[role=button],[role=link],[role=checkbox],[role=tab],[role=menuitem],[contenteditable=""],[contenteditable=true]';
  const BLOCK = new Set(['block', 'flex', 'grid', 'list-item', 'table', 'table-row', 'flow-root', 'table-caption']);

  const clean = (s) => (s || '').replace(/\s+/g, ' ').trim();
  const cut = (s, n) => (s.length > n ? s.slice(0, n - 1) + '…' : s);

  function visible(el) {
    if (el.checkVisibility) {
      return el.checkVisibility({ opacityProperty: true, visibilityProperty: true, checkOpacity: true, checkVisibilityCSS: true });
    }
    return !!(el.offsetWidth || el.offsetHeight || el.getClientRects().length);
  }

  // ---- hidden-text detection (rendered, but a human cannot see it) ----
  function parseColor(c) {
    const m = c && c.match(/rgba?\(([^)]+)\)/);
    if (!m) return null;
    const p = m[1].split(/[,\s/]+/).filter(Boolean).map(Number);
    return { r: p[0], g: p[1], b: p[2], a: p.length > 3 ? p[3] : 1 };
  }
  // Both caches are reset at the start of every snapshot.
  let hiddenCache = new WeakMap();
  let bgCache = new WeakMap();
  function backgroundOf(el) {
    if (bgCache.has(el)) return bgCache.get(el);
    const bg = findBackground(el);
    bgCache.set(el, bg);
    return bg;
  }
  function findBackground(el) {
    for (let e = el; e && e.nodeType === 1; e = e.parentElement || (e.getRootNode && e.getRootNode().host)) {
      const s = getComputedStyle(e);
      if (s.backgroundImage && s.backgroundImage !== 'none') return null; // unknown
      const c = parseColor(s.backgroundColor);
      if (c && c.a > 0.5) return c;
    }
    return { r: 255, g: 255, b: 255, a: 1 };
  }
  function hiddenReason(el) {
    if (hiddenCache.has(el)) return hiddenCache.get(el);
    let reason = null;
    const s = getComputedStyle(el);
    const r = el.getBoundingClientRect();
    const fg = parseColor(s.color);
    if (parseFloat(s.fontSize) < 4) reason = 'tiny font';
    else if ((r.width <= 1 || r.height <= 1) && s.overflow !== 'visible') reason = 'zero size';
    else if (r.right + scrollX <= 0 || r.bottom + scrollY <= 0) reason = 'off screen';
    else if (s.clipPath === 'inset(100%)' || s.clip === 'rect(0px, 0px, 0px, 0px)') reason = 'clipped';
    else if (fg && fg.a < 0.1) reason = 'transparent text';
    else if (fg) {
      const bg = backgroundOf(el);
      if (bg && Math.abs(fg.r - bg.r) + Math.abs(fg.g - bg.g) + Math.abs(fg.b - bg.b) < 24) reason = 'same colour as background';
    }
    if (!reason && el.parentElement && el.parentElement !== document.body) {
      reason = hiddenReason(el.parentElement);
    }
    hiddenCache.set(el, reason);
    return reason;
  }

  // ---- roles and names ----
  function interactiveRole(el, style) {
    const tag = el.tagName;
    if (tag === 'A' && el.hasAttribute('href')) return 'link';
    if (tag === 'BUTTON' || tag === 'SUMMARY') return 'button';
    if (tag === 'INPUT') {
      const t = (el.getAttribute('type') || 'text').toLowerCase();
      if (t === 'hidden') return null;
      if (['submit', 'button', 'reset', 'image'].includes(t)) return 'button';
      if (t === 'checkbox' || t === 'radio') return t;
      if (t === 'range') return 'slider';
      if (t === 'file') return 'file';
      return 'input:' + t;
    }
    if (tag === 'TEXTAREA') return 'textarea';
    if (tag === 'SELECT') return 'select';
    const role = el.getAttribute('role');
    if (role && ROLE_MAP[role]) return ROLE_MAP[role];
    const ce = el.getAttribute('contenteditable');
    if (ce === '' || ce === 'true' || ce === 'plaintext-only') return 'textbox';
    // A label standing in for a hidden upload field is the only way to reach it.
    if (tag === 'LABEL' && el.control && el.control.type === 'file' && !visible(el.control)) return 'file';
    // Heuristics for clickable divs (common in React/Vue apps), unless they
    // wrap real controls, in which case we list the controls instead.
    const looksClickable = el.hasAttribute('onclick') ||
      (style.cursor === 'pointer' && el.parentElement && getComputedStyle(el.parentElement).cursor !== 'pointer');
    if (looksClickable && tag !== 'LABEL' && tag !== 'BODY' && tag !== 'HTML' && !el.querySelector(NATIVE_INTERACTIVE)) {
      return 'clickable';
    }
    return null;
  }

  function textById(ids) {
    return ids.split(/\s+/).map((id) => document.getElementById(id)).filter(Boolean).map((e) => e.innerText || e.textContent).join(' ');
  }

  // A label's text without the text of controls inside it (e.g. <option>s).
  function labelText(label) {
    const copy = label.cloneNode(true);
    copy.querySelectorAll('select, textarea, input, button').forEach((c) => c.remove());
    return copy.textContent;
  }

  function nameOf(el) {
    let n = '';
    const lb = el.getAttribute('aria-labelledby');
    if (lb) n = textById(lb);
    if (!clean(n)) n = el.getAttribute('aria-label') || '';
    const tag = el.tagName;
    if (!clean(n) && (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT')) {
      if (el.labels && el.labels.length) n = labelText(el.labels[0]);
      if (!clean(n)) n = el.getAttribute('placeholder') || el.getAttribute('title') || '';
      if (!clean(n) && tag === 'INPUT' && ['submit', 'button', 'reset'].includes(el.type)) n = el.value;
      if (!clean(n) && tag === 'INPUT' && el.type === 'image') n = el.alt;
      if (!clean(n)) n = el.getAttribute('name') || '';
    }
    if (!clean(n) && tag !== 'SELECT' && tag !== 'TEXTAREA' && tag !== 'INPUT') n = el.innerText || '';
    if (!clean(n)) {
      const img = el.querySelector && el.querySelector('img[alt]:not([alt=""])');
      n = (img && img.alt) || el.getAttribute('title') || '';
    }
    if (!clean(n)) {
      const t = el.querySelector && el.querySelector('svg title, [aria-label]');
      n = t ? (t.textContent || t.getAttribute('aria-label')) : '';
    }
    if (!clean(n) && tag === 'A') {
      try { const u = new URL(el.href); n = u.host === location.host ? u.pathname : u.host + u.pathname; } catch (_) {}
    }
    return cut(clean(n), 80);
  }

  // ---- stable ids ----
  function collectGhosts() {
    for (const [id, ref] of ab.byId) {
      const el = ref.deref();
      if (!el || !el.isConnected) {
        const fp = ab.fps.get(id);
        if (!ab.ghosts.has(fp)) ab.ghosts.set(fp, []);
        ab.ghosts.get(fp).push(id);
        ab.byId.delete(id);
        ab.fps.delete(id);
      }
    }
  }
  function idFor(el, role, name) {
    let id = ab.ids.get(el);
    const fp = role + '|' + name;
    if (id && ab.byId.has(id)) { ab.fps.set(id, fp); return id; }
    // If the page re-rendered an element we already numbered, reuse its id.
    const ghosts = ab.ghosts.get(fp);
    id = ghosts && ghosts.length ? ghosts.shift() : ab.nextId++;
    ab.ids.set(el, id);
    ab.byId.set(id, new WeakRef(el));
    ab.fps.set(id, fp);
    return id;
  }

  function describe(el, role, id) {
    const name = nameOf(el);
    // Links are the most common element, so they get the shortest form:
    // "[7] Pricing". Everything else names its role: "[3] button Search".
    let line = role === 'link' ? `[${id}]` : `[${id}] ${role}`;
    if (name) line += ` ${name}`;
    const tag = el.tagName;
    if (role === 'checkbox' || role === 'radio' || role === 'switch') {
      const on = tag === 'INPUT' ? el.checked : el.getAttribute('aria-checked') === 'true';
      line += on ? ' [x]' : ' [ ]';
    } else if (tag === 'SELECT') {
      const opts = Array.from(el.options);
      const cur = el.selectedOptions[0];
      if (cur) line += ` = "${cut(clean(cur.text), 40)}"`;
      if (opts.length <= 12) line += ` options: ${opts.map((o) => cut(clean(o.text), 30)).join(' | ')}`;
      else line += ` (${opts.length} options)`;
    } else if (tag === 'INPUT' || tag === 'TEXTAREA') {
      if (el.type === 'password') {
        if (el.value) line += ' value=•••';
      } else if (el.value && !['submit', 'button', 'reset', 'image'].includes(el.type)) {
        line += ` value="${cut(clean(el.value), 60)}"`;
      }
    }
    if (el.disabled || el.getAttribute('aria-disabled') === 'true') line += ' (disabled)';
    const exp = el.getAttribute('aria-expanded');
    if (exp) line += exp === 'true' ? ' (expanded)' : ' (collapsed)';
    if (el.getAttribute('aria-selected') === 'true' || el.getAttribute('aria-current')) line += ' (current)';
    return line;
  }

  // ---- snapshot ----
  ab.snapshot = (mode, maxChars) => {
    hiddenCache = new WeakMap();
    bgCache = new WeakMap();
    collectGhosts();
    const out = [];
    let size = 0, line = '', prefix = '', elements = 0, hidden = 0, truncated = false;
    let inLabel = 0; // > 0 while inside a label whose text already names a control
    let omittedLinks = 0;
    const blocks = [];             // stack of enclosing block elements
    const blockLen = new WeakMap(); // block -> length of its text

    // A link is "inline" when it is part of a longer run of text (a link in
    // a sentence). Inline links are written as [12]text inside the line.
    function isInline(name) {
      const b = blocks[blocks.length - 1];
      if (!b || !name) return false;
      let len = blockLen.get(b);
      if (len === undefined) { len = clean(b.textContent).length; blockLen.set(b, len); }
      return len > name.length + 20;
    }

    const push = (s) => {
      if (truncated) return;
      if (out.length && out[out.length - 1] === s) return;
      if (size + s.length > maxChars) { truncated = true; return; }
      out.push(s);
      size += s.length + 1;
    };
    const flush = () => {
      const t = clean(line);
      if (t && mode !== 'act') push(prefix + t);
      line = '';
      prefix = '';
    };

    function children(node) {
      if (node.tagName === 'SLOT') {
        const assigned = node.assignedNodes({ flatten: true });
        if (assigned.length) return assigned;
      }
      return (node.shadowRoot || node).childNodes;
    }

    function walk(node) {
      if (truncated) return;
      if (node.nodeType === 3) {
        const t = node.nodeValue;
        if (!t.trim()) { if (line && !line.endsWith(' ')) line += ' '; return; }
        if (inLabel && mode !== 'read') return;
        const p = node.parentElement;
        if (p && hiddenReason(p)) { hidden++; return; }
        line += t;
        return;
      }
      if (node.nodeType === 11) { for (const c of node.childNodes) walk(c); return; }
      if (node.nodeType !== 1) return;
      const el = node;
      if (SKIP.has(el.tagName)) return;
      if (el.tagName !== 'SLOT' && !visible(el) && getComputedStyle(el).display !== 'contents') return;
      const style = getComputedStyle(el);

      if (mode !== 'read') {
        const role = interactiveRole(el, style);
        if (role) {
          const name = nameOf(el);
          if (role === 'link') {
            const text = cut(clean(el.innerText), 80);
            if (isInline(text)) {
              if (mode === 'act') { omittedLinks++; return; }
              line += `[${idFor(el, role, name)}]${text.replace(/[\[\]]/g, '')}`;
              elements++;
              return;
            }
          }
          const desc = describe(el, role, idFor(el, role, name));
          if (!clean(line) && prefix.startsWith('#')) {
            // A heading that is just a link, e.g. a search result title.
            push(prefix + desc);
            line = '';
            prefix = '';
          } else {
            flush();
            push(desc);
          }
          elements++;
          return;
        }
      }

      const tag = el.tagName;
      if (tag === 'BR') { flush(); return; }
      if (tag === 'IFRAME') {
        let doc = null;
        try { doc = el.contentDocument; } catch (_) {}
        if (doc && doc.body) { flush(); walk(doc.body); flush(); }
        else if (el.__b4aiFrame) { flush(); push('\u0001' + el.__b4aiFrame); }  // filled in by the Rust side
        else if (mode !== 'read') { flush(); push(`(embedded frame: ${(() => { try { return new URL(el.src).host; } catch (_) { return 'unknown'; } })()})`); }
        return;
      }
      const heading = /^H([1-6])$/.exec(tag);
      const block = heading || BLOCK.has(style.display);
      if (block) { flush(); blocks.push(el); }
      if (heading) {
        prefix = '#'.repeat(+heading[1]) + ' ';
        const before = mode;
        // Headings are kept even in act mode, for orientation.
        if (mode === 'act') mode = 'full';
        for (const c of children(el)) walk(c);
        flush();
        mode = before;
        blocks.pop();
        return;
      }
      if (tag === 'LABEL' && el.control && visible(el.control)) {
        inLabel++;
        for (const c of children(el)) walk(c);
        inLabel--;
        return;
      }
      if (tag === 'LI') prefix = '- ';
      if (style.display === 'table-cell' && clean(line)) line += ' | ';
      else if (style.display.startsWith('inline-') && line && !line.endsWith(' ')) line += ' ';
      for (const c of children(el)) walk(c);
      if (block) { flush(); blocks.pop(); }
    }

    let root = document.body || document.documentElement;
    if (mode === 'read') {
      root = document.querySelector('main, [role=main], article') || root;
    }
    if (root) walk(root);
    flush();
    return {
      url: location.href,
      title: document.title,
      body: out.join('\n'),
      elements,
      hidden_removed: hidden,
      truncated,
      notices: omittedLinks ? [`${omittedLinks} links inside text left out; use full mode to see them`] : [],
    };
  };

  // ---- actions ----
  ab.get = (id) => {
    const el = ab.byId.get(id) && ab.byId.get(id).deref();
    if (!el || !el.isConnected) throw new Error(`element [${id}] is no longer on the page; take a new snapshot`);
    return el;
  };

  function composedContains(outer, inner) {
    for (let n = inner; n; n = n.parentNode || n.host) if (n === outer) return true;
    return false;
  }

  // Where to click element `id`, in top-level viewport coordinates.
  ab.point = (id) => {
    const el = ab.get(id);
    el.scrollIntoView({ block: 'center', inline: 'center', behavior: 'instant' });
    const rects = el.getClientRects();
    const r = rects.length ? rects[0] : el.getBoundingClientRect();
    if (r.width === 0 && r.height === 0) throw new Error(`element [${id}] has no size and cannot be clicked`);
    let x = r.left + r.width / 2, y = r.top + r.height / 2;
    const hit = el.ownerDocument.elementFromPoint(x, y);
    let covered = null;
    if (hit && !composedContains(el, hit) && !composedContains(hit, el)) {
      covered = cut(clean(hit.innerText) || hit.tagName.toLowerCase(), 60);
    }
    // Agents work in one tab: open new-tab links in the same tab.
    const link = el.closest && el.closest('a[target]');
    if (link && link.target !== '_self') link.target = '_self';
    for (let w = el.ownerDocument.defaultView; w && w.frameElement; w = w.parent) {
      const fr = w.frameElement.getBoundingClientRect();
      x += fr.left + w.frameElement.clientLeft;
      y += fr.top + w.frameElement.clientTop;
    }
    return { x, y, covered };
  };

  ab.focus = (id) => {
    const el = ab.get(id);
    el.scrollIntoView({ block: 'center', behavior: 'instant' });
    el.focus();
    if (typeof el.select === 'function') el.select();
    else if (el.isContentEditable) {
      const range = document.createRange();
      range.selectNodeContents(el);
      const sel = getSelection();
      sel.removeAllRanges();
      sel.addRange(range);
    }
    return el.ownerDocument.activeElement === el || el.contains(el.ownerDocument.activeElement);
  };

  ab.select = (id, value) => {
    const el = ab.get(id);
    if (el.tagName !== 'SELECT') throw new Error(`element [${id}] is not a dropdown; use click instead`);
    const want = clean(value).toLowerCase();
    const opt = Array.from(el.options).find((o) => clean(o.text).toLowerCase() === want || o.value.toLowerCase() === want)
      || Array.from(el.options).find((o) => clean(o.text).toLowerCase().includes(want));
    if (!opt) throw new Error(`no option matching "${value}" in [${id}]`);
    el.value = opt.value;
    el.dispatchEvent(new Event('input', { bubbles: true }));
    el.dispatchEvent(new Event('change', { bubbles: true }));
    return clean(opt.text);
  };

  ab.scroll = (dir) => {
    const h = innerHeight * 0.85;
    if (dir === 'down') scrollBy(0, h);
    else if (dir === 'up') scrollBy(0, -h);
    else if (dir === 'top') scrollTo(0, 0);
    else if (dir === 'bottom') scrollTo(0, document.documentElement.scrollHeight);
    return scrollY;
  };

  ab.quietFor = () => performance.now() - ab.lastMutation;

  // ---- facts for the safety layer (what would this action touch?) ----
  function deepActive() {
    let el = document.activeElement;
    while (el) {
      if (el.shadowRoot && el.shadowRoot.activeElement) { el = el.shadowRoot.activeElement; continue; }
      let inner = null;
      try { inner = el.tagName === 'IFRAME' && el.contentDocument && el.contentDocument.activeElement; } catch (_) {}
      if (inner && inner !== el.contentDocument.body) { el = inner; continue; }
      break;
    }
    return el && el !== document.body ? el : null;
  }
  const CARD_FIELDS = '[autocomplete^="cc-"], input[name*="card" i], input[id*="card" i], input[name*="cvc" i], input[name*="cvv" i], input[placeholder*="card number" i]';
  // id = element number, or null for "the focused element" (pressing a key).
  // Listed elements with this role and name, in page order.
  const roleOf = (el) => interactiveRole(el, getComputedStyle(el)) || el.tagName.toLowerCase();
  function sameNamed(role, name) {
    const found = [];
    for (const [id, ref] of ab.byId) {
      const el = ref.deref();
      if (el && el.isConnected && visible(el) && roleOf(el) === role && nameOf(el) === name) found.push([id, el]);
    }
    return found.sort((a, b) => (a[1].compareDocumentPosition(b[1]) & Node.DOCUMENT_POSITION_FOLLOWING ? -1 : 1));
  }
  // The number of the element a recorded step names, or null.
  ab.locate = (role, name, nth) => {
    ab.snapshot('full', 1e7);  // gives every element a number
    const hit = sameNamed(role, name)[nth];
    return hit ? hit[0] : null;
  };
  ab.facts = (id) => {
    const el = id == null ? deepActive() : ab.get(id);
    if (!el) return null;
    const tag = el.tagName;
    const type = (el.getAttribute('type') || '').toLowerCase();
    const form = el.form || (el.closest && el.closest('form'));
    let submits = false;
    if (form) {
      if (tag === 'BUTTON') submits = type === '' || type === 'submit';
      else if (tag === 'INPUT' && ['submit', 'image'].includes(type)) submits = true;
      // Enter in a text field submits its form.
      else if (id == null && tag === 'INPUT' && !['checkbox', 'radio', 'button', 'reset', 'file', 'range', 'color'].includes(type)) submits = true;
    }
    const link = el.closest && el.closest('a[href]');
    let destination = null;
    if (link) destination = link.href;
    else if (submits && form) destination = form.action || location.href;
    return {
      role: interactiveRole(el, getComputedStyle(el)) || tag.toLowerCase(),
      name: nameOf(el),
      nth: id == null ? 0 : Math.max(0, sameNamed(roleOf(el), nameOf(el)).findIndex(([, e]) => e === el)),
      submits,
      is_password: tag === 'INPUT' && type === 'password',
      form_has_password: !!(form && form.querySelector('input[type=password]')),
      form_has_card: !!(form && form.querySelector(CARD_FIELDS)),
      destination,
    };
  };

  // ---- sign-in fields, so the vault can fill a saved login ----
  // Only fields a person could use: visible and editable. "new-password"
  // fields (sign-up, change password) are never filled.
  const USER_HINT = /user|login|e-?mail|account|identifier|phone|handle|benutzer|correo|utilisateur/i;
  const CODE_HINT = /one.?time|\botp\b|totp|2fa|mfa|two.?factor|verification|verify|auth(entication)?.?code|security.?code|\bcode\b/i;
  const NOT_CODE = /promo|coupon|gift|voucher|discount|referral|invite|zip|postal|post.?code|country|area.?code/i;
  const SUBMIT_HINT = /^(sign ?in|log ?in|login|next|continue|verify|submit|weiter|anmelden|connexion|se connecter|iniciar sesi[oó]n|entrar|accedi)$/i;
  ab.loginForm = () => {
    const typeOf = (el) => (el.getAttribute('type') || 'text').toLowerCase();
    const auto = (el) => (el.getAttribute('autocomplete') || '').toLowerCase();
    const hint = (el) => [el.name, el.id, auto(el), el.getAttribute('aria-label'), el.placeholder,
      el.labels && el.labels[0] && el.labels[0].textContent].join(' ');
    const usable = (el) => !el.disabled && !el.readOnly && visible(el);
    const inputs = Array.from(document.querySelectorAll('input')).filter(usable);
    const texty = (el) => ['text', 'email', 'tel', 'number', ''].includes(typeOf(el));
    const password = inputs.find((el) => typeOf(el) === 'password' && !auto(el).includes('new-password'));
    const scope = password ? (password.form || password.closest('form') || document) : document;
    const inScope = (el) => scope === document || scope.contains(el);
    const code = inputs.find((el) => texty(el) && (auto(el) === 'one-time-code' || (CODE_HINT.test(hint(el)) && !NOT_CODE.test(hint(el)))));
    const candidates = inputs.filter((el) => texty(el) && el !== code && inScope(el));
    let username = candidates.find((el) => /username|email/.test(auto(el)))
      || candidates.find((el) => typeOf(el) === 'email' || USER_HINT.test(hint(el)));
    if (!username && password) {
      // The text field just before the password, in page order.
      const before = candidates.filter((el) => el.compareDocumentPosition(password) & Node.DOCUMENT_POSITION_FOLLOWING);
      username = before[before.length - 1] || null;
    }
    if (!password && !username && !code) return null;
    const anchor = password || username || code;
    const form = anchor.form || anchor.closest('form');
    // A button named like "Sign in" or "Next", else the form's submit button.
    const pool = Array.from((form || document).querySelectorAll('button, input[type=submit], input[type=image], [role=button]')).filter(usable);
    const label = (b) => clean(b.innerText || b.value || b.getAttribute('aria-label'));
    const named = pool.find((b) => SUBMIT_HINT.test(label(b)));
    const formSubmit = form && pool.find((b) => b.tagName === 'INPUT' || (b.tagName === 'BUTTON' && ['submit', ''].includes((b.getAttribute('type') || '').toLowerCase())));
    const submit = named || formSubmit || null;
    const num = (el) => el ? idFor(el, interactiveRole(el, getComputedStyle(el)) || el.tagName.toLowerCase(), nameOf(el)) : null;
    return { url: location.href, username: num(username), password: num(password), code: num(code), submit: num(submit) };
  };

  // ---- file upload: the file input behind an element ----
  // Sites often hide the real <input type=file> behind a styled button or
  // label; find the input that element stands for.
  ab.fileInput = (id) => {
    const el = ab.get(id);
    const isFile = (e) => e && e.tagName === 'INPUT' && (e.getAttribute('type') || '').toLowerCase() === 'file';
    if (isFile(el)) return el;
    if (el.tagName === 'LABEL' && isFile(el.control)) return el.control;
    const inside = el.querySelector && el.querySelector('input[type=file]');
    if (inside) return inside;
    // A hidden field right beside the element (or beside the wrapper it is
    // in), or the only field in a small surrounding block.
    for (let n = el, depth = 0; n && n !== document.body && depth < 4; n = n.parentElement, depth++) {
      for (const sib of [n.nextElementSibling, n.previousElementSibling]) {
        if (isFile(sib) && !visible(sib)) return sib;
      }
      const found = n.parentElement ? n.parentElement.querySelectorAll('input[type=file]') : [];
      if (found.length === 1) return found[0];
      if (found.length > 1) break;
    }
    throw new Error(`[${id}] is not a file upload field, and none was found next to it`);
  };

  // ---- extract: tables, repeated items and structured data, as JSON ----
  const PRICE = /(?:[$€£¥₹]|\b(?:USD|EUR|GBP|CHF|JPY|INR)\b)\s?\d[\d.,]*|\d[\d.,]*\s?(?:[$€£¥₹₽]|zł|Kč|руб|\b(?:USD|EUR|GBP|CHF|kr)\b)/;
  const ITEM_TYPES = /^(Product|Offer|AggregateOffer|AggregateRating|Review|Article|NewsArticle|BlogPosting|Recipe|Event|Place|LocalBusiness|Organization|Person|JobPosting|Book|Movie|Course|SoftwareApplication|FAQPage|Question|Answer|HowTo|BreadcrumbList|ItemList|ListItem|VideoObject|Hotel|Restaurant|Flight|Vehicle)$/;
  const text = (el, n) => cut(clean(el.innerText || el.textContent), n);
  const shown = (el) => visible(el) && !hiddenReason(el);

  // Keep this decision local. Never send an image without a screenshot request.
  ab.chooseMode = () => {
    hiddenCache = new WeakMap();
    bgCache = new WeakMap();
    const root = document.querySelector('main, [role=main]') || document.body;
    if (!root) return 'full';
    const any = (selector) => Array.from(root.querySelectorAll(selector)).some(shown);
    if (any('input:not([type=hidden]):not([type=search]),textarea,select,[contenteditable=true],[role=textbox]')) return 'act';
    if (any('table,[role=table],[role=grid]') && extractTables().length) return 'extract';
    const article = root.matches('article') ? root : root.querySelector('article');
    if (article && shown(article) && article.innerText.length >= 400) return 'read';
    if (any('a[href], [role=listitem], .card, li') && extractLists().length) return 'extract';
    const length = root.innerText.trim().length;
    if (length < 100 && any('canvas,video')) return 'visual';
    if (length > 1000 && !any('button,[role=button]')) return 'read';
    if (any('button,[role=button]')) return 'act';
    return 'full';
  };

  const enabled = el => !el.matches(':disabled') && !el.closest('[inert],[aria-disabled=true]');
  ab.batchTarget = id => {
    const el = ab.get(id);
    const role = interactiveRole(el, getComputedStyle(el));
    return visible(el) && enabled(el) && ab.fps.get(id) === role + '|' + nameOf(el);
  };

  ab.matchesWait = (kind, value) => {
    if (kind === 'url') return location.href.includes(value);
    if (kind === 'text') return !!document.body && document.body.innerText.includes(value);
    hiddenCache = new WeakMap();
    bgCache = new WeakMap();
    let matches;
    try { matches = document.querySelectorAll(value); } catch { return 'invalid'; }
    const found = Array.from(matches).some(el => visible(el) && el.getClientRects().length &&
      (kind !== 'enabled' || enabled(el)));
    return kind === 'hidden' ? !found : found;
  };

  function extractTables() {
    const out = [];
    for (const t of document.querySelectorAll('table, [role=table], [role=grid]')) {
      // A table holding other tables is page layout; the inner ones hold the data.
      if (!shown(t) || t.querySelector('table, [role=table], [role=grid]')) continue;
      const native = t.tagName === 'TABLE';
      const trs = native ? Array.from(t.rows) : Array.from(t.querySelectorAll('[role=row]'));
      const rows = [];
      let headers = null;
      for (const tr of trs) {
        if (!visible(tr)) continue;
        const cells = native ? Array.from(tr.cells)
          : Array.from(tr.querySelectorAll('[role=cell],[role=gridcell],[role=columnheader],[role=rowheader]'));
        const values = cells.map((c) => text(c, 200));
        const isHead = cells.length && cells.every((c) => c.tagName === 'TH' || c.getAttribute('role') === 'columnheader');
        if (!headers && isHead && !rows.length) headers = values;
        else if (values.some((v) => v)) rows.push(values);
      }
      const width = Math.max(headers ? headers.length : 0, ...rows.map((r) => r.length), 0);
      if (rows.length < 1 || width < 2) continue;
      const caption = native && t.caption ? text(t.caption, 200) : clean(t.getAttribute('aria-label') || '');
      out.push({ caption: caption || null, headers, rows });
    }
    return out;
  }

  function itemOf(el) {
    const heading = el.querySelector('h1,h2,h3,h4,h5,h6,[role=heading]');
    const link = el.matches('a[href]') ? el : el.querySelector('a[href]');
    const all = text(el, 400);
    const title = heading ? text(heading, 200) : link ? text(link, 200) : null;
    const item = { title: title || null };
    if (link && link.href && !link.href.startsWith('javascript:')) item.link = link.href;
    const price = all.match(PRICE);
    if (price) item.price = price[0].trim();
    item.text = all;
    return item;
  }

  function extractLists() {
    const found = [];
    for (const parent of document.body ? document.body.querySelectorAll('*') : []) {
      if (parent.childElementCount < 3 || SKIP.has(parent.tagName) || parent.closest('table, nav, header, footer, [role=navigation]')) continue;
      const groups = new Map();
      for (const c of parent.children) {
        const sig = c.tagName + '.' + Array.from(c.classList).filter((k) => !/\d/.test(k)).sort().slice(0, 3).join('.');
        if (!groups.has(sig)) groups.set(sig, []);
        groups.get(sig).push(c);
      }
      for (const members of groups.values()) {
        if (members.length < 3 || members.length < parent.childElementCount * 0.6) continue;
        const items = members.filter((m) => shown(m) && clean(m.innerText).length >= 15);
        if (items.length < 3) continue;
        // Real records have a link, a heading, a price or an image each.
        const rich = items.filter((m) => m.matches('a[href]') || m.querySelector('a[href],h1,h2,h3,h4,h5,h6,img,[role=heading]') || PRICE.test(m.innerText));
        if (rich.length < items.length * 0.6) continue;
        found.push({ parent, items });
      }
    }
    // Keep the outermost lists: drop a list that sits inside another's item.
    const kept = found.filter((a) => !found.some((b) => b !== a && b.items.some((i) => i !== a.parent && i.contains(a.parent))));
    kept.sort((a, b) => b.items.length - a.items.length);
    return kept.slice(0, 6).map(({ parent, items }) => {
      const heading = parent.closest('section, article, main, div') && parent.parentElement
        ? parent.parentElement.querySelector(':scope > h1, :scope > h2, :scope > h3, :scope > [role=heading]') : null;
      return { heading: heading ? text(heading, 200) : null, items: items.map(itemOf) };
    });
  }

  function extractMetadata() {
    const out = [];
    const add = (o) => {
      if (!o || typeof o !== 'object') return;
      if (Array.isArray(o)) { o.forEach(add); return; }
      if (o['@graph']) { add(o['@graph']); return; }
      const types = [].concat(o['@type'] || []);
      if (types.some((t) => ITEM_TYPES.test(String(t)))) out.push(o);
    };
    for (const s of document.querySelectorAll('script[type="application/ld+json"]')) {
      try { add(JSON.parse(s.textContent)); } catch (_) { /* broken JSON-LD is common */ }
    }
    return out.slice(0, 20);
  }

  // JSON with one line per record: a table row or a list item stays on its
  // own line (cheap, and each line can be checked on its own), while the
  // structure around them is spread out.
  function layout(v, ind) {
    const flat = (x) => x === null || typeof x !== 'object' || (Array.isArray(x) ? x.every((y) => y === null || typeof y !== 'object') : false);
    if (flat(v) || Object.values(v).every(flat)) return JSON.stringify(v);
    const inner = ind + ' ';
    if (Array.isArray(v)) return v.length ? '[\n' + v.map((x) => inner + layout(x, inner)).join(',\n') + '\n' + ind + ']' : '[]';
    const entries = Object.entries(v);
    return '{\n' + entries.map(([k, x]) => inner + JSON.stringify(k) + ': ' + layout(x, inner)).join(',\n') + '\n' + ind + '}';
  }

  ab.extract = (maxChars) => {
    const tables = extractTables();
    const lists = extractLists();
    const metadata = extractMetadata();
    let truncated = false;
    let rows = 100;
    let keep = { tables: tables.length, lists: lists.length, metadata: metadata.length };
    const render = () => layout({
      tables: tables.slice(0, keep.tables).map((t) => ({ ...t, rows: t.rows.slice(0, rows), ...(t.rows.length > rows ? { more_rows: t.rows.length - rows } : {}) })),
      lists: lists.slice(0, keep.lists).map((l) => ({ ...l, items: l.items.slice(0, rows), ...(l.items.length > rows ? { more_items: l.items.length - rows } : {}) })),
      metadata: metadata.slice(0, keep.metadata).map((m) => { const j = JSON.stringify(m); return j.length > 3000 ? { truncated_json: j.slice(0, 3000) } : m; }),
    }, '');
    let body = render();
    while (body.length > maxChars && rows > 1) { rows = Math.floor(rows / 2); truncated = true; body = render(); }
    // Still too long: leave out whole parts, last ones first, so the JSON stays valid.
    for (const part of ['metadata', 'lists', 'tables']) {
      while (body.length > maxChars && keep[part] > 0) { keep[part]--; truncated = true; body = render(); }
    }
    return {
      url: location.href,
      title: document.title,
      body,
      truncated,
      summary: `${tables.length} table${tables.length === 1 ? '' : 's'}, ${lists.length} list${lists.length === 1 ? '' : 's'}, ${metadata.length} structured data item${metadata.length === 1 ? '' : 's'}`,
    };
  };

  // ---- cookie banners: reject optional cookies where possible ----
  const CMP_REJECT = [
    ['#onetrust-reject-all-handler', 'OneTrust'],
    ['#CybotCookiebotDialogBodyButtonDecline', 'Cookiebot'],
    ['#didomi-notice-disagree-button', 'Didomi'],
    ['.qc-cmp2-summary-buttons button[mode="secondary"]', 'Quantcast'],
    ['.fc-cta-do-not-consent', 'Google'],
    ['#sp-cc-rejectall-link', 'Amazon'],
    ['button.sp_choice_type_13, button.sp_choice_type_REJECT_ALL', 'Sourcepoint'],
    ['button[data-testid="uc-deny-all-button"]', 'Usercentrics'],
    ['.cky-btn-reject', 'CookieYes'],
    ['.osano-cm-denyAll', 'Osano'],
    ['.cmplz-deny', 'Complianz'],
    ['[data-tid="banner-decline"]', 'Termly'],
    ['.iubenda-cs-reject-btn', 'iubenda'],
    ['#truste-consent-required', 'TrustArc'],
    ['#cookiescript_reject', 'CookieScript'],
    ['.cm-btn-decline', 'Klaro'],
  ];
  const REJECT = /^(reject|decline|deny|refuse|disagree)( all| everything| optional| non-?essential| additional)?( cookies)?$|^(only |use only |accept only |allow only )?(strictly )?(necessary|essential|required)( cookies)?( only)?$|^continue without (accepting|agreeing|consent)|^(alle )?ablehnen$|^nur (notwendige|erforderliche)( cookies)?( akzeptieren)?$|^tout refuser$|^refuser( tout)?$|^continuer sans accepter$|^rechazar( todo| todas)?$|^rifiuta( tutto)?$|^(alles )?weigeren$/i;
  const CLOSE = /^(close|dismiss|×|✕|✖|schließen|fermer|cerrar|chiudi)$/i;
  const BANNER_WORDS = /cookie|consent|gdpr|datenschutz|your privacy|tracking/i;

  function roots() {
    const out = [document];
    for (const el of document.querySelectorAll('body > *, body > * > *')) if (el.shadowRoot) out.push(el.shadowRoot);
    return out;
  }
  function find(sel) {
    for (const r of roots()) { const el = r.querySelector(sel); if (el) return el; }
    return null;
  }

  ab.consentClicks = 0;
  ab.consent = () => {
    if (ab.consentClicks >= 2) return null;
    const press = (el, what) => { ab.consentClicks++; el.click(); return what; };
    for (const [sel, who] of CMP_REJECT) {
      const b = find(sel);
      if (b && visible(b)) return press(b, `cookie banner: rejected optional cookies (${who})`);
    }
    const containers = [];
    for (const r of roots()) {
      containers.push(...r.querySelectorAll('[role=dialog],[role=alertdialog],[aria-modal=true],[id*=cookie i],[class*=cookie i],[id*=consent i],[class*=consent i],[id*=gdpr i],[class*=gdpr i]'));
    }
    if (window.top !== window && document.body) containers.push(document.body); // consent frames
    let closeButton = null;
    for (const c of containers) {
      if (!visible(c)) continue;
      const text = c.innerText || '';
      if (text.length > 6000 || !BANNER_WORDS.test(text)) continue;
      for (const b of c.querySelectorAll('button, a, [role=button], input[type=button], input[type=submit]')) {
        if (!visible(b)) continue;
        const t = clean(b.innerText || b.value || b.getAttribute('aria-label'));
        if (REJECT.test(t)) return press(b, `cookie banner: rejected optional cookies ("${cut(t, 40)}")`);
        if (!closeButton && (CLOSE.test(t) || CLOSE.test(clean(b.getAttribute('aria-label'))))) closeButton = b;
      }
    }
    if (closeButton) return press(closeButton, 'cookie banner: closed without accepting');
    return null;
  };

  // ---- ad and annoyance hiding (rules come from the filter lists) ----
  ab.seenClasses = new Set();
  ab.seenIds = new Set();
  ab.hideStarted = false;
  // Classes and ids not reported before, so generic rules can be looked up.
  ab.newClassIds = () => {
    const first = !ab.hideStarted;
    ab.hideStarted = true;
    const classes = [], ids = [];
    for (const el of document.querySelectorAll('[class], [id]')) {
      if (el.id && !ab.seenIds.has(el.id)) { ab.seenIds.add(el.id); ids.push(el.id); }
      for (const c of el.classList) if (!ab.seenClasses.has(c)) { ab.seenClasses.add(c); classes.push(c); }
    }
    return { first, classes, ids };
  };
  ab.applyHide = (selectors) => {
    let style = ab.hideStyle;
    if (!style || !style.isConnected) {
      style = document.createElement('style');
      (document.head || document.documentElement).appendChild(style);
      ab.hideStyle = style;
    }
    let matched = 0;
    const rules = [];
    for (const sel of selectors) {
      try { matched += document.querySelectorAll(sel).length; rules.push(sel + '{display:none!important}'); } catch (_) {}
    }
    style.textContent += rules.join('\n') + '\n';
    return matched;
  };
})();
