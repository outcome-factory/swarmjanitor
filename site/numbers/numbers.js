// The numbers block of the mock-up. The final values are in the page; the script only plays the entrance once.
(function () {
  'use strict';
  var sec = document.getElementById('numbers'), D = window.SJ; if (!sec || !D) return;
  var reduce = matchMedia('(prefers-reduced-motion: reduce)').matches;
  var na = sec.querySelector('.na'), nb = sec.querySelector('.nb');
  var bar = document.getElementById('naBar'), pose = document.getElementById('naPose'), rac = pose.parentNode;
  var notch = document.getElementById('nbNotch');
  // One segment per kind, at its share of the pile. No numbers on them.
  var segs = D.ledger.map(function (r) { var i = document.createElement('i'); i.style.background = r.color; bar.appendChild(i); return { el: i, share: r.gb / D.freed * 100 }; });
  var T = [], played = {}, raf = 0;
  function at(ms, fn) { T.push(setTimeout(fn, ms)); }
  function counts() { return [].slice.call(na.querySelectorAll('[data-count]')); }
  [].forEach.call(na.querySelectorAll('[data-count]'), function (e) { e.dataset.final = e.textContent; });
  function count(ms) {
    var t0 = performance.now();
    (function f(now) {
      var k = Math.max(0, Math.min(1, (now - t0) / ms)), e = 1 - Math.pow(1 - k, 3);
      counts().forEach(function (el) { el.textContent = k < 1 ? el.dataset.final.replace(el.dataset.count, (el.dataset.count * e).toFixed(1)) : el.dataset.final; });
      if (k < 1) raf = requestAnimationFrame(f);
    })(t0);
  }
  function fill(on) { segs.forEach(function (s) { s.el.style.transition = 'none'; s.el.style.flexBasis = on ? s.share + '%' : '0%'; s.el.className = on ? 'full' : ''; }); bar.classList.toggle('ok', !on); }
  function settle() {
    T.forEach(clearTimeout); T = []; cancelAnimationFrame(raf);
    counts().forEach(function (el) { el.textContent = el.dataset.final; });
    fill(false); na.classList.remove('hot'); nb.classList.remove('drop'); notch.classList.remove('pop');
    pose.src = 'art/' + (document.documentElement.dataset.state === 'empty' ? 'hide' : 'happy') + '.webp';
  }
  function ready(look) {
    settle();
    if (reduce || document.documentElement.dataset.state === 'empty') return;
    if (look === 'a') { fill(true); na.classList.add('hot'); pose.src = 'art/munch.webp'; counts().forEach(function (el) { el.textContent = el.dataset.final.replace(el.dataset.count, '0.0'); }); }
    else nb.classList.add('drop');
  }
  function play(look) {
    if (reduce || document.documentElement.dataset.state === 'empty') return;
    if (look === 'a') {
      at(500, function () {
        count(2000);
        segs.forEach(function (s, k) {
          at(k * 230, function () {
            s.el.style.transition = ''; s.el.style.flexBasis = '0%'; s.el.className = '';
            if (k % 2) { rac.classList.remove('squash'); void rac.offsetWidth; rac.classList.add('squash'); }
          });
        });
        at(segs.length * 230 + 300, function () { bar.classList.add('ok'); pose.src = 'art/happy.webp'; na.classList.remove('hot'); });
      });
    } else {
      at(400, function () { notch.classList.add('pop'); });
      // The number is up in the notch first, then comes down into the panel.
      at(2400, function () { notch.classList.remove('pop'); nb.classList.remove('drop'); });
    }
  }
  function look() { return document.documentElement.dataset.look === 'b' ? 'b' : 'a'; }
  var visible = false;
  function run() {
    var l = look();
    if (played[l]) return;
    if (visible && document.documentElement.dataset.state !== 'empty') { played[l] = true; play(l); }
  }
  function reset() { played = {}; ready(look()); run(); }
  ready(look());
  addEventListener('mock:change', reset);
  // The review bar sets the look after this script, so read it again once the page is parsed.
  addEventListener('DOMContentLoaded', reset);
  if (!('IntersectionObserver' in window)) { settle(); return; }
  new IntersectionObserver(function (es) { visible = es[es.length - 1].isIntersecting; if (visible) run(); }, { rootMargin: '0px 0px -30% 0px' }).observe(sec);
})();
