/* DeguEnv interactive site controls — zero external dependencies */
(function () {
  "use strict";

  var isVi = (document.documentElement.lang || "en").toLowerCase().indexOf("vi") === 0;

  /* 1. Site Dark / Light theme toggle */
  var root = document.documentElement;
  var themeToggle = document.getElementById("site-theme-toggle");
  function applySiteTheme(mode) {
    if (mode === "light") {
      root.setAttribute("data-site-theme", "light");
    } else {
      root.removeAttribute("data-site-theme");
    }
    if (themeToggle) {
      themeToggle.textContent = mode === "light" ? "☾" : "☀";
      themeToggle.setAttribute(
        "aria-label",
        mode === "light"
          ? (isVi ? "Chuyển sang giao diện tối" : "Switch to dark theme")
          : (isVi ? "Chuyển sang giao diện sáng" : "Switch to light theme")
      );
    }
  }
  var savedTheme = null;
  try { savedTheme = localStorage.getItem("deguenv-site-theme"); } catch (_) {}
  if (savedTheme === "light" || savedTheme === "dark") {
    applySiteTheme(savedTheme);
  } else {
    applySiteTheme("dark");
  }
  if (themeToggle) {
    themeToggle.addEventListener("click", function () {
      var next = root.getAttribute("data-site-theme") === "light" ? "dark" : "light";
      applySiteTheme(next);
      try { localStorage.setItem("deguenv-site-theme", next); } catch (_) {}
    });
  }

  /* 2. Hero Quick Command Switcher */
  var cmdModes = document.querySelectorAll(".cmd-mode[data-cmd-key]");
  var cmdStageCode = document.getElementById("hero-cmd-code");
  var cmdStagePrompt = document.getElementById("hero-cmd-prompt");
  var cmdStageNote = document.getElementById("hero-cmd-note");
  var cmdCopyBtn = document.getElementById("hero-cmd-copy");

  var heroCmds = {
    cargo: {
      prompt: ">",
      text: "cargo install --git https://github.com/cmm-cmm/DeguEnv --locked"
    },
    demo: {
      prompt: ">",
      text: "deguenv --demo --color always"
    },
    doctor: {
      prompt: ">",
      text: "deguenv --doctor --json"
    },
    npm: {
      comingSoon: true,
      note: isVi
        ? "Gói npm / npx hiện sắp có — chưa phát hành lệnh cài đặt chính thức."
        : "npm / npx packages are coming soon — intentionally left unpublished for now."
    }
  };

  function selectHeroCmd(key) {
    var cfg = heroCmds[key] || heroCmds.cargo;
    cmdModes.forEach(function (btn) {
      btn.setAttribute("aria-selected", btn.getAttribute("data-cmd-key") === key ? "true" : "false");
    });
    if (cfg.comingSoon) {
      if (cmdStagePrompt) cmdStagePrompt.hidden = true;
      if (cmdStageCode) cmdStageCode.hidden = true;
      if (cmdCopyBtn) cmdCopyBtn.hidden = true;
      if (cmdStageNote) {
        cmdStageNote.hidden = false;
        cmdStageNote.textContent = cfg.note;
      }
    } else {
      if (cmdStageNote) cmdStageNote.hidden = true;
      if (cmdStagePrompt) {
        cmdStagePrompt.hidden = false;
        cmdStagePrompt.textContent = cfg.prompt + " ";
      }
      if (cmdStageCode) {
        cmdStageCode.hidden = false;
        cmdStageCode.textContent = cfg.text;
      }
      if (cmdCopyBtn) {
        cmdCopyBtn.hidden = false;
        cmdCopyBtn.setAttribute("data-copy-text", cfg.text);
        cmdCopyBtn.removeAttribute("data-copied");
        cmdCopyBtn.textContent = isVi ? "Sao chép" : "Copy";
      }
    }
  }
  cmdModes.forEach(function (btn) {
    btn.addEventListener("click", function () {
      selectHeroCmd(btn.getAttribute("data-cmd-key"));
    });
  });

  /* 3. Copy helper */
  function bindCopy(btn) {
    btn.addEventListener("click", function () {
      var text = btn.getAttribute("data-copy-text") || "";
      if (!text) return;
      var done = function () {
        btn.setAttribute("data-copied", "true");
        btn.textContent = isVi ? "Đã chép" : "Copied";
        window.setTimeout(function () {
          btn.removeAttribute("data-copied");
          btn.textContent = isVi ? "Sao chép" : "Copy";
        }, 1600);
      };
      if (navigator.clipboard && navigator.clipboard.writeText) {
        navigator.clipboard.writeText(text).then(done, function () {});
      }
    });
  }
  document.querySelectorAll("[data-copy-text]").forEach(bindCopy);

  /* 4. Interactive Runtime Workbench */
  var wbModes = document.querySelectorAll(".wb-mode[data-wb-mode]");
  var wbPanels = document.querySelectorAll("[data-wb-panel]");
  var wbThemesBar = document.getElementById("wb-themes-bar");
  wbModes.forEach(function (btn) {
    btn.addEventListener("click", function () {
      var target = btn.getAttribute("data-wb-mode");
      wbModes.forEach(function (b) {
        b.setAttribute("aria-selected", b === btn ? "true" : "false");
      });
      wbPanels.forEach(function (panel) {
        panel.hidden = panel.getAttribute("data-wb-panel") !== target;
      });
      if (wbThemesBar) {
        wbThemesBar.style.display = target === "tui" ? "inline-flex" : "none";
      }
    });
  });

  var tuiFrame = document.getElementById("wb-tui-frame");
  var tuiThemeBtns = document.querySelectorAll(".wb-theme[data-tui-theme]");
  tuiThemeBtns.forEach(function (btn) {
    btn.addEventListener("click", function () {
      var t = btn.getAttribute("data-tui-theme");
      if (tuiFrame) tuiFrame.setAttribute("data-tui-theme", t);
      tuiThemeBtns.forEach(function (b) {
        b.setAttribute("aria-pressed", b === btn ? "true" : "false");
      });
    });
  });

  var tuiGroupBtns = document.querySelectorAll(".tui-grp[data-tui-group]");
  var tuiRows = document.querySelectorAll(".tui-item[data-group]");
  var detailName = document.getElementById("dt-name");
  var detailAdapter = document.getElementById("dt-adapter");
  var detailCmd = document.getElementById("dt-cmd");
  var detailGuard = document.getElementById("dt-guard");

  function selectTuiRow(row) {
    if (!row) return;
    tuiRows.forEach(function (r) { r.classList.remove("selected"); });
    row.classList.add("selected");
    if (detailName) detailName.textContent = row.getAttribute("data-title") || "";
    if (detailAdapter) detailAdapter.textContent = row.getAttribute("data-adapter") || "";
    if (detailCmd) detailCmd.textContent = row.getAttribute("data-cmd") || "";
    if (detailGuard) detailGuard.textContent = row.getAttribute("data-guard") || "";
  }
  tuiRows.forEach(function (row) {
    row.addEventListener("click", function () { selectTuiRow(row); });
  });

  tuiGroupBtns.forEach(function (btn) {
    btn.addEventListener("click", function () {
      var grp = btn.getAttribute("data-tui-group");
      tuiGroupBtns.forEach(function (b) {
        b.setAttribute("aria-pressed", b === btn ? "true" : "false");
      });
      var firstVisible = null;
      tuiRows.forEach(function (row) {
        var match = grp === "all" || row.getAttribute("data-group") === grp;
        row.hidden = !match;
        if (match && !firstVisible) firstVisible = row;
      });
      if (firstVisible) selectTuiRow(firstVisible);
    });
  });

  /* Live 4-stage sub-stage progress simulation */
  var simBtn = document.getElementById("sim-run-btn");
  var simFill = document.getElementById("sim-fill");
  var simStage = document.getElementById("sim-stage");
  var simPct = document.getElementById("sim-pct");
  var simTimer = null;

  if (simBtn && simFill && simStage && simPct) {
    var stages = isVi
      ? [
          { label: "Đang tải gói...", pct: 34 },
          { label: "Kiểm tra SHA-256...", pct: 66 },
          { label: "Đang cài đặt...", pct: 89 },
          { label: "Xác minh phiên bản...", pct: 99 },
          { label: "Hoàn tất · đã xác minh", pct: 100 }
        ]
      : [
          { label: "Downloading...", pct: 34 },
          { label: "Verifying file...", pct: 66 },
          { label: "Installing...", pct: 89 },
          { label: "Verify binary...", pct: 99 },
          { label: "Verified · up to date", pct: 100 }
        ];

    simBtn.addEventListener("click", function () {
      if (simTimer) window.clearTimeout(simTimer);
      simBtn.disabled = true;
      var i = 0;
      function step() {
        var s = stages[i];
        simStage.textContent = s.label;
        simPct.textContent = s.pct + "%";
        simFill.style.width = s.pct + "%";
        i += 1;
        if (i < stages.length) {
          simTimer = window.setTimeout(step, 520);
        } else {
          simTimer = window.setTimeout(function () {
            simBtn.disabled = false;
          }, 400);
        }
      }
      step();
    });
  }

  /* 5. Interactive Ecosystem Explorer */
  var ecoPills = document.querySelectorAll(".fpill[data-eco-filter]");
  var ecoSearch = document.getElementById("eco-search");
  var ecoCards = document.querySelectorAll(".tool-card[data-cat]");
  var ecoEmpty = document.getElementById("eco-empty");
  var activeCat = "all";

  function filterEco() {
    var q = ecoSearch ? ecoSearch.value.trim().toLowerCase() : "";
    var visible = 0;
    ecoCards.forEach(function (card) {
      var catOk = activeCat === "all" || card.getAttribute("data-cat") === activeCat;
      var textOk = !q || card.textContent.toLowerCase().indexOf(q) !== -1;
      var show = catOk && textOk;
      card.hidden = !show;
      if (show) visible += 1;
    });
    if (ecoEmpty) ecoEmpty.hidden = visible > 0;
  }

  ecoPills.forEach(function (pill) {
    pill.addEventListener("click", function () {
      activeCat = pill.getAttribute("data-eco-filter");
      ecoPills.forEach(function (p) {
        p.setAttribute("aria-pressed", p === pill ? "true" : "false");
      });
      filterEco();
    });
  });
  if (ecoSearch) {
    ecoSearch.addEventListener("input", filterEco);
  }
})();
