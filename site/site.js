(function () {
  'use strict';
  var D = window.SJ; if (!D) return;
  var reduce = matchMedia('(prefers-reduced-motion: reduce)').matches;
  var $ = function (id) { return document.getElementById(id); };
  var fmt = function (n) { return n.toFixed(1); };
  var MINUS = '−';
  var esc = function (t) { return String(t).replace(/[&<>"]/g, function (c) { return { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]; }); };
  function seen(el, fn, threshold) {
    if (!('IntersectionObserver' in window)) { fn(true); return; }
    new IntersectionObserver(function (es) { es.forEach(function (e) { fn(e.isIntersecting); }); }, { threshold: threshold || .35 }).observe(el);
  }
  function tween(ms, step, done) {
    var t0 = performance.now();
    (function f(now) { var k = Math.min(1, (now - t0) / ms); step(k); if (k < 1) requestAnimationFrame(f); else if (done) done(); })(t0);
  }

  /* 1. Both surfaces, each at one fixed size, scaled as one picture. */
  [].forEach.call(document.querySelectorAll('.fit'), function (fit) {
    // On a phone a scaled window has unreadable text: show it at its true size, the Mac cut to its right edge, the terminal scrolling sideways.
    var frame = fit.querySelector('.frame'), w = +fit.dataset.w, phone = matchMedia('(max-width: 760px)');
    function scale() { frame.style.transform = phone.matches ? 'translateX(' + (fit.dataset.edge === 'right' ? Math.min(0, fit.clientWidth - w) : 0) + 'px)' : 'scale(' + (fit.clientWidth / w) + ')'; }
    if ('ResizeObserver' in window) new ResizeObserver(scale).observe(fit); else addEventListener('resize', scale);
    scale();
  });

  /* 2. The Mac: the menu bar window in glass. Click the icon, Run now, the periods. Example numbers. */
  var SPACE = { '6h': ['6 hours', 6.2, 14], 'd': ['Day', 18.4, 52], 'w': ['Week', 97.3, 310], 'm': ['Month', 214.8, 960] };
  var st = { range: 'd', busy: false, done: false };
  var panel = $('panel'), mbi = $('mbi');
  function row(a, b) { return '<div class="run"><span class="nm">' + a + '</span><span class="gb">' + b + '</span></div>'; }
  function render() {
    var S = SPACE[st.range], top = SPACE.m[1];
    panel.innerHTML =
      '<div class="phead"><div><span class="free">Your Mac is cool</span></div><span class="pill">Cool</span></div>' +
      '<div class="blk inset"><div class="khead">Right now</div>' + (st.done ? 'Run now would delete 0 things' : 'Run now would delete 14 things, freeing 5.1 GB') + '</div>' +
      '<button class="pbtn" data-act="clean"' + (st.busy ? ' disabled' : '') + '>' + (st.busy ? 'Running…' : 'Run now') + '</button>' +
      '<div class="blk inset">' + row('Agents running', 3) + row('Stopped, not cleared', st.done ? 0 : 1) + row('Can be deleted now', st.done ? 0 : 14) + '</div>' +
      '<div class="blk inset"><div class="khead"><span>Space saved</span><span class="tabs2">' + Object.keys(SPACE).map(function (k) { return '<span data-range="' + k + '"' + (k === st.range ? ' class="on"' : '') + '>' + SPACE[k][0] + '</span>'; }).join('') + '</span></div>' +
      '<div class="bars">' + Object.keys(SPACE).map(function (k) { return '<span><i' + (k === st.range ? ' class="on"' : '') + ' style="height:' + Math.max(3, 36 * SPACE[k][1] / top).toFixed(0) + 'px"></i>' + SPACE[k][1] + ' GB</span>'; }).join('') + '</div>' +
      row('Times it stepped in', S[2]) + '</div>' +
      '<div class="pfoot"><span>Open the dashboard</span><span>Quit</span></div>';
  }
  var notch = $('notch'), nPose = $('nPose'), nWhat = $('nWhat'), nGb = $('nGb'), popT = [];
  function pop(what, gb, end) {
    popT.forEach(clearTimeout); popT = [];
    nWhat.textContent = what; nGb.textContent = gb; nPose.src = 'art/munch.webp';
    notch.classList.add('pop');
    popT.push(setTimeout(function () { nPose.src = 'art/' + (end || 'happy') + '.webp'; }, 1200));
    popT.push(setTimeout(function () { notch.classList.remove('pop'); }, 3400));
  }
  var lastTouch = 0;
  function clean() {
    if (st.busy) return;
    lastTouch = Date.now();
    if (st.done) { pop('Nothing finished yet', '0 GB', 'look'); return; }
    st.busy = true; render();
    setTimeout(function () { st.busy = false; st.done = true; render(); pop('14 things', MINUS + '5.1 GB'); }, 1600);
  }
  function setOpen(open) { panel.classList.toggle('shut', !open); mbi.classList.toggle('open', open); mbi.setAttribute('aria-expanded', String(open)); }
  mbi.addEventListener('click', function () { lastTouch = Date.now(); setOpen(panel.classList.contains('shut')); });
  panel.addEventListener('click', function (e) {
    var t = e.target.closest('[data-act],[data-range]'); if (!t) return;
    lastTouch = Date.now();
    if (t.dataset.range) { st.range = t.dataset.range; render(); } else clean();
  });
  render();
  // A session ends now and then: the notch shows what was cleared, then folds away.
  setTimeout(function () { pop('1 finished worktree', MINUS + '0.6 GB'); }, 1400);
  setInterval(function () { if (Date.now() - lastTouch > 9000 && !document.hidden) pop('1 finished worktree', MINUS + '0.6 GB'); }, 11000);

  /* 3. The terminal: three real commands, in turn. */
  var tui = $('tui');
  function drawScreen(rows) {
    tui.textContent = '';
    rows.forEach(function (cells) {
      var line = document.createElement('div'); line.className = 'r';
      [].concat(typeof cells === 'string' ? [cells] : cells).forEach(function (c) {
        var t = typeof c === 'string' ? c : c[0], k = typeof c === 'string' ? '' : c[1];
        var s = document.createElement(k === 'b' ? 'b' : 'span'); s.textContent = t; if (k && k !== 'b') s.className = k;
        line.appendChild(s);
      });
      tui.appendChild(line);
    });
  }
  // The screens cycle only while the window is in view; with reduced motion it shows one still screen.
  var SEQ = [['preview', 5200], ['explain', 3800], ['help', 3800]], at = 0, T4 = null;
  function step() { drawScreen(D.screens[SEQ[at][0]]); T4 = setTimeout(step, SEQ[at][1]); at = (at + 1) % SEQ.length; }
  drawScreen(D.screens.preview);
  if (!reduce) seen(tui, function (on) { clearTimeout(T4); T4 = null; if (on) step(); });

  /* 4. The beats reveal as they come into view; the raccoon pops up beside each heading. */
  [].forEach.call(document.querySelectorAll('.beat:not(#numbers) .head h2, .beat:not(#numbers) .head p, .sources, .watch, .states, .proof, .pv'), function (el) {
    el.classList.add('rv'); seen(el, function (on) { if (on) el.classList.add('in'); }, .2);
  });
  [].forEach.call(document.querySelectorAll('.rac-pop'), function (r) {
    r.innerHTML = '<img class="a" src="art/hide.webp" alt=""><img class="b" src="art/' + r.dataset.pose + '.webp" alt="">';
    if (reduce) { r.classList.add('up'); return; }
    var t = null;
    seen(r, function (on) { clearTimeout(t); if (on) t = setTimeout(function () { r.classList.add('up'); }, 380); else r.classList.remove('up'); }, .6);
  });
  [].forEach.call(document.querySelectorAll('.shelf li'), function (li) { li.insertAdjacentHTML('afterbegin', '<svg aria-hidden="true"><use href="#i-lock"/></svg>'); });

  // Beat 2: one bar for the 152 GB, split by kind, labels on the segments.
  var big = D.ledger.map(function (r) {
    var i = document.createElement('i'); i.style.background = r.color; i.title = r.what + ', ' + fmt(r.gb) + ' GB';
    i.innerHTML = '<b>' + fmt(r.gb) + '</b><span>' + esc(r.what) + '</span>';
    if (r.gb / D.freed < .09) i.querySelector('span').style.display = 'none';
    if (r.gb / D.freed < .045) i.querySelector('b').style.display = 'none';
    $('stack').appendChild(i); return { el: i, r: r };
  });
  D.ledger.forEach(function (r) { var li = document.createElement('li'); li.style.setProperty('--c', r.color); li.innerHTML = '<span>' + esc(r.what) + '</span><b>' + fmt(r.gb) + ' GB</b>'; $('legend').appendChild(li); });
  function grow(on) { big.forEach(function (x, k) { x.el.style.transitionDelay = (on ? k * .12 : 0) + 's'; x.el.style.flexBasis = on ? (x.r.gb / D.freed * 100) + '%' : '0%'; }); }
  if (reduce) grow(true); else seen($('stack'), function (on) { if (on) grow(true); });

  // Beat 3: the disk fills and the session stops; then trash-panda clears it, kind by kind.
  var junk3 = $('junk3'), free3 = $('free3'), back3 = $('back3'), pose3 = $('b3pose'), rac3 = pose3.parentNode, ok3 = $('b3ok'), ag3 = $('agents3'), mb3 = $('b3mbi'), mb3T = $('b3mbiT'), cap3 = free3.parentNode.parentNode;
  var segs3 = D.ledger.map(function (r) { var i = document.createElement('i'); i.style.background = r.color; junk3.appendChild(i); return { el: i, r: r, gone: false }; });
  var T3 = [];
  function sizeJunk() { var W = junk3.parentNode.clientWidth; segs3.forEach(function (x) { if (!x.gone) x.el.style.width = (x.r.gb / D.total * W) + 'px'; }); }
  function agents(run) { ag3.classList.toggle('stopped', !run); [].forEach.call(ag3.querySelectorAll('em'), function (e) { e.textContent = run ? 'running' : 'stopped'; }); }
  function face(p) { pose3.src = 'art/' + p + '.webp'; rac3.classList.remove('squash'); void rac3.offsetWidth; rac3.classList.add('squash'); }
  function full3() {
    segs3.forEach(function (x) { x.gone = false; x.el.style.transition = 'none'; });
    sizeJunk();
    free3.textContent = fmt(D.low) + ' GB'; back3.textContent = ''; cap3.classList.remove('ok'); junk3.parentNode.classList.remove('ok');
    ok3.classList.remove('on'); agents(false); face('worry');
    mb3.className = 'mbi crit'; mb3T.textContent = '';
  }
  function end3() {
    segs3.forEach(function (x) { x.gone = true; x.el.style.transition = 'none'; x.el.style.width = '0'; });
    free3.textContent = fmt(D.start) + ' GB'; back3.textContent = MINUS + fmt(D.freed) + ' GB of junk'; cap3.classList.add('ok'); junk3.parentNode.classList.add('ok');
    ok3.classList.add('on'); agents(true); face('happy'); mb3.className = 'mbi'; mb3T.textContent = '';
  }
  function play3() {
    T3.forEach(clearTimeout); T3 = [];
    full3();
    var sum = 0;
    T3.push(setTimeout(function () { ok3.classList.add('on'); face('munch'); mb3.className = 'mbi'; }, 1800));
    segs3.forEach(function (x, k) {
      T3.push(setTimeout(function () {
        sum += x.r.gb; x.gone = true;
        x.el.style.transition = 'width .6s cubic-bezier(.2,.8,.2,1)'; x.el.style.width = '0';
        free3.textContent = fmt(D.low + sum) + ' GB'; back3.textContent = MINUS + fmt(sum) + ' GB'; mb3T.textContent = MINUS + fmt(sum) + ' GB';
        if (k % 2) face('munch');
      }, 2300 + k * 620));
    });
    T3.push(setTimeout(end3, 2300 + segs3.length * 620 + 400));
  }
  addEventListener('resize', sizeJunk);
  if (reduce) end3(); else { full3(); seen($('b3'), function (on) { T3.forEach(clearTimeout); if (on) play3(); }, .5); }

  /* 5. The proof: every check must pass, or the item is kept. Reasons are in the judge's order. */
  var CHECKS = [
    ['Its owner is over', 'a session archived, a run finished', 'its owner is alive'],
    ['Nothing is using it', 'every kind', 'a process, an open file or a lock'],
    ['No work is saved only there', 'git checkouts and copies', 'changes or commits no remote has'],
    ['It is not protected, and safe to touch', 'the never list', 'protected'],
    ['It has been idle long enough', 'no known owner: 7 days, 1 when disk is low', 'changed lately'],
    ['Still true just before the delete', 'it asks again', 'changed before the delete']
  ];
  var ol = $('checks');
  var lis = CHECKS.map(function (c) {
    var li = document.createElement('li');
    li.innerHTML = '<span class="q"></span><span class="no"><b></b></span>';
    li.querySelector('.q').innerHTML = esc(c[0]) + '<small>' + esc(c[1]) + '</small>';
    li.querySelector('.no b').textContent = 'kept: ' + c[2];
    ol.appendChild(li); return li;
  });
  var T5 = [];
  if (reduce) lis.forEach(function (l) { l.classList.add('lit'); });
  else seen($('safe'), function (on) {
    T5.forEach(clearTimeout); T5 = [];
    lis.forEach(function (l, k) { if (!on) l.classList.remove('lit'); else T5.push(setTimeout(function () { l.classList.add('lit'); }, 300 + k * 380)); });
  }, .3);

  // Preview: what a run would do, and nothing done.
  [['remove folder', '…/worktrees/fix-login-form'], ['remove folder', '…/new-cart/node_modules'], ['end process', 'node, idle dev server'], ['end process', 'Chrome, no parent'], ['remove folder', 'Chrome\'s temporary copy']]
    .forEach(function (r) { var li = document.createElement('li'); li.innerHTML = '<span>' + r[0] + '</span><span>' + esc(r[1]) + '</span>'; $('ghost').appendChild(li); });

  /* 6. Clones: the count the repository publishes; hidden when it cannot be read. */
  fetch('https://raw.githubusercontent.com/outcome-factory/swarmjanitor/badges/clones.json').then(function (r) { return r.ok ? r.json() : null; }).then(function (j) {
    if (!j || !j.total_short) return;
    var li = $('clones'); li.querySelector('b').textContent = j.total_short; li.hidden = false;
  }).catch(function () {});
})();
