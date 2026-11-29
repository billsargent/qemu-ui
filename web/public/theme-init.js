// Apply the saved theme (or the system preference) before first paint.
(function () {
  var t = null;
  try { t = localStorage.getItem("qemu-ui-theme"); } catch (e) {}
  var dark = t ? t === "dark" : window.matchMedia("(prefers-color-scheme: dark)").matches;
  document.documentElement.classList.toggle("dark", dark);
})();
