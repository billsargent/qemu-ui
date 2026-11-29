// Apply the saved theme and accent (or the system preference) before first
// paint. Keys and values must match src/appearance.ts.
(function () {
  var t = null, a = null;
  try {
    t = localStorage.getItem("qemu-ui-theme");
    a = localStorage.getItem("qemu-ui-accent");
  } catch (e) {}
  var root = document.documentElement;
  var dark = t === "dark" || t === "light" ? t === "dark" : window.matchMedia("(prefers-color-scheme: dark)").matches;
  root.classList.toggle("dark", dark);
  if (a) root.setAttribute("data-accent", a);
})();
