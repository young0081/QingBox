"use strict";

const one = selector => document.querySelector(selector);
const all = selector => document.querySelectorAll(selector);
document.documentElement.classList.add("js");

const theme = one("#theme");
function refreshTheme() {
  applyTheme();
  const dark = document.documentElement.dataset.theme === "dark";
  one(".screen source").media = dark ? "all" : "not all";
  theme.setAttribute("aria-label", dark ? "切换浅色模式" : "切换深色模式");
}
theme.addEventListener("click", () => {
  chosenTheme = document.documentElement.dataset.theme === "dark" ? "light" : "dark";
  refreshTheme();
  try {
    localStorage.setItem("qingbox-theme", chosenTheme);
  } catch {
    // Keep the selection for this page even when storage is disabled.
  }
});
systemTheme.addEventListener("change", refreshTheme);
refreshTheme();
theme.hidden = false;

const menu = one("#menu");
const nav = one("#nav");
function toggleMenu(open) {
  nav.classList.toggle("open", open);
  menu.setAttribute("aria-expanded", String(open));
  menu.setAttribute("aria-label", open ? "关闭导航" : "打开导航");
}
menu.hidden = false;
menu.addEventListener("click", () => {
  toggleMenu(!nav.classList.contains("open"));
  if (nav.classList.contains("open")) nav.querySelector("a").focus();
});
document.addEventListener("click", event => {
  if (!menu.contains(event.target) && nav.classList.contains("open")) toggleMenu(false);
});
document.addEventListener("keydown", event => {
  if (event.key === "Escape" && nav.classList.contains("open")) {
    toggleMenu(false);
    menu.focus();
  }
});
matchMedia("(max-width: 820px)").addEventListener("change", () => toggleMenu(false));

// All content starts visible. Only the first visit to each section triggers its entrance.
const stage = one(".stage");
const motion = one("#motion");
const pointerMotion = matchMedia("(hover: hover) and (pointer: fine) and (prefers-reduced-motion: no-preference)");
function resetPosition() {
  stage.style.removeProperty("--mx");
  stage.style.removeProperty("--my");
}
motion.hidden = false;
motion.addEventListener("click", () => {
  const paused = stage.classList.toggle("paused");
  motion.setAttribute("aria-label", paused ? "播放插画动画" : "暂停插画动画");
  resetPosition();
});
stage.addEventListener("pointermove", event => {
  if (!pointerMotion.matches || event.pointerType !== "mouse" || stage.classList.contains("paused")) return;
  const box = stage.getBoundingClientRect();
  stage.style.setProperty("--mx", ((event.clientX - box.left) / box.width - 0.5) * 26 + "px");
  stage.style.setProperty("--my", ((event.clientY - box.top) / box.height - 0.5) * 20 + "px");
});
stage.addEventListener("pointerleave", resetPosition);
pointerMotion.addEventListener("change", resetPosition);

if ("IntersectionObserver" in window) {
  const observer = new IntersectionObserver(entries => {
    for (const entry of entries) {
      if (entry.target === stage) {
        stage.classList.toggle("offscreen", !entry.isIntersecting);
      } else if (entry.isIntersecting) {
        entry.target.classList.add("arrived");
        observer.unobserve(entry.target);
      }
    }
  });
  for (const element of all(".stage, .benefits, .feature-layout, .formats, .chart, .packages, .faq")) {
    observer.observe(element);
  }
}

const steps = all("[data-shot]");
for (const step of steps) {
  step.addEventListener("toggle", () => {
    if (!step.open) return;
    for (const other of steps) {
      if (other !== step) other.open = false;
    }
    for (const screen of all("[data-screen]")) {
      screen.hidden = screen.dataset.screen !== step.dataset.shot;
    }
  });
}

function selectFormat(format) {
  one(".switch").dataset.selected = format;
  for (const button of all("[data-chart]")) {
    const selected = button.dataset.chart === format;
    button.setAttribute("aria-pressed", String(selected));
    document.getElementById(button.dataset.chart).hidden = !selected;
  }
}
for (const button of all("[data-chart]")) {
  button.addEventListener("click", () => selectFormat(button.dataset.chart));
}
selectFormat("seven");
one(".switch").hidden = false;

let noticeTimer;
function notify(message) {
  clearTimeout(noticeTimer);
  one("#notice").textContent = message;
  noticeTimer = setTimeout(() => { one("#notice").textContent = ""; }, 2600);
}
for (const button of all(".hash button")) {
  button.hidden = false;
  button.addEventListener("click", async () => {
    const digest = button.previousElementSibling;
    try {
      await navigator.clipboard.writeText(digest.textContent);
      notify("已复制 SHA-256 校验值");
    } catch {
      window.getSelection().selectAllChildren(digest);
      notify("已选中校验值，请手动复制");
    }
  });
}

// Only switch versions when both binaries and their checksums are ready.
const repo = "young0081/QingBox";
function showRelease(release) {
  const tag = release.tag_name;
  if (release.draft || release.prerelease || !/^v\d+\.\d+\.\d+$/.test(tag)) return;
  const published = new Date(release.published_at);
  if (!Number.isFinite(published.getTime())) return;
  const date = new Intl.DateTimeFormat("sv-SE", { timeZone: "Asia/Shanghai" }).format(published);
  if (date < one("[data-date]").dateTime) return;
  const names = {
    setup: "QingBox-Setup.exe",
    portable: "QingBox-" + tag.slice(1) + "-x64-portable.zip",
    sums: "SHA256SUMS.txt",
  };
  const files = {};
  for (const [key, name] of Object.entries(names)) {
    const file = release.assets.find(asset => asset.name === name);
    if (!file || file.state !== "uploaded" || !(file.size > 0)) return;
    if (key !== "sums" && !/^sha256:[\da-f]{64}$/i.test(file.digest)) return;
    files[key] = file;
  }

  const base = "https://github.com/" + repo + "/releases";
  const summary = (release.body || "").trim().split(/\r?\n\s*\r?\n/)[0]
    .replace(/^#+\s*/, "").replace(/\[([^\]]+)\]\([^)]+\)/g, "$1")
    .replace(/\*\*|\x60/g, "").trim();
  for (const link of all("[data-asset]")) {
    link.href = base + "/download/" + tag + "/" + names[link.dataset.asset];
  }
  for (const label of all("[data-version]")) label.textContent = tag;
  for (const size of all("[data-size]")) {
    size.textContent = (files[size.dataset.size].size / 1048576).toFixed(1) + " MiB";
  }
  for (const hash of all("[data-sha]")) hash.textContent = files[hash.dataset.sha].digest.slice(7);
  const [year, month, day] = date.split("-").map(Number);
  one("[data-date]").dateTime = date;
  one("[data-date]").textContent = year + " 年 " + month + " 月 " + day + " 日";
  one("#release-page").href = base + "/tag/" + tag;
  if (tag !== "v1.0.5") one("#signing-note").textContent = "请从本项目的 GitHub 发布页获取软件。";
  one("#release-summary").textContent = summary.length > 180 ? summary.slice(0, 180) + "…" : summary;
}

async function refreshDownloads() {
  const controller = new AbortController();
  const timeout = setTimeout(() => controller.abort(), 5000);
  try {
    const response = await fetch("https://api.github.com/repos/" + repo + "/releases/latest", {
      signal: controller.signal,
      credentials: "omit",
    });
    if (response.ok) showRelease(await response.json());
  } catch {
    // The HTML includes verified, version-pinned release links for offline/API failures.
  } finally {
    clearTimeout(timeout);
  }
}
refreshDownloads();
