// docs.getductus.com's version menu, and on an older minor's pages a note saying which version
// they describe. The site keeps every minor from 1.0: the newest at the root and at /X.Y/, each
// older one at /X.Y/ (scripts/dev/docs-versions.sh builds it, adds this file to every page of
// every version and writes /versions.json beside it: {"newest": "1.1", "versions": [{"version":
// "1.1", "path": "/1.1/"}, ...]}, newest first).
//
// Not in the book itself (book.toml doesn't list it): the offline docs zip and `mdbook serve` are
// one version, so there's nothing to choose between.
(function () {
  "use strict";
  if (location.protocol === "file:") return;
  fetch("/versions.json")
    .then(function (r) {
      return r.ok ? r.json() : null;
    })
    .then(function (site) {
      if (!site || !Array.isArray(site.versions) || site.versions.length < 2) return;
      var path = location.pathname;
      var here = site.versions.filter(function (v) {
        return path.indexOf(v.path) === 0;
      })[0];
      var current = here ? here.version : site.newest;
      // The page's path inside its version: the same page in another is that version's path + it.
      var page = here ? path.slice(here.path.length) : path.replace(/^\//, "");
      var at = function (version) {
        return version === site.newest ? "/" : "/" + version + "/";
      };

      var menu = document.createElement("select");
      menu.className = "ductus-versions";
      menu.setAttribute("aria-label", "Version of the docs");
      menu.title = "Version of the docs";
      site.versions.forEach(function (v) {
        var option = document.createElement("option");
        option.value = v.version;
        option.textContent = v.version === site.newest ? v.version + " (newest)" : v.version;
        option.selected = v.version === current;
        menu.appendChild(option);
      });
      // To the same page in the chosen version when it has it, else to its first page.
      menu.addEventListener("change", function () {
        var base = at(menu.value);
        var target = base + page;
        fetch(target, { method: "HEAD" })
          .then(function (r) {
            location.href = r.ok ? target + location.hash : base;
          })
          .catch(function () {
            location.href = base;
          });
      });
      var buttons = document.querySelector("#menu-bar .right-buttons");
      if (buttons) buttons.insertBefore(menu, buttons.firstChild);

      if (current === site.newest) return;
      var note = document.createElement("p");
      note.className = "ductus-old-version";
      note.setAttribute("role", "note");
      var same = document.createElement("a");
      same.href = "/" + page;
      same.textContent = "this page in " + site.newest;
      var support = document.createElement("a");
      support.href = "/upgrade.html#versions-and-whats-supported";
      support.textContent = "which versions get fixes";
      note.append(
        "These are the docs for Ductus " + current + ". The newest version is " + site.newest + ": ",
        same,
        " (and ",
        support,
        ")."
      );
      var main = document.querySelector("main");
      if (main) main.insertBefore(note, main.firstChild);
    })
    .catch(function () {});
})();
