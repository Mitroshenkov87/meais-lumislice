/* Lumislice landing page: OS detection, release links, lightbox, tabs. */
(function () {
  'use strict';

  var root = document.documentElement;
  root.classList.add('js');

  var LANG = root.lang === 'ru' ? 'ru' : 'en';
  var T = {
    en: { mb: 'MB', copy: 'Copy', copied: 'Copied', close: 'Close', prev: 'Previous screenshot', next: 'Next screenshot' },
    ru: { mb: 'МБ', copy: 'Копировать', copied: 'Скопировано', close: 'Закрыть', prev: 'Предыдущий снимок', next: 'Следующий снимок' }
  }[LANG];

  function $all(sel, ctx) {
    return Array.prototype.slice.call((ctx || document).querySelectorAll(sel));
  }

  /* ---------- OS detection ---------- */
  function detectOS() {
    var ua = navigator.userAgent || '';
    var platform = '';
    var hint = '';
    if (navigator.userAgentData && navigator.userAgentData.platform) {
      hint = navigator.userAgentData.platform;
    }
    platform = hint + ' ' + (navigator.platform || '') + ' ' + ua;
    if (/android|cros|chrome os/i.test(platform) || /android|CrOS/i.test(ua)) return 'other';
    if (/^win|windows/i.test(platform)) return 'windows';
    if (/linux|x11|ubuntu|debian|fedora/i.test(platform)) return 'linux';
    return 'other';
  }

  var OS = detectOS();

  // Make the Linux button the main one for Linux visitors (CSS orders by class).
  if (OS === 'linux') {
    $all('.dl-buttons').forEach(function (box) {
      $all('.dl-btn', box).forEach(function (btn) {
        var isLinux = btn.getAttribute('data-os') === 'linux';
        btn.classList.toggle('is-primary', isLinux);
        btn.classList.toggle('is-secondary', !isLinux);
      });
    });
  }

  /* ---------- Install tabs ---------- */
  var tabs = $all('[role="tab"]');

  function selectTab(name, focus) {
    tabs.forEach(function (tab) {
      var on = tab.getAttribute('data-tab') === name;
      tab.setAttribute('aria-selected', on ? 'true' : 'false');
      tab.tabIndex = on ? 0 : -1;
      var panel = document.getElementById(tab.getAttribute('aria-controls'));
      if (panel) panel.hidden = !on;
      if (on && focus) tab.focus();
    });
  }

  if (tabs.length) {
    tabs.forEach(function (tab, i) {
      tab.addEventListener('click', function () {
        selectTab(tab.getAttribute('data-tab'));
      });
      tab.addEventListener('keydown', function (e) {
        var d = e.key === 'ArrowRight' ? 1 : e.key === 'ArrowLeft' ? -1 : 0;
        if (!d) return;
        e.preventDefault();
        selectTab(tabs[(i + d + tabs.length) % tabs.length].getAttribute('data-tab'), true);
      });
    });
    selectTab(OS === 'linux' ? 'linux' : 'windows');
  }

  /* ---------- Optional live links on localized release listings ---------- */
  var API = 'https://api.github.com/repos/Mitroshenkov87/meais-lumislice/releases/latest';
  var CACHE_KEY = 'lumislice-release-v1';
  var CACHE_MS = 15 * 60 * 1000;
  var PATTERNS = {
    'win-setup': /-windows-x86_64-setup\.exe$/i,
    'win-zip': /-windows-x86_64\.zip$/i,
    'linux-appimage': /\.AppImage$/i,
    'linux-deb': /_amd64\.deb$/i,
    'linux-targz': /-linux-x86_64\.tar\.gz$/i,
  };

  function formatSize(bytes) {
    var mb = bytes / (1024 * 1024);
    var n;
    try {
      n = mb.toLocaleString(LANG, { maximumFractionDigits: mb < 10 ? 1 : 0 });
    } catch (e) {
      n = mb.toFixed(mb < 10 ? 1 : 0);
    }
    return n + ' ' + T.mb;
  }

  function pickAssets(rel) {
    var out = { tag: String(rel.tag_name || ''), assets: {} };
    (rel.assets || []).forEach(function (a) {
      var url = String(a.browser_download_url || '');
      if (url.indexOf('https://github.com/') !== 0) return;
      Object.keys(PATTERNS).forEach(function (key) {
        if (!out.assets[key] && PATTERNS[key].test(a.name || '')) {
          out.assets[key] = { url: url, size: Number(a.size) || 0, name: String(a.name) };
        }
      });
    });
    return out;
  }

  function applyRelease(data) {
    if (!data || !data.assets) return;
    $all('[data-asset]').forEach(function (link) {
      var asset = data.assets[link.getAttribute('data-asset')];
      if (!asset) return;
      link.href = asset.url;
      link.title = asset.name;
    });
    $all('[data-size]').forEach(function (el) {
      var asset = data.assets[el.getAttribute('data-size')];
      if (asset && asset.size) el.textContent = ' · ' + formatSize(asset.size);
    });
    if (data.tag) {
      $all('[data-version]').forEach(function (el) {
        el.textContent = data.tag;
      });
      $all('[data-release-info]').forEach(function (el) {
        el.hidden = false;
      });
    }
  }

  function loadRelease() {
    try {
      var cached = JSON.parse(sessionStorage.getItem(CACHE_KEY) || 'null');
      if (cached && Date.now() - cached.time < CACHE_MS) {
        applyRelease(cached.data);
        return;
      }
    } catch (e) { /* ignore */ }

    if (!window.fetch) return;
    fetch(API, { headers: { Accept: 'application/vnd.github+json' } })
      .then(function (r) {
        if (!r.ok) throw new Error('HTTP ' + r.status);
        return r.json();
      })
      .then(function (rel) {
        var data = pickAssets(rel);
        try {
          sessionStorage.setItem(CACHE_KEY, JSON.stringify({ time: Date.now(), data: data }));
        } catch (e) { /* ignore */ }
        applyRelease(data);
      })
      .catch(function () { /* keep the releases/latest fallback links */ });
  }

  if ($all('[data-asset]').length) loadRelease();

  /* ---------- Copy buttons on code blocks ---------- */
  if (navigator.clipboard && window.isSecureContext) {
    $all('pre[data-copy]').forEach(function (pre) {
      var btn = document.createElement('button');
      btn.type = 'button';
      btn.className = 'copy-btn';
      btn.textContent = T.copy;
      pre.classList.add('has-copy');
      pre.appendChild(btn);
      btn.addEventListener('click', function () {
        var code = pre.querySelector('code');
        navigator.clipboard.writeText((code || pre).textContent.trim()).then(function () {
          btn.textContent = T.copied;
          btn.classList.add('is-done');
          setTimeout(function () {
            btn.textContent = T.copy;
            btn.classList.remove('is-done');
          }, 1600);
        });
      });
    });
  }


  /* ---------- Copy buttons on wallet / inline text ---------- */
  $all('[data-copy-text]').forEach(function (btn) {
    btn.addEventListener('click', function () {
      var val = btn.getAttribute('data-copy-text') || '';
      var done = function () {
        btn.textContent = T.copied;
        btn.classList.add('is-done');
        setTimeout(function () {
          btn.textContent = T.copy;
          btn.classList.remove('is-done');
        }, 1800);
      };
      if (navigator.clipboard && window.isSecureContext) {
        navigator.clipboard.writeText(val).then(done);
      } else {
        var ta = document.createElement('textarea');
        ta.value = val;
        ta.style.position = 'fixed';
        ta.style.opacity = '0';
        document.body.appendChild(ta);
        ta.select();
        try { document.execCommand('copy'); done(); } finally { document.body.removeChild(ta); }
      }
    });
  });

  /* ---------- Lightbox ---------- */
  var shots = $all('[data-lightbox]');
  if (!shots.length) return;

  var ICON = function (id) {
    return '<svg class="ic" aria-hidden="true"><use href="#' + id + '"/></svg>';
  };

  var box = document.createElement('div');
  box.className = 'lightbox';
  box.hidden = true;
  box.setAttribute('role', 'dialog');
  box.setAttribute('aria-modal', 'true');
  box.innerHTML =
    '<button type="button" class="lb-btn lb-close">' + ICON('i-close') + '</button>' +
    '<button type="button" class="lb-btn lb-prev">' + ICON('i-left') + '</button>' +
    '<button type="button" class="lb-btn lb-next">' + ICON('i-right') + '</button>' +
    '<img alt="">' +
    '<p class="lightbox-cap"></p>';
  document.body.appendChild(box);

  var img = box.querySelector('img');
  var cap = box.querySelector('.lightbox-cap');
  var btnClose = box.querySelector('.lb-close');
  var btnPrev = box.querySelector('.lb-prev');
  var btnNext = box.querySelector('.lb-next');
  btnClose.setAttribute('aria-label', T.close);
  btnPrev.setAttribute('aria-label', T.prev);
  btnNext.setAttribute('aria-label', T.next);
  if (shots.length < 2) {
    btnPrev.hidden = true;
    btnNext.hidden = true;
  }

  var current = 0;
  var lastFocus = null;

  function show(i) {
    current = (i + shots.length) % shots.length;
    var a = shots[current];
    var caption = a.getAttribute('data-caption') || '';
    img.src = a.getAttribute('href');
    img.alt = caption;
    cap.textContent = caption;
    box.setAttribute('aria-label', caption);
  }

  function open(i) {
    lastFocus = document.activeElement;
    show(i);
    box.hidden = false;
    document.body.classList.add('noscroll');
    btnClose.focus();
  }

  function close() {
    box.hidden = true;
    document.body.classList.remove('noscroll');
    img.removeAttribute('src');
    if (lastFocus && lastFocus.focus) lastFocus.focus();
  }

  shots.forEach(function (a, i) {
    a.addEventListener('click', function (e) {
      if (e.ctrlKey || e.metaKey || e.shiftKey || e.button === 1) return;
      e.preventDefault();
      open(i);
    });
  });

  btnPrev.addEventListener('click', function (e) {
    e.stopPropagation();
    show(current - 1);
  });
  btnNext.addEventListener('click', function (e) {
    e.stopPropagation();
    show(current + 1);
  });
  box.addEventListener('click', close);

  document.addEventListener('keydown', function (e) {
    if (box.hidden) return;
    if (e.key === 'Escape') {
      e.preventDefault();
      close();
    } else if (e.key === 'ArrowLeft' && shots.length > 1) {
      show(current - 1);
    } else if (e.key === 'ArrowRight' && shots.length > 1) {
      show(current + 1);
    } else if (e.key === 'Tab') {
      // keep focus inside the dialog
      var f = [btnClose, btnPrev, btnNext].filter(function (b) { return !b.hidden; });
      var idx = f.indexOf(document.activeElement);
      e.preventDefault();
      f[(idx + (e.shiftKey ? -1 : 1) + f.length) % f.length].focus();
    }
  });
})();
