import { invoke } from "@tauri-apps/api/core";

type Popup = { revision: number; width: number };

// Width is the design width. Measuring the viewport here would feed the
// previous window size back into the next resize, especially at fractional DPI.
export function fitPopup(node: HTMLElement, popup: Popup) {
  // The static preview in Settings is not a window.
  if (!popup.revision) return;
  let last = "";
  let density: MediaQueryList;
  const observer = new ResizeObserver(measure);

  function measure() {
    const height = node.getBoundingClientRect().height;
    const scale = window.devicePixelRatio;
    const key = [popup.revision, popup.width, height, scale].join("/");
    if (!height || key === last) return;
    last = key;
    void invoke("fit_popup", { ...popup, height, scale }).catch(() => {
      if (last === key) last = "";
    });
  }

  function watchScale() {
    density = matchMedia(`(resolution: ${window.devicePixelRatio}dppx)`);
    density.addEventListener("change", watchScale, { once: true });
    measure();
  }

  observer.observe(node, { box: "border-box" });
  window.addEventListener("resize", measure);
  watchScale();
  return {
    update(next: Popup) {
      popup = next;
      measure();
    },
    destroy() {
      density.removeEventListener("change", watchScale);
      window.removeEventListener("resize", measure);
      observer.disconnect();
    },
  };
}
