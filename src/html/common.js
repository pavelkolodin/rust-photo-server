/*
 * Helpers shared by gallery.js (thumbnail grid) and viewer.js (big viewer).
 *
 * Plain ES5 and no dependencies: the scripts are inlined into the HTML and the
 * pages must keep working in an isolated LAN, including from older mobile
 * browsers.
 */
var RPS = (function () {
  'use strict';

  function matches(el, selector) {
    var fn = el.matches || el.msMatchesSelector || el.webkitMatchesSelector;
    return fn ? fn.call(el, selector) : false;
  }

  /* Closest ancestor (or the element itself) matching a CSS selector. */
  function closest(el, selector) {
    while (el) {
      if (el.nodeType === 1 && matches(el, selector)) {
        return el;
      }
      el = el.parentNode;
    }
    return null;
  }

  /* Left button without modifier keys: the only click we take over from the browser. */
  function isPlainClick(e) {
    return e.button === 0 && !e.metaKey && !e.ctrlKey && !e.shiftKey && !e.altKey;
  }

  /*
   * Builds "?a=1&b=2" the same way the server does: null/empty values and
   * page=1 are left out, everything else is percent-encoded.
   */
  function query(params) {
    var parts = [];
    for (var key in params) {
      if (!Object.prototype.hasOwnProperty.call(params, key)) {
        continue;
      }
      var value = params[key];
      if (value === null || value === undefined || value === '') {
        continue;
      }
      if (key === 'page' && value <= 1) {
        continue;
      }
      parts.push(encodeURIComponent(key) + '=' + encodeURIComponent(value));
    }
    return parts.length ? '?' + parts.join('&') : '';
  }

  /*
   * GET + JSON over XMLHttpRequest. `cb(err, data)` is called exactly once.
   * The X-Requested-With header is what makes the server answer JSON instead of
   * a redirect (see handle_toggle_tag in src/server.rs).
   */
  function getJSON(url, cb) {
    var xhr = new XMLHttpRequest();
    xhr.open('GET', url, true);
    xhr.setRequestHeader('X-Requested-With', 'XMLHttpRequest');
    xhr.setRequestHeader('Accept', 'application/json');
    xhr.onload = function () {
      if (xhr.status < 200 || xhr.status >= 300) {
        var text = String(xhr.responseText || '').slice(0, 120);
        cb('Server answered ' + xhr.status + (text ? ': ' + text : ''));
        return;
      }
      var data = null;
      try {
        data = JSON.parse(xhr.responseText);
      } catch (err) {
        cb('Malformed server answer');
        return;
      }
      cb(null, data);
    };
    xhr.onerror = function () {
      cb('Network error');
    };
    xhr.send();
  }

  /*
   * Drops the focus when the focused element is about to be removed or
   * replaced. Browsers that implement the "focus fixup rule" scroll the page
   * back to the top when the focused element disappears, which would undo the
   * scroll position the gallery keeps.
   */
  function blurIfInside(root) {
    var a = document.activeElement;
    if (a && a !== document.body && root && root.contains(a) && a.blur) {
      a.blur();
    }
  }

  /* Shows a short message in the #toast line for a few seconds. */
  var toastTimer = null;
  function toast(message) {
    var el = document.getElementById('toast');
    if (!el) {
      return;
    }
    el.textContent = message;
    el.hidden = false;
    if (toastTimer) {
      clearTimeout(toastTimer);
    }
    toastTimer = setTimeout(function () {
      el.hidden = true;
    }, 4000);
  }

  /* CSS classes of a tag chip (same rules as tag_class() in src/html/components.rs). */
  function chipClass(name, active) {
    if (name === 'D') {
      return active ? 'tag tag-d' : 'tag tag-d-off';
    }
    return active ? 'tag tag-on' : 'tag tag-off';
  }

  /* One clickable tag chip; `data-name` tells the scripts which list it toggles. */
  function buildChip(name, active, href, title) {
    var a = document.createElement('a');
    a.className = chipClass(name, active);
    a.setAttribute('data-name', name);
    a.href = href;
    a.title = title;
    a.textContent = name;
    return a;
  }

  return {
    closest: closest,
    isPlainClick: isPlainClick,
    query: query,
    getJSON: getJSON,
    blurIfInside: blurIfInside,
    toast: toast,
    chipClass: chipClass,
    buildChip: buildChip
  };
})();
