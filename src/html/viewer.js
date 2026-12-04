/*
 * Big viewer: keyboard navigation and tag chips.
 *
 * A click on a tag chip toggles the list membership through XHR and repaints the
 * strip in place. If the file leaves the filtered sequence being viewed (it was
 * the last file of `?list=unknown`, say), the next file of the sequence takes
 * its place: image, buttons, status line and address bar are swapped without
 * reloading the page.
 */
(function () {
  'use strict';

  var tagsBox = document.getElementById('tags');
  if (!tagsBox || !window.XMLHttpRequest || !window.RPS) {
    return;
  }

  var body = document.body;
  var prefix = body.getAttribute('data-prefix');
  var filter = body.getAttribute('data-filter') || null;
  var index = parseInt(body.getAttribute('data-index'), 10);
  var position = parseInt(body.getAttribute('data-position'), 10);
  var page = parseInt(body.getAttribute('data-page'), 10);

  var img = document.querySelector('.big-img');
  var wrap = document.querySelector('.img-wrap');
  var full = document.getElementById('lnk-full');
  var download = document.getElementById('lnk-dl');
  var nameEl = document.querySelector('.fn-box strong');
  var metaEl = document.querySelector('.fn-meta');

  // Keyboard navigation: the arrow keys flip through the sequence (the current
  // list filter is kept in the links), Escape returns to the thumbnail grid.
  document.addEventListener('keydown', function (e) {
    var target = null;
    if (e.key === 'ArrowLeft') {
      target = document.getElementById('lnk-prev');
    } else if (e.key === 'ArrowRight') {
      target = document.getElementById('lnk-next');
    } else if (e.key === 'Escape') {
      target = document.getElementById('lnk-back');
    }
    if (target && target.getAttribute('href')) {
      location.href = target.href;
    }
  });

  function locUrl(suffix) {
    return prefix === '/' ? '/' + suffix : prefix + '/' + suffix;
  }

  /* Replaces a button by the markup the server rendered for its new state. */
  function setOuter(id, html) {
    var el = document.getElementById(id);
    if (el) {
      el.outerHTML = html;
    }
  }

  /* Tag strip: every known list, selected chips for the lists the file is in. */
  function renderChips(lists) {
    while (tagsBox.firstChild) {
      tagsBox.removeChild(tagsBox.firstChild);
    }
    for (var i = 0; i < lists.length; i++) {
      var name = lists[i].name;
      var active = lists[i].active;
      var href = locUrl('tag/' + index) + RPS.query({
        name: name,
        list: filter,
        page: page,
        big: position
      });
      var title = active
        ? "Remove this file from list '" + name + "'"
        : "Add this file to list '" + name + "'";
      tagsBox.appendChild(RPS.buildChip(name, active, href, title));
    }
  }

  function apply(data) {
    if (data.empty) {
      // Nothing is left in the filtered sequence: back to the grid.
      location.href = data.back_url;
      return;
    }
    var v = data.viewer;
    // The clicked chip is about to be replaced (and the buttons may be too).
    RPS.blurIfInside(tagsBox);
    RPS.blurIfInside(document.querySelector('.viewer-panel'));
    if (v) {
      index = v.index;
      position = v.position;
      page = v.page;
      setOuter('lnk-back', v.back_html);
      setOuter('lnk-prev', v.prev_html);
      setOuter('lnk-next', v.next_html);
      img.src = v.img_url;
      img.alt = v.name;
      wrap.href = v.full_url;
      full.href = v.full_url;
      download.href = v.orig_url;
      nameEl.textContent = v.name;
      metaEl.innerHTML = v.meta_html;
      document.title = v.title;
      history.replaceState(null, '', v.self_url);
    }
    renderChips(data.lists);
  }

  tagsBox.addEventListener('click', function (e) {
    var chip = RPS.closest(e.target, 'a.tag');
    if (!chip || !RPS.isPlainClick(e)) {
      return;
    }
    e.preventDefault();
    if (chip.getAttribute('data-busy') !== null) {
      return;
    }
    chip.setAttribute('data-busy', '1');
    RPS.getJSON(chip.href, function (err, data) {
      if (err) {
        chip.removeAttribute('data-busy');
        RPS.toast(err);
        return;
      }
      apply(data);
    });
  });
})();
