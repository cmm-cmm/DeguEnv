// DeguEnv website: install tabs, copy buttons, interactive 5-theme TUI preview,
// and hash-preserving EN/VI language switcher. Works cleanly without JS.
(function () {
  "use strict";
  var root = document.documentElement;
  root.classList.remove("no-js");
  root.classList.add("js");

  // Detect Linux vs Windows to select the matching install tab by default.
  var platform = ((navigator.userAgentData && navigator.userAgentData.platform) || navigator.platform || navigator.userAgent || "").toLowerCase();
  var isLinux = /linux|x11/.test(platform) && !/android/.test(platform);

  var tablist = document.querySelector("[data-tabs]");
  if (tablist) {
    var tabs = Array.prototype.slice.call(tablist.querySelectorAll("[role=tab]"));
    var select = function (tab, focus) {
      tabs.forEach(function (other) {
        var on = other === tab;
        other.setAttribute("aria-selected", on ? "true" : "false");
        other.tabIndex = on ? 0 : -1;
        var panel = document.getElementById(other.getAttribute("aria-controls"));
        if (panel) panel.hidden = !on;
      });
      if (focus) tab.focus();
    };
    tabs.forEach(function (tab, index) {
      tab.addEventListener("click", function () {
        select(tab, false);
        if (history.replaceState) history.replaceState(null, "", "#" + tab.dataset.hash);
      });
      tab.addEventListener("keydown", function (event) {
        var next = null;
        if (event.key === "ArrowRight") next = tabs[(index + 1) % tabs.length];
        else if (event.key === "ArrowLeft") next = tabs[(index - 1 + tabs.length) % tabs.length];
        else if (event.key === "Home") next = tabs[0];
        else if (event.key === "End") next = tabs[tabs.length - 1];
        if (next) { event.preventDefault(); select(next, true); }
      });
    });
    var byHash = function (hash) {
      for (var i = 0; i < tabs.length; i++) if (tabs[i].dataset.hash === hash) return tabs[i];
      return null;
    };
    var wanted = byHash(location.hash.slice(1)) || byHash(isLinux ? "install-linux" : "install-cargo") || tabs[0];
    select(wanted, false);
    document.addEventListener("click", function (event) {
      var link = event.target.closest && event.target.closest("a[href^='#install-']");
      var tab = link && byHash(link.getAttribute("href").slice(1));
      if (tab) { select(tab, false); }
    });
  }

  // Interactive 5-theme switcher for the hero TUI showcase
  var shell = document.querySelector("[data-tui-shell]");
  var themeButtons = Array.prototype.slice.call(document.querySelectorAll("[data-theme-pick]"));
  if (shell && themeButtons.length) {
    themeButtons.forEach(function (btn) {
      btn.addEventListener("click", function () {
        var theme = btn.getAttribute("data-theme-pick");
        shell.setAttribute("data-tui-theme", theme);
        themeButtons.forEach(function (other) {
          other.setAttribute("aria-pressed", other === btn ? "true" : "false");
        });
      });
    });
  }

  // Keep section hash when switching between English and Vietnamese pages
  Array.prototype.forEach.call(document.querySelectorAll(".lang a, a[hreflang]"), function (link) {
    link.addEventListener("click", function () {
      var hash = location.hash;
      var selected = document.querySelector("[role=tab][aria-selected=true]");
      var install = document.getElementById("install");
      if ((!hash || hash === "#install") && selected && install && install.getBoundingClientRect().top < window.innerHeight) {
        hash = "#" + selected.dataset.hash;
      }
      if (hash) link.setAttribute("href", link.getAttribute("href").split("#")[0] + hash);
    });
  });

  // Copy buttons for every .cmd block (strips .p prompts and .c comment spans)
  var label = document.documentElement.lang === "vi" ? ["Chép", "Đã chép"] : ["Copy", "Copied"];
  Array.prototype.forEach.call(document.querySelectorAll(".cmd"), function (box) {
    var pre = box.querySelector("pre");
    if (!pre || !navigator.clipboard) return;
    var button = document.createElement("button");
    button.type = "button";
    button.className = "copy";
    button.textContent = label[0];
    button.setAttribute("aria-label", label[0] + ": " + pre.textContent.trim().split("\n")[0]);
    button.addEventListener("click", function () {
      var copy = pre.cloneNode(true);
      Array.prototype.forEach.call(copy.querySelectorAll(".p, .c"), function (node) { node.remove(); });
      var text = copy.textContent.split("\n").map(function (line) { return line.replace(/\s+$/, ""); })
        .filter(function (line) { return line.length; }).join("\n");
      navigator.clipboard.writeText(text).then(function () {
        button.textContent = label[1];
        button.setAttribute("data-done", "");
        setTimeout(function () { button.textContent = label[0]; button.removeAttribute("data-done"); }, 1800);
      });
    });
    box.appendChild(button);
  });
})();
