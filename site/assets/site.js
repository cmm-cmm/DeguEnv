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
    npm: {
      prompt: ">",
      text: "npm install -g deguenv"
    },
    npx: {
      prompt: ">",
      text: "npx deguenv --demo"
    },
    docker: {
      prompt: ">",
      text: "deguenv --docker"
    },
    cargo: {
      prompt: ">",
      text: "cargo install --git https://github.com/cmm-cmm/DeguEnv --locked"
    },
    doctor: {
      prompt: ">",
      text: "deguenv --doctor --json"
    }
  };

  function selectHeroCmd(key) {
    var cfg = heroCmds[key] || heroCmds.npm;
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
  var tuiFrame = document.getElementById("wb-tui-frame");
  var dockerFrame = document.getElementById("wb-docker-frame");

  function switchWbMode(target) {
    wbModes.forEach(function (b) {
      b.setAttribute("aria-selected", b.getAttribute("data-wb-mode") === target ? "true" : "false");
    });
    wbPanels.forEach(function (panel) {
      panel.hidden = panel.getAttribute("data-wb-panel") !== target;
    });
    if (wbThemesBar) {
      wbThemesBar.style.display = (target === "tui" || target === "docker") ? "inline-flex" : "none";
    }
  }
  wbModes.forEach(function (btn) {
    btn.addEventListener("click", function () {
      switchWbMode(btn.getAttribute("data-wb-mode"));
    });
  });
  document.querySelectorAll("[data-jump-wb]").forEach(function (btn) {
    btn.addEventListener("click", function () {
      switchWbMode(btn.getAttribute("data-jump-wb"));
    });
  });

  var tuiThemeBtns = document.querySelectorAll(".wb-theme[data-tui-theme]");
  tuiThemeBtns.forEach(function (btn) {
    btn.addEventListener("click", function () {
      var t = btn.getAttribute("data-tui-theme");
      if (tuiFrame) tuiFrame.setAttribute("data-tui-theme", t);
      if (dockerFrame) dockerFrame.setAttribute("data-tui-theme", t);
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

  /* 4b. Interactive Docker Tab Simulator (F5) */
  var dkFilterBtns = document.querySelectorAll(".tui-grp[data-dk-filter]");
  var dkRows = document.querySelectorAll(".tui-item[data-dk-kind]");
  var dkName = document.getElementById("dk-name");
  var dkSource = document.getElementById("dk-source");
  var dkState = document.getElementById("dk-state");
  var dkPlan = document.getElementById("dk-plan");
  var dkSimBtn = document.getElementById("dk-sim-btn");
  var dkSimFill = document.getElementById("dk-sim-fill");
  var dkSimStage = document.getElementById("dk-sim-stage");
  var dkSimPct = document.getElementById("dk-sim-pct");
  var dkTimer = null;
  var activeDkMode = "compose";

  function selectDockerRow(row) {
    if (!row) return;
    dkRows.forEach(function (r) { r.classList.remove("selected"); });
    row.classList.add("selected");
    activeDkMode = row.getAttribute("data-dk-mode") || "compose";
    if (dkName) dkName.textContent = row.getAttribute("data-title") || "";
    if (dkSource) dkSource.textContent = row.getAttribute("data-source") || "";
    if (dkState) dkState.textContent = row.getAttribute("data-state") || "";
    if (dkPlan) {
      var steps = (row.getAttribute("data-plan") || "").split("||").filter(Boolean);
      dkPlan.innerHTML = "";
      steps.forEach(function (step) {
        var li = document.createElement("li");
        var b = document.createElement("b");
        b.textContent = "$ ";
        li.appendChild(b);
        li.appendChild(document.createTextNode(step));
        dkPlan.appendChild(li);
      });
    }
    if (dkSimBtn) {
      var blocked = activeDkMode === "blocked" || activeDkMode === "current";
      dkSimBtn.disabled = blocked;
      dkSimBtn.textContent = blocked
        ? (isVi ? "Không cần hoặc chặn tự động để an toàn" : "Up to date or safely blocked")
        : (activeDkMode === "recreate"
            ? (isVi ? "▶ Mô phỏng Recreate + Healthcheck" : "▶ Simulate Recreate + Healthcheck")
            : (isVi ? "▶ Mô phỏng Compose Pull & Up" : "▶ Simulate Compose Pull & Up"));
    }
    if (dkSimFill) dkSimFill.style.width = "0%";
    if (dkSimPct) dkSimPct.textContent = "0%";
    if (dkSimStage) {
      dkSimStage.textContent = isVi
        ? "Sẵn sàng kiểm thử quy trình cập nhật container"
        : "Ready to simulate container update flow";
    }
  }
  dkRows.forEach(function (row) {
    row.addEventListener("click", function () { selectDockerRow(row); });
  });
  dkFilterBtns.forEach(function (btn) {
    btn.addEventListener("click", function () {
      var f = btn.getAttribute("data-dk-filter");
      dkFilterBtns.forEach(function (b) {
        b.setAttribute("aria-pressed", b === btn ? "true" : "false");
      });
      var first = null;
      dkRows.forEach(function (row) {
        var kind = row.getAttribute("data-dk-kind") || "";
        var hasUpd = row.getAttribute("data-dk-upd") === "true";
        var show = f === "all" || (f === "updates" ? hasUpd : kind === f);
        row.hidden = !show;
        if (show && !first) first = row;
      });
      if (first) selectDockerRow(first);
    });
  });
  if (dkSimBtn && dkSimFill && dkSimStage && dkSimPct) {
    dkSimBtn.addEventListener("click", function () {
      if (dkTimer) window.clearTimeout(dkTimer);
      dkSimBtn.disabled = true;
      var steps = activeDkMode === "recreate"
        ? (isVi
            ? [
                { label: "docker pull · tải image mới...", pct: 25 },
                { label: "docker stop + rename → *-deguenv-backup", pct: 50 },
                { label: "docker create (giữ port/volume/network/env)...", pct: 75 },
                { label: "docker start · kiểm tra healthcheck...", pct: 95 },
                { label: "✓ Khỏe mạnh · đã xóa backup (rollback sẵn sàng)", pct: 100 }
              ]
            : [
                { label: "docker pull · fetching digest...", pct: 25 },
                { label: "docker stop + rename → *-deguenv-backup", pct: 50 },
                { label: "docker create (ports/volumes/networks/env)...", pct: 75 },
                { label: "docker start · verifying healthcheck...", pct: 95 },
                { label: "✓ Healthy · backup removed (auto-rollback guarded)", pct: 100 }
              ])
        : (isVi
            ? [
                { label: "docker compose pull · tải image service...", pct: 40 },
                { label: "docker compose up -d --no-deps...", pct: 80 },
                { label: "✓ Đã cập nhật service & ghi lịch sử", pct: 100 }
              ]
            : [
                { label: "docker compose pull · fetching service image...", pct: 40 },
                { label: "docker compose up -d --no-deps...", pct: 80 },
                { label: "✓ Service updated & logged to history", pct: 100 }
              ]);
      var idx = 0;
      function tick() {
        var s = steps[idx];
        dkSimStage.textContent = s.label;
        dkSimPct.textContent = s.pct + "%";
        dkSimFill.style.width = s.pct + "%";
        idx += 1;
        if (idx < steps.length) {
          dkTimer = window.setTimeout(tick, 540);
        } else {
          dkTimer = window.setTimeout(function () { dkSimBtn.disabled = false; }, 450);
        }
      }
      tick();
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
