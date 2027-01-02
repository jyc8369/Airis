// Mermaid diagrams in documents. The vendored build (ui/vendor/mermaid.min.js, see ui/vendor/VERSION.txt) is loaded the first
// time a document with a mermaid block is shown, from this app's own files (no CDN). It runs with securityLevel "strict".
// A block that fails to draw keeps its source, which is shown open as a code block.
(function (root) {
  "use strict";

  const SRC = "vendor/mermaid.min.js";
  let loading = null;
  let counter = 0;

  function load() {
    if (root.mermaid) return Promise.resolve(root.mermaid);
    if (!loading) {
      loading = new Promise((resolve, reject) => {
        const script = document.createElement("script");
        script.src = SRC;
        script.onload = () => {
          if (!root.mermaid) return reject(new Error("The diagram library did not start."));
          root.mermaid.initialize({ startOnLoad: false, securityLevel: "strict", theme: "dark" });
          resolve(root.mermaid);
        };
        script.onerror = () => {
          loading = null;
          reject(new Error("The diagram library could not be loaded."));
        };
        document.head.append(script);
      });
    }
    return loading;
  }

  // Draws one diagram block (a figure.docs-diagram with its source in data-src). The svg replaces the "Drawing" line.
  // On failure the line says why and the source (in a details element) is opened as the code block.
  async function draw(box) {
    const view = box.querySelector(".docs-diagram-view");
    const source = box.querySelector(".docs-diagram-source");
    const id = "airis-diagram-" + ++counter;
    try {
      const mermaid = await load();
      const { svg } = await mermaid.render(id, box.dataset.src || "");
      const parsed = new DOMParser().parseFromString(svg, "image/svg+xml");
      const node = parsed.documentElement;
      if (!node || node.nodeName.toLowerCase() !== "svg" || parsed.querySelector("parsererror")) {
        throw new Error("The svg could not be read.");
      }
      view.replaceChildren(document.importNode(node, true));
      view.classList.add("drawn");
    } catch (e) {
      // A failed parse can leave mermaid's own error element in the page; remove it.
      const stray = document.getElementById("d" + id);
      if (stray) stray.remove();
      view.textContent = "Couldn't draw this diagram: " + ((e && e.message) || String(e));
      view.classList.add("bad");
      source.open = true;
    }
  }

  // Draws every diagram block in `root` (a note's body). Nothing is loaded when the note has no diagram.
  function drawAll(container) {
    for (const box of container.querySelectorAll(".docs-diagram")) draw(box);
  }

  root.AirisDiagrams = { drawAll, _internal: { draw } };
  if (typeof module !== "undefined") module.exports = root.AirisDiagrams;
})(typeof window !== "undefined" ? window : globalThis);
