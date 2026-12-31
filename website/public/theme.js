// Apply the saved theme before the first paint.
const systemTheme = window.matchMedia("(prefers-color-scheme: dark)");
let chosenTheme;
try {
  chosenTheme = localStorage.getItem("qingbox-theme");
} catch {
  // Storage can be disabled by the browser.
}
function applyTheme() {
  const dark = chosenTheme ? chosenTheme === "dark" : systemTheme.matches;
  document.documentElement.dataset.theme = dark ? "dark" : "light";
  document.querySelector('meta[name="theme-color"]').content = dark ? "#171922" : "#ffffff";
}
applyTheme();
