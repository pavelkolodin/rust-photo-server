// Keyboard navigation of the big viewer page: the arrow keys flip through the
// sequence (the current list filter is kept in the links), Escape returns to the
// thumbnail grid.
document.addEventListener('keydown', function (e) {
  var target = null;
  if (e.key === 'ArrowLeft') {
    target = document.getElementById('lnk-prev');
  } else if (e.key === 'ArrowRight') {
    target = document.getElementById('lnk-next');
  } else if (e.key === 'Escape') {
    target = document.getElementById('lnk-back');
  }
  if (target) {
    location.href = target.href;
  }
});
