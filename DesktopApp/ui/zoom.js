(function (root) {
  "use strict";

  function fitScale(view, image) {
    return Math.min(1, view.w / image.w, view.h / image.h);
  }

  function constrain(view, image, state) {
    const limit = (v, size, offset) => {
      const edge = Math.max(0, (size * state.scale - v) / 2);
      return edge === 0 ? 0 : Math.max(-edge, Math.min(edge, offset));
    };
    return { scale: state.scale, x: limit(view.w, image.w, state.x), y: limit(view.h, image.h, state.y) };
  }

  function zoom(view, image, state, scale, anchor = { x: 0, y: 0 }) {
    scale = Math.max(fitScale(view, image), Math.min(8, scale));
    const ratio = scale / state.scale;
    return constrain(view, image, {
      scale,
      x: anchor.x + (state.x - anchor.x) * ratio,
      y: anchor.y + (state.y - anchor.y) * ratio,
    });
  }

  root.AirisZoom = { fitScale, constrain, zoom };
  if (typeof module !== "undefined") module.exports = root.AirisZoom;
})(typeof window !== "undefined" ? window : globalThis);
