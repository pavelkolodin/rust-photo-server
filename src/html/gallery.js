/*
 * Thumbnail grid as a single-page app.
 *
 * The server renders the first page; from then on this script keeps the page up
 * to date through XHR (wire format: src/api.rs) and never reloads the document:
 *
 *   - a pager button or a list filter chip asks the server for another set of
 *     files and swaps the cards; history.pushState keeps the URL shareable and
 *     the Back button working;
 *   - a tag chip toggles list membership and is repainted in place. If the file
 *     no longer belongs to the list being viewed, its card is removed, the
 *     cards after it move one slot up, and one more file is fetched from the
 *     server to fill the last slot.
 *
 * Layout contract (style.css): a card has a fixed size, so neither a missing
 * image nor a changed set of cards can move anything. The only thing that may
 * shorten the grid is a smaller result set (last page, end of a list); the
 * previous height is then kept as min-height until the next navigation, so even
 * a page scrolled to the very bottom does not jump.
 */
(function () {
  'use strict';

  var grid = document.getElementById('grid');
  if (!grid || !window.XMLHttpRequest || !window.RPS) {
    return;
  }

  var prefix = grid.getAttribute('data-prefix');
  var apiUrl = grid.getAttribute('data-api');
  var thumbSize = parseInt(grid.getAttribute('data-ts'), 10) || 300;
  var perPage = parseInt(grid.getAttribute('data-per-page'), 10) || 1;

  /* The view currently on screen; `items` mirrors the `.th` cards of the grid. */
  var state = {
    filter: grid.getAttribute('data-filter') || null,
    page: parseInt(grid.getAttribute('data-page'), 10) || 1,
    total: parseInt(grid.getAttribute('data-total'), 10) || 0,
    totalPages: parseInt(grid.getAttribute('data-total-pages'), 10) || 1,
    offset: 0,
    items: []
  };
  state.offset = (state.page - 1) * perPage;

  var pagers = document.querySelectorAll('.pager');
  var tagbar = document.querySelector('.tagbar');
  var info = document.querySelector('.hdr-info');

  var EMPTY_TEXT = 'No supported image or video files found in this directory (or in this list).';

  /* Bumped by every navigation; answers of superseded requests are ignored. */
  var generation = 0;

  /* Minimum height currently enforced on the grid (0 = none). */
  var minHeight = 0;
  var lastWidth = grid.clientWidth;

  // ---- URLs -------------------------------------------------------------

  function locUrl(suffix) {
    return prefix === '/' ? '/' + suffix : prefix + '/' + suffix;
  }

  function galleryUrl(filter, page) {
    return prefix + RPS.query({ list: filter, page: page });
  }

  function viewUrl(id) {
    return locUrl('big/' + id) + RPS.query({ list: state.filter, page: state.page });
  }

  function toggleUrl(id, name) {
    return locUrl('tag/' + id) + RPS.query({ name: name, list: state.filter, page: state.page });
  }

  // ---- Thumbnail cards --------------------------------------------------

  function downloadIcon() {
    var tpl = document.getElementById('ico-download');
    if (tpl && tpl.content && tpl.content.firstChild) {
      return tpl.content.firstChild.cloneNode(true);
    }
    return document.createDocumentFragment();
  }

  function renderChips(box, item) {
    while (box.firstChild) {
      box.removeChild(box.firstChild);
    }
    var i;
    for (i = 0; i < item.tags.length; i++) {
      box.appendChild(RPS.buildChip(
        item.tags[i],
        true,
        toggleUrl(item.id, item.tags[i]),
        "Remove from list '" + item.tags[i] + "'"
      ));
    }
    box.appendChild(RPS.buildChip(
      'D',
      item.d,
      toggleUrl(item.id, 'D'),
      item.d ? "Remove from the delete list 'D'" : "Add to the delete list 'D'"
    ));
  }

  /* Builds the card of one file; the markup and classes match the server-rendered ones. */
  function buildCard(item) {
    var el = document.createElement('div');
    el.className = 'th';
    el.setAttribute('data-id', item.id);

    var link = document.createElement('a');
    link.className = 'th-link';
    link.href = viewUrl(item.id);
    link.title = '#' + item.id + ': ' + item.name;

    var img = document.createElement('img');
    img.src = locUrl('th/' + item.id);
    img.width = thumbSize;
    img.height = thumbSize;
    img.alt = item.name;
    img.loading = 'lazy';
    link.appendChild(img);

    var meta = document.createElement('div');
    meta.className = 'th-meta';

    var size = document.createElement('span');
    size.className = 'th-sz';
    size.textContent = item.size;

    var name = document.createElement('span');
    name.className = 'th-fn';
    name.title = item.name;
    name.textContent = item.name;

    var download = document.createElement('a');
    download.className = 'th-dl';
    download.href = locUrl('original/' + item.id);
    download.setAttribute('download', '');
    download.title = 'Download original: ' + item.name;
    download.appendChild(downloadIcon());

    meta.appendChild(size);
    meta.appendChild(name);
    meta.appendChild(download);

    var tags = document.createElement('div');
    tags.className = 'th-tags';
    renderChips(tags, item);

    el.appendChild(link);
    el.appendChild(meta);
    el.appendChild(tags);
    return el;
  }

  function fromDto(dto) {
    return {
      id: dto.id,
      name: dto.name,
      size: dto.size,
      tags: dto.tags.slice(),
      d: !!dto.d,
      el: null
    };
  }

  /* Reads the server-rendered cards into `state.items`. */
  function readDom() {
    var cards = grid.querySelectorAll('.th');
    var i;
    var j;
    for (i = 0; i < cards.length; i++) {
      var item = { id: parseInt(cards[i].getAttribute('data-id'), 10), name: '', size: '', tags: [], d: false, el: cards[i] };
      var chips = cards[i].querySelectorAll('.th-tags .tag');
      for (j = 0; j < chips.length; j++) {
        var name = chips[j].getAttribute('data-name');
        if (name === 'D') {
          item.d = chips[j].classList.contains('tag-d');
        } else {
          item.tags.push(name);
        }
      }
      state.items.push(item);
    }
  }

  function findItem(id) {
    for (var i = 0; i < state.items.length; i++) {
      if (state.items[i].id === id) {
        return i;
      }
    }
    return -1;
  }

  // ---- Page state -------------------------------------------------------

  /* Applies counters and the surrounding markup (pager, filter bar, header, title). */
  function applyGalleryState(g) {
    state.filter = g.filter;
    state.page = g.page;
    state.total = g.total;
    state.totalPages = g.total_pages;
    state.offset = g.offset;
    var i;
    for (i = 0; i < pagers.length; i++) {
      pagers[i].innerHTML = g.pager_html;
    }
    if (tagbar) {
      tagbar.innerHTML = g.tagbar_html;
    }
    if (info) {
      info.innerHTML = g.info_html;
    }
    document.title = g.title;
  }

  /* The "nothing to show" box lives inside the grid and takes a full row. */
  function updateEmpty() {
    var box = grid.querySelector('.empty');
    if (state.total > 0) {
      if (box) {
        box.hidden = true;
      }
      return;
    }
    if (!box) {
      box = document.createElement('div');
      box.className = 'empty';
      box.textContent = EMPTY_TEXT;
      grid.appendChild(box);
    }
    box.hidden = false;
  }

  // ---- Height lock ------------------------------------------------------

  /* Freezes the current height of the grid before its content shrinks. */
  function lockHeight() {
    minHeight = grid.offsetHeight;
    grid.style.minHeight = minHeight + 'px';
  }

  /* Height of the cards alone: what the grid would be without the lock. */
  function contentHeight() {
    var last = grid.lastElementChild;
    while (last && last.hidden) {
      last = last.previousElementSibling;
    }
    if (!last) {
      return 0;
    }
    return last.getBoundingClientRect().bottom - grid.getBoundingClientRect().top;
  }

  /*
   * Releases the lock once the new content is at least as tall as the lock.
   * The lock itself is never taken off to measure: a grid that is briefly
   * shorter than the page would let the browser clamp the scroll position.
   */
  function relaxHeight() {
    if (minHeight && contentHeight() + 0.5 >= minHeight) {
      minHeight = 0;
      grid.style.minHeight = '';
    }
  }

  function releaseHeight() {
    minHeight = 0;
    grid.style.minHeight = '';
  }

  /* The grid, the pagers and the filter bar are about to be replaced. */
  function blurReplaced() {
    var i;
    RPS.blurIfInside(grid);
    for (i = 0; i < pagers.length; i++) {
      RPS.blurIfInside(pagers[i]);
    }
    RPS.blurIfInside(tagbar);
  }

  // ---- Navigation: another page or another list filter ------------------

  /*
   * Replaces the set of thumbnails. `anchor` is the pager the click happened in:
   * it stays under the cursor, so paging from the bottom of the page keeps the
   * bottom pager in place. A filter switch is a new context and goes to the top.
   * mode: 'push' | 'replace' | 'pop' (how the address bar is updated).
   */
  function navigate(filter, page, anchor, mode) {
    if (mode !== 'pop' && filter === state.filter && page === state.page) {
      return;
    }
    var gen = ++generation;
    var filterChanged = filter !== state.filter;
    lockHeight();
    var anchorTop = anchor ? anchor.getBoundingClientRect().top : null;
    grid.classList.add('is-busy');

    var url = apiUrl + RPS.query({ list: filter, offset: (page - 1) * perPage, limit: perPage });
    RPS.getJSON(url, function (err, data) {
      if (gen !== generation) {
        return;
      }
      grid.classList.remove('is-busy');
      if (err) {
        RPS.toast(err);
        relaxHeight();
        return;
      }

      // The new view first: the cards built below link to it (filter, page).
      applyGalleryState(data.gallery);
      blurReplaced();

      var next = [];
      var frag = document.createDocumentFragment();
      var i;
      for (i = 0; i < data.items.length; i++) {
        var item = fromDto(data.items[i]);
        item.el = buildCard(item);
        next.push(item);
        frag.appendChild(item.el);
      }
      while (grid.firstChild) {
        grid.removeChild(grid.firstChild);
      }
      grid.appendChild(frag);
      state.items = next;
      updateEmpty();

      if (filterChanged) {
        releaseHeight();
        window.scrollTo(0, 0);
      } else {
        if (anchorTop !== null) {
          var delta = anchor.getBoundingClientRect().top - anchorTop;
          if (delta) {
            window.scrollTo(0, window.pageYOffset + delta);
          }
        }
        relaxHeight();
      }

      if (mode === 'push') {
        history.pushState(null, '', galleryUrl(state.filter, state.page));
      } else if (mode === 'replace') {
        history.replaceState(null, '', galleryUrl(state.filter, state.page));
      }
    });
  }

  /* One more file after the current last one: fills the slot freed by a removal. */
  function loadTail(gen) {
    var url = apiUrl + RPS.query({
      list: state.filter,
      offset: state.offset + state.items.length,
      limit: 1
    });
    RPS.getJSON(url, function (err, data) {
      if (gen !== generation) {
        return;
      }
      if (err) {
        RPS.toast(err);
      } else if (data.items.length) {
        var item = fromDto(data.items[0]);
        item.el = buildCard(item);
        state.items.push(item);
        grid.appendChild(item.el);
      }
      updateEmpty();
      relaxHeight();
    });
  }

  // ---- Tag chips --------------------------------------------------------

  function toggle(chip) {
    if (chip.getAttribute('data-busy') !== null) {
      return;
    }
    var card = RPS.closest(chip, '.th');
    if (!card) {
      return;
    }
    var id = parseInt(card.getAttribute('data-id'), 10);
    var gen = generation;
    chip.setAttribute('data-busy', '1');
    RPS.getJSON(chip.href, function (err, data) {
      chip.removeAttribute('data-busy');
      if (err) {
        RPS.toast(err);
        return;
      }
      if (gen !== generation) {
        return;
      }
      applyToggle(id, data);
    });
  }

  function applyToggle(id, data) {
    var pos = findItem(id);
    if (pos < 0) {
      return;
    }
    var item = state.items[pos];
    var i;
    // The clicked chip is about to be repainted or removed with its card.
    RPS.blurIfInside(item.el);
    item.tags = [];
    item.d = false;
    for (i = 0; i < data.lists.length; i++) {
      if (!data.lists[i].active) {
        continue;
      }
      if (data.lists[i].name === 'D') {
        item.d = true;
      } else {
        item.tags.push(data.lists[i].name);
      }
    }

    if (data.in_view) {
      // Still in the view: only the chips of this card change.
      renderChips(item.el.querySelector('.th-tags'), item);
      if (data.gallery) {
        applyGalleryState(data.gallery);
      }
      return;
    }

    // The file has left the list being viewed: drop its card. The grid is a
    // wrapping flex row, so the cards after it move one slot up on their own.
    lockHeight();
    state.items.splice(pos, 1);
    grid.removeChild(item.el);

    if (data.gallery && data.gallery.page < state.page) {
      // That was the last card of the last page: show the new last page.
      navigate(state.filter, data.gallery.page, null, 'replace');
      return;
    }
    if (data.gallery) {
      applyGalleryState(data.gallery);
    }
    updateEmpty();
    loadTail(generation);
  }

  // ---- Events -----------------------------------------------------------

  document.addEventListener('click', function (e) {
    if (!RPS.isPlainClick(e)) {
      return;
    }
    var a = RPS.closest(e.target, 'a');
    if (!a) {
      return;
    }
    var page = a.getAttribute('data-page');
    var filter = a.getAttribute('data-filter');
    if (page !== null && RPS.closest(a, '.pager')) {
      e.preventDefault();
      navigate(state.filter, parseInt(page, 10), RPS.closest(a, '.pager'), 'push');
    } else if (filter !== null && RPS.closest(a, '.tagbar')) {
      e.preventDefault();
      navigate(filter || null, 1, null, 'push');
    } else if (a.getAttribute('data-name') !== null && RPS.closest(a, '.th-tags')) {
      e.preventDefault();
      toggle(a);
    }
  });

  function urlParam(name) {
    var match = new RegExp('[?&]' + name + '=([^&]*)').exec(window.location.search);
    return match ? decodeURIComponent(match[1].replace(/\+/g, ' ')) : null;
  }

  window.addEventListener('popstate', function () {
    navigate(urlParam('list') || null, parseInt(urlParam('page'), 10) || 1, null, 'pop');
  });

  window.addEventListener('resize', function () {
    if (grid.clientWidth === lastWidth) {
      return;
    }
    // Another number of columns: the old height lock means nothing any more.
    lastWidth = grid.clientWidth;
    releaseHeight();
  });

  readDom();
})();
